//! The text forms the generic event records use for lists (JSON arrays) as values.

/// The numbers of a JSON array of integers; others are skipped.
pub(crate) fn json_numbers(text: &str) -> Vec<i32> {
    let inner = text.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(',')
        .filter_map(|n| n.trim().parse().ok())
        .collect()
}
