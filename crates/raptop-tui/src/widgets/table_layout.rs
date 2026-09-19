//! # 📏 Responsive Table Column Selection
//!
//! Terminal tables have a fixed budget of columns, and ratatui divides that
//! budget between every column it is given. Hand it thirteen columns in a
//! 70-cell panel and every one of them gets clipped: `17.2%` becomes `17.`,
//! `1600.0` becomes `160`. The numbers are then not merely ugly, they are
//! *wrong* — a reader has no way to tell a clipped value from a real one.
//!
//! This module picks which columns to show instead. Each column declares the
//! width below which it stops being readable and how important it is; the
//! layout keeps the important ones at full width and drops the rest.
//!
//! Used by the process, disk, and network tables.

/// Gap ratatui leaves between two table columns by default.
///
/// The tables in this crate do not override `column_spacing`, so this is what
/// the layout has to budget for between every pair of visible columns.
pub(crate) const TABLE_COLUMN_SPACING: u16 = 1;

/// How a single column competes for horizontal space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ColumnFit {
    /// Width below which this column can no longer be read correctly.
    pub min_width: u16,
    /// Ranking, lower wins. Ties fall back to the column's position.
    pub priority: u8,
}

impl ColumnFit {
    /// Shorthand for building a spec.
    pub(crate) const fn new(min_width: u16, priority: u8) -> Self {
        Self {
            min_width,
            priority,
        }
    }
}

/// Choose the columns that fit into `available_width`, most important first.
///
/// Returns their indices in original (left-to-right) order. `spacing` is the
/// gap ratatui puts between two columns — pass the table's `column_spacing`.
///
/// The highest-priority column is always returned, even in a panel too narrow
/// for it: a table with no columns at all would tell the user nothing.
///
/// # Examples
///
/// ```ignore
/// let cols = [ColumnFit::new(7, 0), ColumnFit::new(15, 2), ColumnFit::new(6, 1)];
/// // 20 cells fit the PID (7) and the CPU% (6) column, not the 15-wide name.
/// assert_eq!(fit_columns(20, 1, &cols), vec![0, 2]);
/// ```
pub(crate) fn fit_columns(available_width: u16, spacing: u16, columns: &[ColumnFit]) -> Vec<usize> {
    if columns.is_empty() {
        return Vec::new();
    }

    let mut order: Vec<usize> = (0..columns.len()).collect();
    order.sort_by_key(|&i| (columns[i].priority, i));

    let mut chosen: Vec<usize> = Vec::with_capacity(columns.len());
    let mut used: u16 = 0;

    for i in order {
        let cost = columns[i].min_width + if chosen.is_empty() { 0 } else { spacing };
        match used.checked_add(cost) {
            Some(total) if total <= available_width => {
                used = total;
                chosen.push(i);
            }
            // Keep going: a narrower column further down the ranking may still fit.
            _ => continue,
        }
    }

    // Never hand back an empty table.
    if chosen.is_empty() {
        let mut first = (0..columns.len()).collect::<Vec<_>>();
        first.sort_by_key(|&i| (columns[i].priority, i));
        chosen.push(first[0]);
    }

    chosen.sort_unstable();
    chosen
}

/// Choose consecutive columns starting at `start`, as many as fit.
///
/// This is the horizontally scrolled case: the user has asked to see the
/// columns beyond `start`, so priority no longer applies — but clipping is
/// still not an answer, so the tail that does not fit is left off.
///
/// `pinned` columns (typically the identifier in column 0) are always included
/// and are charged against the budget first.
pub(crate) fn fit_columns_from(
    available_width: u16,
    spacing: u16,
    min_widths: &[u16],
    pinned: &[usize],
    start: usize,
) -> Vec<usize> {
    let mut chosen: Vec<usize> = Vec::with_capacity(min_widths.len());
    let mut used: u16 = 0;

    let take = |i: usize, used: &mut u16, chosen: &mut Vec<usize>| -> bool {
        let Some(&width) = min_widths.get(i) else {
            return false;
        };
        let cost = width + if chosen.is_empty() { 0 } else { spacing };
        match used.checked_add(cost) {
            Some(total) if total <= available_width => {
                *used = total;
                chosen.push(i);
                true
            }
            _ => false,
        }
    };

    for &i in pinned {
        take(i, &mut used, &mut chosen);
    }

    for i in start..min_widths.len() {
        if pinned.contains(&i) {
            continue;
        }
        if !take(i, &mut used, &mut chosen) {
            break;
        }
    }

    if chosen.is_empty() && !min_widths.is_empty() {
        chosen.push(start.min(min_widths.len() - 1));
    }

    chosen.sort_unstable();
    chosen
}

