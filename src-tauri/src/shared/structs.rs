use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub title: String,
    pub process_path: PathBuf,
    pub app_name: String,
    pub is_idle: bool,
    pub is_audio_playing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IconEntry {
    pub process_path: String,
    pub icon_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupedEntry {
    pub name: String,
    pub total_ms: i64,
}

/// Application settings, persisted as a single JSON document in the
/// `app_settings` table (roadmap item 6). `#[serde(default)]` on the struct
/// means a document saved by an older version that lacks a field falls back
/// to its default — future settings need no migration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Whether the collector records the focused window's activity. When
    /// off, the collector skips every tick instead of writing rows.
    pub active_window_tracking: bool,
    /// Seconds without input after which the user counts as idle; the
    /// collector reads it every tick (roadmap item 7).
    pub idle_timeout_seconds: u64,
    /// Apps excluded from tracking (matched by process name). The collector
    /// starts honouring this in roadmap item 10.
    pub excluded_apps: Vec<String>,
    /// When on, audio playback or a fullscreen window makes a tick that is
    /// idle by time still count as active (videos, calls) — roadmap item 8.
    /// Off by default, so existing behaviour is unchanged until the user
    /// opts in.
    pub fullscreen_and_audio_count_as_active: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            active_window_tracking: true,
            idle_timeout_seconds: 300,
            excluded_apps: Vec::new(),
            fullscreen_and_audio_count_as_active: false,
        }
    }
}

impl fmt::Display for ActivityEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ActivityEntry {{ start_time: {}, end_time: {}, title: {}, process_path: {}, app_name: {}, is_idle: {}, is_audio_playing: {} }}",
            self.start_time,
            self.end_time,
            self.title,
            self.process_path.display(),
            self.app_name,
            self.is_idle,
            self.is_audio_playing
        )
    }
}
