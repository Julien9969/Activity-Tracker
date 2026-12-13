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
//! - [`entries_from_json`] parses that JSON back (roadmap item 15's import):
//!   anything that is not a valid export document is rejected with a
//!   descriptive error rather than silently imported.

use crate::shared::structs::ActivityEntry;
use chrono::{DateTime, SecondsFormat, Utc};
use std::path::PathBuf;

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

/// One JSON export object. Mirrors [`entries_to_json`]'s camelCase keys;
/// the two booleans default to `false` so a hand-edited or foreign file
/// that omits them still imports.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RowDto {
    start_time: String,
    end_time: String,
    title: String,
    process_path: String,
    app_name: String,
    #[serde(default)]
    is_idle: bool,
    #[serde(default)]
    is_audio_playing: bool,
}

/// Parses a JSON export document (the output of [`entries_to_json`]) back
/// into rows. Malformed JSON, wrong shapes and invalid timestamps are
/// rejected with a descriptive error — importing a broken file must fail
/// loudly instead of half-populating the database.
pub fn entries_from_json(text: &str) -> Result<Vec<ActivityEntry>, String> {
    let rows: Vec<RowDto> =
        serde_json::from_str(text).map_err(|e| format!("Invalid export JSON: {e}"))?;
    rows.into_iter()
        .map(|row| {
            let parse_ts = |value: &str| -> Result<DateTime<Utc>, String> {
                DateTime::parse_from_rfc3339(value)
                    .map(|dt| dt.with_timezone(&Utc))
                    .map_err(|e| format!("Invalid timestamp \"{value}\": {e}"))
            };
            Ok(ActivityEntry {
                start_time: parse_ts(&row.start_time)?,
                end_time: parse_ts(&row.end_time)?,
                title: row.title,
                process_path: PathBuf::from(row.process_path),
                app_name: row.app_name,
                is_idle: row.is_idle,
                is_audio_playing: row.is_audio_playing,
            })
        })
        .collect()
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

    #[test]
    fn json_round_trips_through_entries_from_json() {
        let rows = [
            entry(
                "2026-01-02T03:04:05.678Z",
                "2026-01-02T04:05:06Z",
                "Café 日本",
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
        let parsed = entries_from_json(&entries_to_json(&rows)).unwrap();
        assert_eq!(parsed.len(), rows.len());
        for (got, want) in parsed.iter().zip(rows.iter()) {
            assert_eq!(got.start_time, want.start_time);
            assert_eq!(got.end_time, want.end_time);
            assert_eq!(got.title, want.title);
            assert_eq!(got.process_path, want.process_path);
            assert_eq!(got.app_name, want.app_name);
            assert_eq!(got.is_idle, want.is_idle);
            assert_eq!(got.is_audio_playing, want.is_audio_playing);
        }
        // An exported empty dataset imports back as zero rows.
        assert!(entries_from_json("[]").unwrap().is_empty());
    }

    #[test]
    fn entries_from_json_rejects_malformed_documents_loudly() {
        // Not JSON at all.
        assert!(entries_from_json("not json").is_err());
        // Valid JSON, wrong shape (the export is an array of objects).
        assert!(entries_from_json("{\"startTime\": 1}").is_err());
        // Right shape, but a timestamp that is not RFC 3339.
        let bad_ts = r#"[{"startTime":"yesterday","endTime":"2026-01-02T04:05:06Z",
                        "title":"t","processPath":"p","appName":"a"}]"#;
        // `.err().unwrap()` rather than `unwrap_err()`: the success type
        // (`ActivityEntry`) does not implement `Debug`, which
        // `unwrap_err()` would require.
        let err = entries_from_json(bad_ts).err().unwrap();
        assert!(err.contains("Invalid timestamp"), "unexpected error: {err}");
        // A missing required field is rejected, not defaulted.
        let missing = r#"[{"startTime":"2026-01-02T03:04:05Z","endTime":"2026-01-02T04:05:06Z",
                           "title":"t","processPath":"p"}]"#;
        assert!(entries_from_json(missing).is_err());
        // The booleans are optional: omitted flags import as false.
        let minimal = r#"[{"startTime":"2026-01-02T03:04:05Z","endTime":"2026-01-02T04:05:06Z",
                           "title":"t","processPath":"p","appName":"a"}]"#;
        let rows = entries_from_json(minimal).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].is_idle && !rows[0].is_audio_playing);
    }
}
