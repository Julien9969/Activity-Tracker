//! Search across app names and window titles (roadmap item 29).
//!
//! The search page asks for the recorded sessions whose app name or
//! window title contains a typed term. Two properties matter beyond the
//! match itself, and both are pinned by temp-DB tests:
//!
//! - **The term never reaches the SQL text.** It is bound as a parameter
//!   and the LIKE metacharacters (`%`, `_`, `\`) are escaped with a
//!   declared `ESCAPE` character, so a term is matched *literally*:
//!   searching for "100%" finds rows containing "100%", not every row,
//!   and injection attempts like `'; DROP TABLE activityRecords; --`
//!   match nothing and leave the database intact.
//! - **The result shape is the trends session shape** — whole tracked
//!   sessions with an end time, ordered most recent first — so the
//!   client renders results with the same formatters and contract as
//!   the detail pages, and the limit is a bound parameter too.
//!
//! Only tracked time is searched (`is_idle = 0 OR is_audio_playing = 1`,
//! `end_time IS NOT NULL`), consistent with every analytical surface in
//! the app: search finds *recorded activity*, not the idle periods
//! between recordings.

use super::Database;
use crate::shared::structs::TrendSession;

/// Escapes the LIKE/ILIKE metacharacters (`\`, `%`, `_`) with a
/// backslash so the bound pattern matches the term literally. The query
/// declares `ESCAPE '\'`; backslashes in the term are escaped first so
/// an escaped escape character cannot introduce a wildcard.
fn escape_like_pattern(term: &str) -> String {
    let mut escaped = String::with_capacity(term.len() + 8);
    for ch in term.chars() {
        if ch == '\\' || ch == '%' || ch == '_' {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

impl Database {
    /// The recorded sessions whose app name or window title contains
    /// `term` — case-insensitive and literal, see the module docs —
    /// most recent first, at most `limit` rows (roadmap item 29). The
    /// term is trimmed first, so a deep-linked `?q=%20code%20` searches
    /// for "code" exactly like a submitted one; an empty or
    /// whitespace-only term matches nothing without touching the rows:
    /// there is no "match everything" search. A negative limit is
    /// clamped to zero — the bound `LIMIT` must not be negative.
    pub fn search_activity(
        &self,
        term: &str,
        limit: i64,
    ) -> std::result::Result<Vec<TrendSession>, Box<dyn std::error::Error>> {
        let term = term.trim();
        if term.is_empty() {
            return Ok(Vec::new());
        }
        // Substring ("contains") semantics: wrap the escaped term in
        // wildcards so a term matches anywhere inside the app name or
        // title, not only when it is the whole value.
        let pattern = format!("%{}%", escape_like_pattern(term));
        let sql = "SELECT app_name, title,
                          epoch_ms(start_time) AS start_ms,
                          epoch_ms(end_time) - epoch_ms(start_time) AS duration_ms
                   FROM activityRecords
                   WHERE (is_idle = 0 OR is_audio_playing = 1)
                     AND end_time IS NOT NULL
                     AND (app_name ILIKE ?1 ESCAPE '\\' OR title ILIKE ?1 ESCAPE '\\')
                   ORDER BY start_time DESC, id DESC
                   LIMIT ?2";
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(duckdb::params![pattern, limit.max(0)])?;
        let mut sessions = Vec::new();
        while let Some(row) = rows.next()? {
            sessions.push(TrendSession {
                app_name: row.get(0)?,
                title: row.get(1)?,
                start_ms: row.get(2)?,
                duration_ms: row.get(3)?,
            });
        }
        Ok(sessions)
    }
}