/// Shorten `text` to `max_chars` display cells, marking the cut with `…`.
///
/// Counts characters, never bytes: slicing a `String` at a byte offset that
/// lands inside a multi-byte character panics, and process names and mount
/// points are not guaranteed to be ASCII.
///
/// # Examples
///
/// ```ignore
/// assert_eq!(truncate_with_ellipsis("systemd-journald", 8), "systemd…");
/// assert_eq!(truncate_with_ellipsis("nginx", 8), "nginx");
/// ```
pub(crate) fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_string();
    }
    let keep = max_chars - 1;
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PID(7,prio0)  Name(15,prio1)  CPU%(6,prio2)  Command(12,prio3)
    fn sample() -> Vec<ColumnFit> {
        vec![
            ColumnFit::new(7, 0),
            ColumnFit::new(15, 1),
            ColumnFit::new(6, 2),
            ColumnFit::new(12, 3),
        ]
    }

    #[test]
    fn test_fit_columns_keeps_everything_when_wide_enough() {
        // 7 + 15 + 6 + 12 + 3 gaps = 43
        assert_eq!(fit_columns(43, 1, &sample()), vec![0, 1, 2, 3]);
        assert_eq!(fit_columns(200, 1, &sample()), vec![0, 1, 2, 3]);
    }

    #[test]
    fn test_fit_columns_drops_lowest_priority_first() {
        // 30 cells: PID + Name + CPU% = 7+15+6+2 gaps = 30, Command is dropped.
        assert_eq!(fit_columns(30, 1, &sample()), vec![0, 1, 2]);
    }

    #[test]
    fn test_fit_columns_returns_original_order() {
        // Only PID and CPU% survive, but they come back left-to-right.
        assert_eq!(fit_columns(14, 1, &sample()), vec![0, 2]);
    }

    #[test]
    fn test_fit_columns_skips_a_column_that_does_not_fit_but_keeps_a_smaller_one() {
        // 14 cells cannot hold Name (15) — CPU% (6) takes the space instead.
        let chosen = fit_columns(14, 1, &sample());
        assert!(!chosen.contains(&1));
        assert!(chosen.contains(&2));
    }

    #[test]
    fn test_fit_columns_never_returns_nothing() {
        // Narrower than even the most important column: show it anyway.
        assert_eq!(fit_columns(3, 1, &sample()), vec![0]);
        assert_eq!(fit_columns(0, 1, &sample()), vec![0]);
    }

    #[test]
    fn test_fit_columns_empty_input() {
        assert!(fit_columns(80, 1, &[]).is_empty());
    }

    #[test]
    fn test_truncate_with_ellipsis_leaves_short_text_alone() {
        assert_eq!(truncate_with_ellipsis("nginx", 8), "nginx");
        assert_eq!(truncate_with_ellipsis("exactly8", 8), "exactly8");
    }

    #[test]
    fn test_truncate_with_ellipsis_marks_the_cut() {
        assert_eq!(truncate_with_ellipsis("systemd-journald", 8), "systemd…");
        assert_eq!(truncate_with_ellipsis("abc", 1), "…");
    }

    #[test]
    fn test_truncate_with_ellipsis_counts_characters_not_bytes() {
        // Byte slicing would panic in the middle of these characters.
        assert_eq!(truncate_with_ellipsis("Größenwahn", 5), "Größ…");
        assert_eq!(truncate_with_ellipsis("日本語のプロセス", 4), "日本語…");
        assert_eq!(truncate_with_ellipsis("café", 4), "café");
    }

    #[test]
    fn test_truncate_with_ellipsis_zero_width() {
        assert_eq!(truncate_with_ellipsis("anything", 0), "");
    }

    #[test]
    fn test_fit_columns_from_takes_a_consecutive_run() {
        let widths = [7, 15, 6, 12, 9];
        // Pinned PID (7) plus columns from index 2: 6 and 12 fit in 7+6+12+2 = 27.
        assert_eq!(fit_columns_from(27, 1, &widths, &[0], 2), vec![0, 2, 3]);
    }

    #[test]
    fn test_fit_columns_from_stops_at_the_first_column_that_does_not_fit() {
        let widths = [7, 15, 6, 12, 9];
        // 7 + 6 + 1 = 14 leaves no room for the 12-wide column.
        assert_eq!(fit_columns_from(14, 1, &widths, &[0], 2), vec![0, 2]);
    }

    #[test]
    fn test_fit_columns_from_without_pinned_columns() {
        let widths = [7, 15, 6];
        assert_eq!(fit_columns_from(22, 1, &widths, &[], 1), vec![1, 2]);
    }

    #[test]
    fn test_fit_columns_from_always_returns_one_column() {
        let widths = [7, 15, 6];
        assert_eq!(fit_columns_from(2, 1, &widths, &[], 1), vec![1]);
    }
}
