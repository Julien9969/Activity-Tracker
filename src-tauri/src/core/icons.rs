use std::path::PathBuf;
use crate::shared::paths;
use crate::shared::structs::{GroupedEntry, IconEntry};
use tracing::{debug, info, warn};
use blake3;
use std::error::Error;
use crate::database::database as database;


fn verify_create_assets_dir() -> std::io::Result<PathBuf> {
    // TODO handle appdata
    let assets_path = paths::get_exe_dir(None).join("assets");
    if !assets_path.exists() {
        std::fs::create_dir_all(&assets_path)?;
    }
    Ok(assets_path)
}

fn copy_app_icon(app_path: &str, dest_path: &PathBuf) {
    info!("Extracting icon from {} to {}", app_path, dest_path.display());

    // Try to extract the icon using PowerShell (Windows). Fallback to copying the file.
    #[cfg(target_os = "windows")]
    {
        // Use System.Drawing.Icon to extract the associated icon and save as PNG.
        // Escape single quotes in the paths for PowerShell single-quoted strings.
        let exe_escaped = app_path.replace('\\' as char, "\\\\").replace("'", "''");
        let dest = dest_path.display().to_string().replace('\\' as char, "\\\\").replace("'", "''");
        let ps = format!("Add-Type -AssemblyName System.Drawing; $icon=[System.Drawing.Icon]::ExtractAssociatedIcon('{}'); $bmp=$icon.ToBitmap(); $bmp.Save('{}',[System.Drawing.Imaging.ImageFormat]::Png)", exe_escaped, dest);

        let status = std::process::Command::new("powershell")
            .arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-Command")
            .arg(ps)
            .status();

        if let Ok(s) = status {
            if s.success() {
                return;
            }
        }
        // If PowerShell extraction failed, fall through to copy below.
    }
    // TODO handle linux and macos icon extraction
}

fn extract_app_icon(app_path: &str) -> std::path::PathBuf {
    let assets_path = verify_create_assets_dir().expect("Failed to create assets directory");

    // Check DB cache first
    match database::get_icon_path_for_process(app_path) {
        Ok(Some(p)) => {
            if p.exists() {
                info!("Using cached icon for {} -> {}", app_path, p.display());
                return p;
            }
        }
        Ok(None) => {}
        Err(e) => warn!("Error checking icon cache: {}", e),
    }

    // Use a hash of the full process path to avoid collisions
    let id = blake3::hash(app_path.as_bytes()).to_hex();
    let icon_path = assets_path.join(format!("{}.png", id));

    if !icon_path.exists() {
        copy_app_icon(app_path, &icon_path);

        if icon_path.exists() {
            if let Err(e) = database::upsert_icon_entry(app_path, &icon_path) {
                warn!("Failed to upsert icon entry: {}", e);
            }
        } else {
            warn!("Icon extraction failed for {} -> {}", app_path, icon_path.display());
        }
    }

    icon_path
}

pub fn get_icons_path(grouped_entries: &Vec<GroupedEntry>) -> Vec<IconEntry> {
    let icons_entries: Vec<IconEntry> = grouped_entries
        .iter()
        .map(|group| IconEntry {
            process_path: group.key.clone(),
            icon_path: extract_app_icon(&group.key),
        })
        .collect();

    info!("Found {} icons", icons_entries.len());

    icons_entries
}