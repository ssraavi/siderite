//! Shared rules for describing statements to the SQL macros.

/// Whether `sql` has an outer join, whose optional side makes otherwise
/// `NOT NULL` columns nullable. Errs towards `true` (a keyword inside a
/// literal only costs an `Option`).
///
/// Args:
///     sql: Statement text.
///
/// Returns:
///     `true` when a `LEFT`, `RIGHT` or `FULL` join appears.
pub(crate) fn has_outer_join(sql: &str) -> bool {
    let words: Vec<String> = sql
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_uppercase)
        .collect();
    words.windows(2).any(|pair| {
        matches!(pair[0].as_str(), "LEFT" | "RIGHT" | "FULL")
            && matches!(pair[1].as_str(), "JOIN" | "OUTER")
    })
}

#[cfg(test)]
mod tests {
    use super::has_outer_join;

    #[test]
    fn outer_joins_are_found() {
        assert!(has_outer_join("SELECT * FROM a LEFT JOIN b ON 1"));
        assert!(has_outer_join("select * from a full outer join b on 1"));
        assert!(!has_outer_join("SELECT * FROM a JOIN b ON 1"));
        assert!(!has_outer_join("SELECT left_hand FROM joins"));
    }
}
