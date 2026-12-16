use crate::database::DbState;
use crate::shared::paths;
use crate::shared::structs::{GroupedEntry, IconEntry};
use blake3;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

/// Environment variable overriding the icon-cache directory, mirroring the
/// trim/non-empty contract of `ACTIVITY_DB_PATH` in `shared::paths` so
/// tests and power users can point the cache somewhere writable.
const ASSETS_DIR_ENV: &str = "ACTIVITY_ASSETS_DIR";

/// Folder name used under the platform's app-data directory (and under the
/// exe-dir last resort), so every platform agrees on one location shape.
const ASSETS_DIR_NAME: [&str; 2] = ["activity-tracker", "icons"];

/// The platform's app-data icon directory, or `None` when it cannot be
/// resolved.
///
/// Roadmap item 45: the cache used to live at `<exe dir>/assets`, which
/// fails on installed builds whose exe directory is read-only (e.g.
/// Program Files) — and the old code panicked on that failure, taking the
/// whole `get_icons` command down with it. App-data is writable by design;
/// the exe-dir path survives only as a last resort when app-data cannot be
/// resolved at all.
fn default_icons_dir() -> Option<PathBuf> {
    let base: Option<PathBuf> = {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        }
        #[cfg(target_os = "macos")]
        {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join("Library/Application Support"))
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            // XDG_DATA_HOME, else ~/.local/share.
            std::env::var_os("XDG_DATA_HOME").or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            })
        }
        // Any platform outside windows/unix: no app-data to find.
        #[cfg(not(any(target_os = "windows", unix)))]
        {
            None
        }
    };
    base.map(|base| {
        ASSETS_DIR_NAME
            .iter()
            .fold(base, |acc, part| acc.join(part))
    })
}

/// The default with no override applied: app-data when resolvable, else
/// the exe-dir fallback (keeps portable/development runs working).
fn default_icons_dir_or_fallback() -> PathBuf {
    default_icons_dir().unwrap_or_else(|| {
        ASSETS_DIR_NAME
            .iter()
            .fold(paths::get_exe_dir(None), |acc, part| acc.join(part))
    })
}

/// Resolve the icon-cache directory from an optional `ACTIVITY_ASSETS_DIR`
/// override. Split out from the env read so tests pin the contract (trim,
/// empty-falls-through) without mutating the process environment.
fn resolve_icons_dir(override_dir: Option<&str>) -> PathBuf {
    if let Some(dir) = override_dir.map(str::trim).filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    default_icons_dir_or_fallback()
}

fn icons_cache_dir() -> PathBuf {
    resolve_icons_dir(std::env::var(ASSETS_DIR_ENV).ok().as_deref())
}

/// Ensure the cache directory exists. Split from resolution so tests can
/// pin the failure behaviour (a regular file squatting on the path, and
/// re-running on an existing directory) without touching the environment.
fn verify_create_assets_dir(assets_path: &Path) -> std::io::Result<()> {
    if !assets_path.exists() {
        std::fs::create_dir_all(assets_path)?;
    }
    if assets_path.is_dir() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} exists but is not a directory", assets_path.display()),
        ))
    }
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

/// macOS: best effort. When the executable lives inside a `.app` bundle,
/// convert the first `.icns` found in `Contents/Resources` to PNG with
/// `sips` (shipped with macOS). A bare executable outside a bundle has no
/// icon resource reachable without launching the app, so this fails
/// gracefully instead of guessing.
#[cfg(target_os = "macos")]
fn extract_icon_macos(app_path: &str, dest_path: &Path) -> bool {
    let mut cursor = Some(Path::new(app_path));
    let bundle = loop {
        let Some(path) = cursor else {
            return false;
        };
        if path.extension().and_then(|ext| ext.to_str()) == Some("app") {
            break path;
        }
        cursor = path.parent();
    };

    let resources = bundle.join("Contents").join("Resources");
    let icns = std::fs::read_dir(resources)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("icns"));
    let Some(icns) = icns else {
        return false;
    };

    let status = std::process::Command::new("sips")
        .args(["-s", "format", "png"])
        .arg(&icns)
        .arg("--out")
        .arg(dest_path)
        .status();
    matches!(status, Ok(s) if s.success())
}

