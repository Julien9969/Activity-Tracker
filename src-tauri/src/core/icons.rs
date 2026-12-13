use crate::database::DbState;
use crate::shared::paths;
use crate::shared::structs::{GroupedEntry, IconEntry};
use blake3;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

fn verify_create_assets_dir() -> std::io::Result<PathBuf> {
    // TODO handle appdata
    let assets_path = paths::get_exe_dir(None).join("assets");
    if !assets_path.exists() {
        std::fs::create_dir_all(&assets_path)?;
    }
    Ok(assets_path)
}

#[cfg(target_os = "windows")]
fn extract_icon_with_powershell(app_path: &str, dest_path: &Path) -> bool {
    // Use System.Drawing.Icon to extract the associated icon and save it as PNG.
    // Escape single quotes in the paths for PowerShell single-quoted strings.
    let exe_escaped = app_path.replace('\\', "\\\\").replace('\'', "''");
    let dest = dest_path
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('\'', "''");
    let ps = format!("Add-Type -AssemblyName System.Drawing; $icon=[System.Drawing.Icon]::ExtractAssociatedIcon('{exe_escaped}'); $bmp=$icon.ToBitmap(); $bmp.Save('{dest}',[System.Drawing.Imaging.ImageFormat]::Png)");

    let status = std::process::Command::new("powershell")
        .arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-Command")
        .arg(ps)
        .status();

    matches!(status, Ok(s) if s.success())
}

fn copy_app_icon(app_path: &str, dest_path: &Path) {
    info!(
        "Extracting icon from {} to {}",
        app_path,
        dest_path.display()
    );

    #[cfg(target_os = "windows")]
    {
        if extract_icon_with_powershell(app_path, dest_path) {
            return;
        }
        warn!("PowerShell icon extraction failed for {}", app_path);
    }
    // TODO handle linux and macos icon extraction
}

fn extract_app_icon(app_path: &str, db: &DbState) -> PathBuf {
    let assets_path = verify_create_assets_dir().expect("Failed to create assets directory");

    // Check DB cache first
    {
        let db = db.lock().unwrap();
        match db.get_icon_path_for_process(app_path) {
            Ok(Some(p)) => {
                if p.exists() {
                    info!("Using cached icon for {} -> {}", app_path, p.display());
                    return p;
                }
            }
            Ok(None) => {}
            Err(e) => warn!("Error checking icon cache: {}", e),
        }
    }

    // Use a hash of the full process path to avoid collisions
    let id = blake3::hash(app_path.as_bytes()).to_hex();
    let icon_path = assets_path.join(format!("{id}.png"));

    if !icon_path.exists() {
        copy_app_icon(app_path, &icon_path);

        if icon_path.exists() {
            if let Err(e) = db.lock().unwrap().upsert_icon_entry(app_path, &icon_path) {
                warn!("Failed to upsert icon entry: {}", e);
            }
        } else {
            warn!("Icon extraction failed for {}", app_path);
        }
    }

    icon_path
}

pub fn get_icons_path(grouped_entries: &[GroupedEntry], db: &DbState) -> Vec<IconEntry> {
    let icons_entries: Vec<IconEntry> = grouped_entries
        .iter()
        .map(|group| IconEntry {
            process_path: group.name.clone(),
            icon_path: extract_app_icon(&group.name, db),
        })
        .collect();

    info!("Found {} icons", icons_entries.len());

    icons_entries
}
