//! Automatic categorization rules (roadmap item 17).
//!
//! The pure matching semantics live here so they are unit-testable without
//! a database and so the collector's insert path and the `backfill` path
//! share one definition of "which rule applies":
//!
//! - Each of the three pattern fields (app, process path, title) is a
//!   case-insensitive **substring** match, trimmed like the exclusion
//!   patterns of roadmap item 10.
//! - A blank (or whitespace-only) pattern does not constrain that field.
//! - A rule matches when **every** non-blank pattern matches (AND), so a
//!   rule with two patterns is stricter than either alone. A rule with all
//!   three blank would match everything — the command layer rejects such
//!   rules on create/update, but the matcher itself stays permissive so a
//!   hand-written database file behaves predictably.
//! - The **lowest** `priority` number wins; ties are broken by the lower
//!   `id` (so rule order is deterministic no matter how rows come back
//!   from the database). `min_by_key` over all matches means the result
//!   never depends on input ordering.
//!
//! The database layer mirrors these semantics for the set-based backfill
//! (`database::backfill_categorization` builds one `CASE` over the same
//! rules); an agreement test pins the two implementations to identical
//! results on a shared fixture.

use crate::shared::structs::CategorizationRule;

/// True when `pattern` matches `value`: both trimmed and lowercased, and a
/// blank pattern matches anything. Substring semantics, same as the
/// exclusion title patterns of roadmap item 10.
pub fn pattern_matches(pattern: &str, value: &str) -> bool {
    let pattern = pattern.trim().to_lowercase();
    pattern.is_empty() || value.to_lowercase().contains(&pattern)
}

/// True when every non-blank pattern of `rule` matches its field.
pub fn rule_matches(
    rule: &CategorizationRule,
    app_name: &str,
    process_path: &str,
    title: &str,
) -> bool {
    pattern_matches(&rule.app_pattern, app_name)
        && pattern_matches(&rule.process_pattern, process_path)
        && pattern_matches(&rule.title_pattern, title)
}

/// The winning rule for one entry: among all matching rules, the one with
/// the lowest `(priority, id)`. `None` when no rule matches — the entry
/// keeps whatever category it already has.
pub fn matching_rule<'a>(
    rules: &'a [CategorizationRule],
    app_name: &str,
    process_path: &str,
    title: &str,
) -> Option<&'a CategorizationRule> {
    rules
        .iter()
        .filter(|rule| rule_matches(rule, app_name, process_path, title))
        .min_by_key(|rule| (rule.priority, rule.id))
}

/// The category id a rule set assigns to one entry, or `None` when nothing
/// matches. This is the single definition the insert path and the backfill
/// are tested against.
pub fn select_category(
    rules: &[CategorizationRule],
    app_name: &str,
    process_path: &str,
    title: &str,
) -> Option<i64> {
    matching_rule(rules, app_name, process_path, title).map(|rule| rule.category_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_patterns(
        id: i64,
        priority: i32,
        category_id: i64,
        app: &str,
        process: &str,
        title: &str,
    ) -> CategorizationRule {
        CategorizationRule {
            id,
            priority,
            app_pattern: app.to_string(),
            process_pattern: process.to_string(),
            title_pattern: title.to_string(),
            category_id,
        }
    }

    #[test]
    fn patterns_are_case_insensitive_substrings() {
        assert!(pattern_matches("Code", "Visual Studio Code"));
        assert!(pattern_matches("code", "VISUAL STUDIO CODE"));
        assert!(pattern_matches("  code  ", "Code"));
        assert!(!pattern_matches("excel", "Code"));
        // Empty and whitespace-only patterns constrain nothing.
        assert!(pattern_matches("", "anything"));
        assert!(pattern_matches("   ", "anything"));
        assert!(pattern_matches("", ""));
    }

    #[test]
    fn a_rule_matches_only_when_every_non_blank_pattern_matches() {
        let rule = with_patterns(1, 1, 10, "Code", "C:\\Program", "project");
        // All three fields match.
        assert!(rule_matches(
            &rule,
            "code - project",
            "C:\\Program Files\\Code.exe",
            "main.rs — Project"
        ));
        // The app matches but the process does not: no match.
        assert!(!rule_matches(
            &rule,
            "Code",
            "D:\\Elsewhere\\Code.exe",
            "project"
        ));
        // Blank fields are wildcards, not "must be empty".
        let app_only = with_patterns(2, 1, 20, "Slack", "", "");
        assert!(rule_matches(
            &app_only,
            "SLACK",
            "C:\\anything",
            "any title at all"
        ));
    }

    #[test]
    fn the_lowest_priority_number_wins() {
        let rules = vec![
            with_patterns(1, 5, 100, "Code", "", ""),
            with_patterns(2, 1, 200, "Code", "", "pull request"),
        ];
        // Both match, but priority 1 outranks priority 5 regardless of id.
        assert_eq!(
            select_category(&rules, "VS Code", "", "Review: pull request #12"),
            Some(200)
        );
        // Without the title, only the lower-ranked rule matches.
        assert_eq!(
            select_category(&rules, "VS Code", "C:\\code.exe", ""),
            Some(100)
        );
    }

    #[test]
    fn priority_ties_are_broken_by_the_lower_id() {
        // Input order must not matter — the winner is defined by (priority, id).
        let a = with_patterns(7, 3, 700, "Spotify", "", "");
        let b = with_patterns(2, 3, 200, "Spotify", "", "");
        assert_eq!(
            select_category(&[a.clone(), b.clone()], "Spotify", "", ""),
            Some(200)
        );
        assert_eq!(select_category(&[b, a], "Spotify", "", ""), Some(200));
    }

    #[test]
    fn negative_and_large_priorities_are_ordered_numerically() {
        let rules = vec![
            with_patterns(1, i32::MIN, 10, "App", "", ""),
            with_patterns(2, 0, 20, "App", "", ""),
            with_patterns(3, i32::MAX, 30, "App", "", ""),
        ];
        assert_eq!(select_category(&rules, "App", "", ""), Some(10));
    }

    #[test]
    fn no_matching_rule_yields_no_category() {
        let rules = vec![with_patterns(1, 1, 10, "Code", "", "")];
        assert_eq!(select_category(&rules, "Spotify", "", "music"), None);
        assert_eq!(select_category(&[], "Code", "", ""), None);
    }

    #[test]
    fn a_catch_all_rule_matches_everything() {
        // All patterns blank: the matcher treats it as universal. (The
        // command layer refuses to create such rules; the matcher stays
        // permissive so hand-written rows behave predictably.)
        let rules = vec![with_patterns(9, 99, 900, "", "", "")];
        assert_eq!(select_category(&rules, "anything", "C:\\x", "t"), Some(900));
    }
}