/// Directories scanned for `.desktop` entries; missing ones are skipped.
#[cfg(all(unix, not(target_os = "macos")))]
fn desktop_entry_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/usr/share/applications"),
        PathBuf::from("/usr/local/share/applications"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    dirs
}

/// Directories scanned for icons in theme layouts; missing ones are
/// skipped.
#[cfg(all(unix, not(target_os = "macos")))]
fn icon_theme_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(data_home).join("icons"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/icons"));
        dirs.push(PathBuf::from(home).join(".icons"));
    }
    dirs.push(PathBuf::from("/usr/share/icons/hicolor"));
    dirs.push(PathBuf::from("/usr/share/pixmaps"));
    dirs
}

/// Scan `dirs` for a `.desktop` file whose `Exec=` names the same program
/// as `exe_path` and return its `Icon=` token.
#[cfg(all(unix, not(target_os = "macos")))]
fn desktop_icon_name(dirs: &[PathBuf], exe_path: &str) -> Option<String> {
    let stem = Path::new(exe_path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| stem.to_lowercase())?;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let mut exec: Option<String> = None;
            let mut icon: Option<String> = None;
            for line in content.lines() {
                if let Some(value) = line.strip_prefix("Exec=") {
                    exec = Some(value.trim().to_string());
                } else if let Some(value) = line.strip_prefix("Icon=") {
                    icon = Some(value.trim().to_string());
                }
            }
            // `Exec=` may carry wrappers and field codes ("env X=1
            // /usr/bin/firefox %U"); a token counts when it is an absolute
            // path whose file stem matches the executable's.
            let names_this_app = exec.is_some_and(|exec| {
                exec.split_whitespace().any(|token| {
                    token.starts_with('/')
                        && Path::new(token)
                            .file_stem()
                            .and_then(|token_stem| token_stem.to_str())
                            .is_some_and(|token_stem| token_stem.to_lowercase() == stem)
                })
            });
            if names_this_app {
                if let Some(icon_name) = icon.filter(|name| !name.is_empty()) {
                    return Some(icon_name);
                }
            }
        }
    }
    None
}

