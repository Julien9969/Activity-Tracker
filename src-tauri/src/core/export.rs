//! Roadmap item 14: pure serializers that turn recorded activity rows into
//! CSV and JSON text. Deliberately free of database and Tauri dependencies
//! so the exact exported bytes can be unit-tested; the command layer in
//! `commands.rs` fetches the rows, calls these functions and writes the
//! file the user picked in the native save dialog.
//!
//! Format decisions (see DECISIONS.md, "Export formats"):
//! - Both formats share one timestamp rendering: RFC 3339 in UTC with a
//!   `Z` suffix and fixed three subsecond digits (`SecondsFormat::Millis`).
//!   The database stores `TIMESTAMP` (microsecond precision), so exports
//!   truncate sub-millisecond components — documented deliberately, since
//!   item 15's import must not assume a byte-perfect round trip.
//! - CSV has one header row (`startTime,endTime,title,processPath,appName,
//!   isIdle,isAudioPlaying`, the same camelCase field names as the JSON),
//!   LF line endings, and RFC 4180 quoting: a field containing a comma, a
//!   double quote or a line break is wrapped in quotes with inner quotes
//!   doubled. Booleans are lowercase `true`/`false`.
//! - JSON is a pretty-printed array of camelCase objects; an empty dataset
//!   exports as `[]` (CSV as the header row alone).

use crate::shared::structs::ActivityEntry;
use chrono::{DateTime, SecondsFormat, Utc};

/// One timestamp rendering for both formats, so a CSV row and its JSON
/// object can never disagree about how time is written.
fn timestamp(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The CSV header row, without its trailing newline.
const CSV_HEADER: &str = "startTime,endTime,title,processPath,appName,isIdle,isAudioPlaying";

/// Quotes a CSV field per RFC 4180 when it contains a comma, a double
/// quote or a line break; inner quotes are doubled. Plain fields pass
/// through untouched (spaces need no quoting).
fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// Serializes rows to CSV: one header line, then one line per row in the
/// order given, LF endings, trailing newline included.
pub fn entries_to_csv(entries: &[ActivityEntry]) -> String {
    let mut out = String::with_capacity(entries.len() * 128 + CSV_HEADER.len() + 1);
    out.push_str(CSV_HEADER);
    out.push('\n');
    for entry in entries {
        out.push_str(&csv_field(&timestamp(entry.start_time)));
        out.push(',');
        out.push_str(&csv_field(&timestamp(entry.end_time)));
        out.push(',');
        out.push_str(&csv_field(&entry.title));
        out.push(',');
        out.push_str(&csv_field(&entry.process_path.to_string_lossy()));
        out.push(',');
        out.push_str(&csv_field(&entry.app_name));
        out.push(',');
        out.push_str(entry.is_idle.to_string().as_str());
        out.push(',');
        out.push_str(entry.is_audio_playing.to_string().as_str());
        out.push('\n');
    }
    out
}

/// Serializes rows to a pretty-printed JSON array of camelCase objects.
/// Serialization of these plain values cannot fail; a panic here would be
/// a bug in this function, not a runtime condition to recover from.
pub fn entries_to_json(entries: &[ActivityEntry]) -> String {
    let rows: Vec<serde_json::Value> = entries
        .iter()
        .map(|entry| {
            serde_json::json!({
                "startTime": timestamp(entry.start_time),
                "endTime": timestamp(entry.end_time),
                "title": entry.title,
                "processPath": entry.process_path.to_string_lossy(),
                "appName": entry.app_name,
                "isIdle": entry.is_idle,
                "isAudioPlaying": entry.is_audio_playing,
            })
        })
        .collect();
    serde_json::to_string_pretty(&rows).expect("plain activity values always serialize to JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn ts(rfc3339: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(rfc3339)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn entry(
        start: &str,
        end: &str,
        title: &str,
        app: &str,
        idle: bool,
        audio: bool,
    ) -> ActivityEntry {
        ActivityEntry {
            start_time: ts(start),
            end_time: ts(end),
            title: title.to_string(),
            process_path: PathBuf::from("C:\\Apps\\App\\app.exe"),
            app_name: app.to_string(),
            is_idle: idle,
            is_audio_playing: audio,
        }
    }

    #[test]
    fn csv_quotes_fields_containing_commas_quotes_or_newlines() {
        let tricky = entry(
            "2026-01-02T03:04:05.678Z",
            "2026-01-02T04:05:06Z",
            "Multi\nline \"quoted\", title",
            "Acme, Inc.",
            false,
            true,
        );
        let csv = entries_to_csv(&[tricky]);
        // The exact bytes: quoted title with doubled inner quotes and an
        // embedded newline, quoted app name, fixed-millisecond timestamps
        // (".000Z" when the stored value has no subsecond part).
        assert_eq!(
            csv,
            "startTime,endTime,title,processPath,appName,isIdle,isAudioPlaying\n\
             2026-01-02T03:04:05.678Z,2026-01-02T04:05:06.000Z,\"Multi\n\
             line \"\"quoted\"\", title\",C:\\Apps\\App\\app.exe,\"Acme, Inc.\",false,true\n"
        );
    }

    #[test]
    fn json_round_trips_every_field_and_matches_the_csv_timestamp() {
        let rows = [
            entry(
                "2026-01-02T03:04:05.678Z",
                "2026-01-02T04:05:06Z",
                "Work",
                "App",
                false,
                true,
            ),
            entry(
                "2026-01-03T00:00:00Z",
                "2026-01-03T00:00:01Z",
                "Break",
                "Other",
                true,
                false,
            ),
        ];
        let json = entries_to_json(&rows);
        let parsed: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0],
            serde_json::json!({
                "startTime": "2026-01-02T03:04:05.678Z",
                "endTime": "2026-01-02T04:05:06.000Z",
                "title": "Work",
                "processPath": "C:\\Apps\\App\\app.exe",
                "appName": "App",
                "isIdle": false,
                "isAudioPlaying": true,
            })
        );
        assert_eq!(parsed[1]["isIdle"], serde_json::json!(true));
        // Both formats must render time identically: the same timestamp
        // string appears in the CSV and the JSON.
        assert!(entries_to_csv(&rows).contains("2026-01-02T03:04:05.678Z"));
        assert!(json.contains("2026-01-02T03:04:05.678Z"));
    }

    #[test]
    fn empty_dataset_exports_a_header_only_csv_and_an_empty_json_array() {
        assert_eq!(
            entries_to_csv(&[]),
            "startTime,endTime,title,processPath,appName,isIdle,isAudioPlaying\n"
        );
        assert_eq!(entries_to_json(&[]), "[]");
    }

    #[test]
    fn unicode_survives_both_formats_without_escaping() {
        let rows = [entry(
            "2026-01-02T03:04:05.678Z",
            "2026-01-02T04:05:06Z",
            "Café 日本 — ünïcödé",
            "Appé",
            false,
            false,
        )];
        let csv = entries_to_csv(&rows);
        let json = entries_to_json(&rows);
        assert!(
            csv.contains("Café 日本 — ünïcödé"),
            "CSV lost the unicode title"
        );
        assert!(
            json.contains("Café 日本 — ünïcödé"),
            "JSON lost the unicode title"
        );
        assert!(json.contains("Appé"));
    }
}
