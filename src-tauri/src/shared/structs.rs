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

#[derive(Debug)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IconEntry {
    pub process_path: String,
    pub icon_path: PathBuf,
}

#[derive(Debug)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupedEntry {
    pub key: String,
    pub total_ms: i64,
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