/// Look for `<name>.png` under `dir`, trying the lowercased name too
/// (theme files are usually lowercase). `depth` bounds the walk so a deep
/// or symlink-heavy tree cannot stall the command.
#[cfg(all(unix, not(target_os = "macos")))]
fn find_icon_png(dir: &Path, name: &str, depth: u8) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    for candidate in [name, &name.to_lowercase()] {
        let direct = dir.join(format!("{candidate}.png"));
        if direct.is_file() {
            return Some(direct);
        }
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return None;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_icon_png(&path, name, depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

/// Linux: best effort, two read-only strategies. (1) A `.desktop` entry
/// pointing at this executable provides an icon *name*; (2) icon-theme
/// directories are searched for `<name>.png`, falling back to the
/// executable's own stem. SVG-only matches are skipped — copying an
/// `.svg` into a `.png` cache file would hand the caller something that
/// is not a PNG.
#[cfg(all(unix, not(target_os = "macos")))]
fn extract_icon_linux(app_path: &str, dest_path: &Path) -> bool {
    extract_icon_linux_with(
        app_path,
        dest_path,
        &desktop_entry_dirs(),
        &icon_theme_dirs(),
    )
}

/// Testable core of [`extract_icon_linux`]: the directory lists are
/// injected so tests can run the whole lookup against a fixture tree.
#[cfg(all(unix, not(target_os = "macos")))]
fn extract_icon_linux_with(
    app_path: &str,
    dest_path: &Path,
    entry_dirs: &[PathBuf],
    theme_dirs: &[PathBuf],
) -> bool {
    let Some(stem) = Path::new(app_path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| stem.to_string())
    else {
        return false;
    };

    let mut names: Vec<String> = Vec::new();
    if let Some(icon_name) = desktop_icon_name(entry_dirs, app_path) {
        names.push(icon_name);
    }
    if !names.iter().any(|name| name.eq_ignore_ascii_case(&stem)) {
        names.push(stem);
    }

    for name in &names {
        for dir in theme_dirs {
            if let Some(source) = find_icon_png(dir, name, 5) {
                return std::fs::copy(&source, dest_path).is_ok();
            }
        }
    }
    false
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
    #[cfg(target_os = "macos")]
    {
        if extract_icon_macos(app_path, dest_path) {
            return;
        }
        warn!("macOS icon extraction failed for {}", app_path);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if extract_icon_linux(app_path, dest_path) {
            return;
        }
        warn!("Linux icon extraction failed for {}", app_path);
    }
    // Platforms outside windows/unix have no extraction strategy; the
    // caller degrades to "no icon".
}

/// Extract (or reuse a cached) icon for `app_path`.
///
/// Degrades to `None` — never panics for icon-resolution reasons — when
/// the icon cache is unusable or extraction fails, so one bad app can
/// never take down the whole `get_icons` command. (A poisoned `DbState`
/// mutex still panics on `lock().unwrap()`, like the rest of the
/// codebase; nothing else here can.) A cached path is served *before* the cache
/// directory is touched, so existing icons keep working even when the
/// directory cannot be created. The DB entry is only written when the PNG
/// actually exists on disk.
fn extract_app_icon(app_path: &str, db: &DbState) -> Option<PathBuf> {
    // 1. Cache hit: the file on disk is the source of truth.
    {
        let db = db.lock().unwrap();
        match db.get_icon_path_for_process(app_path) {
            Ok(Some(path)) if path.is_file() => {
                info!("Using cached icon for {} -> {}", app_path, path.display());
                return Some(path);
            }
            Ok(Some(_)) => {}
            Ok(None) => {}
            Err(e) => warn!("Error checking icon cache: {}", e),
        }
    }

    // 2. Resolve and create the cache directory; degrade to "no icon".
    let assets_path = icons_cache_dir();
    if let Err(e) = verify_create_assets_dir(&assets_path) {
        warn!(
            "Icon cache directory {} is not usable: {}",
            assets_path.display(),
            e
        );
        return None;
    }

    // 3. Extract, and only record the cache entry when the file exists.
    let id = blake3::hash(app_path.as_bytes()).to_hex();
    let icon_path = assets_path.join(format!("{id}.png"));

    if !icon_path.is_file() {
        copy_app_icon(app_path, &icon_path);
        if !icon_path.is_file() {
            warn!("Icon extraction failed for {}", app_path);
            return None;
        }
        if let Err(e) = db.lock().unwrap().upsert_icon_entry(app_path, &icon_path) {
            warn!("Failed to upsert icon entry: {}", e);
        }
    }

    Some(icon_path)
}

pub fn get_icons_path(grouped_entries: &[GroupedEntry], db: &DbState) -> Vec<IconEntry> {
    let icons_entries: Vec<IconEntry> = grouped_entries
        .iter()
        .filter_map(|group| {
            extract_app_icon(&group.name, db).map(|icon_path| IconEntry {
                process_path: group.name.clone(),
                icon_path,
            })
        })
        .collect();

    info!("Found {} icons", icons_entries.len());

    icons_entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use std::sync::Mutex;
    use tempfile::TempDir;

    /// Serialises the one test that mutates `ACTIVITY_ASSETS_DIR` against
    /// any future env-touching test: std's env setters are not safe
    /// against concurrent readers in other threads.
    static ENV_MUTEX: Mutex<()> = Mutex::new(());

    /// Removes `ACTIVITY_ASSETS_DIR` on drop, so the override cannot leak
    /// when a test body panics (a `remove_var` after `f()` would be skipped
    /// during unwind, leaving the variable pointing at a temp dir whose
    /// `Drop` has already deleted it).
    struct AssetsOverride;

    impl Drop for AssetsOverride {
        fn drop(&mut self) {
            std::env::remove_var(ASSETS_DIR_ENV);
        }
    }

    /// Run `f` with `ACTIVITY_ASSETS_DIR` pointed at `dir`, then unset it —
    /// even if `f` panics. The override guard is dropped before the mutex
    /// is released, so no other env-mutating test can observe the window
    /// between the unset and the release.
    fn with_assets_override<T>(dir: &Path, f: impl FnOnce() -> T) -> T {
        let _mutex = ENV_MUTEX
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::env::set_var(ASSETS_DIR_ENV, dir);
        let _override = AssetsOverride;
        f()
    }

    fn temp_db() -> (TempDir, Mutex<Database>) {
        let dir = TempDir::new().expect("create temp dir");
        let db = Database::open(&dir.path().join("icons.duckdb")).expect("open test db");
        (dir, Mutex::new(db))
    }

    #[test]
    fn resolve_icons_dir_honors_the_override_contract() {
        let dir = TempDir::new().unwrap();
        let custom = dir.path().join("custom-icons");

        assert_eq!(resolve_icons_dir(Some(custom.to_str().unwrap())), custom);
        // Trailing whitespace cannot create a near-miss directory.
        let padded = format!("  {}  ", custom.display());
        assert_eq!(resolve_icons_dir(Some(&padded)), custom);
        // Empty and whitespace-only overrides fall through to the default.
        assert_eq!(resolve_icons_dir(Some("")), default_icons_dir_or_fallback());
        assert_eq!(
            resolve_icons_dir(Some("   ")),
            default_icons_dir_or_fallback()
        );
        assert_eq!(resolve_icons_dir(None), default_icons_dir_or_fallback());

        // The default is absolute and ends in the shared app folder, on
        // every branch (app-data or exe-dir fallback).
        let default = default_icons_dir_or_fallback();
        assert!(default.is_absolute());
        assert!(default.ends_with(ASSETS_DIR_NAME.join("/")));
    }

    #[test]
    fn verify_create_assets_dir_reports_unusable_paths() {
        let dir = TempDir::new().unwrap();

        // A regular file squatting on the path is an error, not a panic.
        let blocker = dir.path().join("blocked");
        std::fs::write(&blocker, b"not a directory").unwrap();
        assert!(verify_create_assets_dir(&blocker).is_err());

        // Fresh nested paths are created; re-running is a no-op success.
        let nested = dir.path().join("a").join("b");
        verify_create_assets_dir(&nested).unwrap();
        assert!(nested.is_dir());
        verify_create_assets_dir(&nested).unwrap();
    }

    #[test]
    fn extract_app_icon_serves_cache_hits_even_when_the_dir_is_unusable() {
        let (dir, db) = temp_db();

        // A cached entry pointing at a real file.
        let cache_dir = dir.path().join("cache");
        std::fs::create_dir_all(&cache_dir).unwrap();
        let cached = cache_dir.join("cached.png");
        std::fs::write(&cached, b"png-bytes").unwrap();
        db.lock()
            .unwrap()
            .upsert_icon_entry("C:\\app.exe", &cached)
            .unwrap();

        // The override points at a *file*, so creating the cache directory
        // would fail — but the cached hit is served before the directory is
        // touched (item 45 reordering; the old code panicked here).
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let found = with_assets_override(&blocker, || extract_app_icon("C:\\app.exe", &db));
        assert_eq!(found, Some(cached));
    }

    #[test]
    fn failed_extraction_returns_none_and_writes_no_cache_entry() {
        let (dir, db) = temp_db();
        let cache_dir = dir.path().join("cache");

        // The stem of this path names no real program, so extraction
        // cannot succeed; the failure must degrade to None with nothing
        // written to the DB (upsert-only-on-success) and no stray PNG
        // left in the cache directory.
        let app = "C:\\does-not-exist-anywhere\\zzz-no-such-app-42.exe";
        let found = with_assets_override(&cache_dir, || extract_app_icon(app, &db));
        assert_eq!(found, None);
        assert!(db
            .lock()
            .unwrap()
            .get_icon_path_for_process(app)
            .unwrap()
            .is_none());
        let leftover = std::fs::read_dir(&cache_dir).unwrap().flatten().count();
        assert_eq!(leftover, 0);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_extraction_produces_a_real_png_and_caches_it() {
        // End-to-end on the platform this repo is developed on: extract a
        // binary that ships with Windows and pin the whole chain —
        // PowerShell extraction, a real PNG on disk, the DB upsert, and a
        // second call served from cache without re-extracting.
        let system_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let exe = system_root.join("System32").join("notepad.exe");
        if !exe.is_file() {
            eprintln!("skipping: {} not found", exe.display());
            return;
        }
        let (dir, db) = temp_db();
        let cache_dir = dir.path().join("cache");
        let exe_str = exe.to_str().unwrap();

        let found = with_assets_override(&cache_dir, || extract_app_icon(exe_str, &db));
        let icon_path = found.expect("extraction should succeed for a Windows binary");
        assert_eq!(
            icon_path.extension().and_then(|ext| ext.to_str()),
            Some("png")
        );
        // PNG magic bytes: System.Drawing really wrote an image.
        let bytes = std::fs::read(&icon_path).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        // Cached in the DB under the process path.
        assert_eq!(
            db.lock()
                .unwrap()
                .get_icon_path_for_process(exe_str)
                .unwrap(),
            Some(icon_path.clone())
        );
        // Second call: served from the cache, no re-extraction.
        let again = with_assets_override(&cache_dir, || extract_app_icon(exe_str, &db));
        assert_eq!(again, Some(icon_path));
        assert!(dir.path().join("icons.duckdb").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_extraction_converts_a_bundle_icon() {
        // Runs on macOS only: Finder.app ships with every macOS release.
        let bundle = Path::new("/System/Library/CoreServices/Finder.app");
        if !bundle.is_dir() {
            eprintln!("skipping: {} not found", bundle.display());
            return;
        }
        let dir = TempDir::new().unwrap();
        let dest = dir.path().join("finder.png");
        assert!(extract_icon_macos(
            &bundle.join("Contents/MacOS/Finder").to_string_lossy(),
            &dest
        ));
        let bytes = std::fs::read(&dest).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_extraction_reads_desktop_entries_and_theme_dirs() {
        // Runs on Linux only, entirely against a fixture tree: the
        // directory lists are injected, so no real system state is needed.
        let dir = TempDir::new().unwrap();
        let applications = dir.path().join("applications");
        let themes = dir.path().join("icons");
        std::fs::create_dir_all(&applications).unwrap();
        std::fs::create_dir_all(themes.join("48x48").join("apps")).unwrap();

        // A desktop entry whose Exec= names the test executable, and the
        // theme file its Icon= points at.
        std::fs::write(
            applications.join("zzz-test-app.desktop"),
            b"[Desktop Entry]\nName=ZZZ Test\nExec=/usr/bin/zzz-test-app %U\nIcon=zzz-test-app\n",
        )
        .unwrap();
        std::fs::write(
            themes.join("48x48").join("apps").join("zzz-test-app.png"),
            b"fake-png",
        )
        .unwrap();

        let dest = dir.path().join("out.png");
        assert!(extract_icon_linux_with(
            "zzz-test-app",
            &dest,
            std::slice::from_ref(&applications),
            std::slice::from_ref(&themes),
        ));
        assert_eq!(std::fs::read(&dest).unwrap(), b"fake-png");

        // Without a matching desktop entry, the executable's own stem is
        // the fallback icon name.
        std::fs::write(themes.join("solo-app.png"), b"solo-png").unwrap();
        let dest2 = dir.path().join("solo.png");
        assert!(extract_icon_linux_with(
            "solo-app",
            &dest2,
            std::slice::from_ref(&applications),
            std::slice::from_ref(&themes),
        ));
        assert_eq!(std::fs::read(&dest2).unwrap(), b"solo-png");
    }
}
