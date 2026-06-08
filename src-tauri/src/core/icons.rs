use std::path::PathBuf;
use crate::shared::paths;
use crate::shared::structs::{GroupedEntry, IconEntry};
use tracing::{debug, info, warn};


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

    let app_name = std::path::Path::new(app_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("default_icon");

    let icon_path = assets_path.join(format!("{}.png", app_name));
    if !icon_path.exists() {
        copy_app_icon(app_path, &icon_path);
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