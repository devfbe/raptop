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
//! Used by the process, disk, network, connections and container tables.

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

/// Work out where each column lands, so a click can be mapped back to it.
///
/// Returns `(x_start, x_end)` per column, with `x_end` exclusive, using the
/// same layout ratatui's `Table` applies to the same constraints. A table that
/// wants clickable headers records these once per frame; the alternative is
/// guessing at column positions in the click handler, which drifts the moment
/// a column is added or the width changes.
pub(crate) fn header_hit_zones(
    area: ratatui::layout::Rect,
    widths: &[ratatui::layout::Constraint],
    spacing: u16,
) -> Vec<(u16, u16)> {
    if widths.is_empty() || area.width == 0 {
        return Vec::new();
    }

    ratatui::layout::Layout::horizontal(widths.to_vec())
        .spacing(spacing)
        .split(area)
        .iter()
        .map(|rect| (rect.x, rect.x + rect.width))
        .collect()
}

/// Find what a click at `x` landed on, given zones tagged with a payload.
///
/// Tables record their header zones as `(x_start, x_end, sort_field)`; this
/// hands back the field whose zone contains `x`, or `None` for a click in the
/// spacing between two columns.
pub(crate) fn zone_at<T: Copy>(zones: &[(u16, u16, T)], x: u16) -> Option<T> {
    zones
        .iter()
        .find(|&&(start, end, _)| x >= start && x < end)
        .map(|&(_, _, payload)| payload)
}

/// The slice of a table's rows that is on screen.
///
/// ratatui's `Table` happily takes every row and scrolls through them itself,
/// but then every row has to be built — every cell formatted — on every
/// frame, even though only a screenful is drawn. Tables here build just the
/// rows in `start..end` and render them with [`RowWindow::state`], whose
/// selection is relative to `start`.
#[derive(Debug, Clone)]
pub(crate) struct RowWindow {
    /// Index of the first row on screen.
    pub start: usize,
    /// One past the last row on screen.
    pub end: usize,
    /// Table state for rendering the rows `start..end`.
    pub state: ratatui::widgets::TableState,
}

impl RowWindow {
    /// The row indices on screen.
    pub(crate) fn range(&self) -> std::ops::Range<usize> {
        self.start..self.end
    }
}

/// Work out which of `total` rows fit into `height` lines, scrolling the
/// way ratatui does: as little as needed to keep the selection in view.
///
/// Updates `state` itself — selection clamped to the rows that exist,
/// offset set to the first row shown — so it keeps describing the full
/// table (click handling reads the offset back).
pub(crate) fn row_window(
    state: &mut ratatui::widgets::TableState,
    total: usize,
    height: usize,
) -> RowWindow {
    let selected = state.selected().map(|i| i.min(total.saturating_sub(1)));
    if total == 0 {
        state.select(None);
    } else {
        state.select(selected);
    }
    let selected = state.selected();

    let height = height.max(1);
    let mut start = state.offset().min(total.saturating_sub(height));
    if let Some(sel) = selected {
        if sel < start {
            start = sel;
        } else if sel >= start + height {
            start = sel + 1 - height;
        }
    }
    *state.offset_mut() = start;

    let end = (start + height).min(total);
    let window_state =
        ratatui::widgets::TableState::default().with_selected(selected.map(|s| s - start));
    RowWindow {
        start,
        end,
        state: window_state,
    }
}

/// Final widths for the columns in `visible` (indices into `columns`).
///
/// Every column gets its minimum width. The columns listed in `growing`
/// as `(column index, widest value it holds)` then share whatever space is
/// left, each up to that widest value — so long values are shown whole when
/// there is room, and a wide terminal does not stretch short ones.
pub(crate) fn grow_columns(
    available_width: u16,
    spacing: u16,
    columns: &[ColumnFit],
    visible: &[usize],
    growing: &[(usize, u16)],
) -> Vec<u16> {
    let mut widths: Vec<u16> = visible.iter().map(|&i| columns[i].min_width).collect();
    let used: u16 = widths.iter().fold(0u16, |sum, &w| sum.saturating_add(w));
    let gaps = spacing.saturating_mul(visible.len().saturating_sub(1) as u16);
    let mut remaining = available_width.saturating_sub(used.saturating_add(gaps));

    // The visible growing columns with how much more each would like,
    // smallest wish first: whatever they leave over goes to the others.
    let mut wishes: Vec<(usize, u16)> = growing
        .iter()
        .filter_map(|&(column, widest)| {
            let slot = visible.iter().position(|&v| v == column)?;
            Some((slot, widest.saturating_sub(widths[slot])))
        })
        .collect();
    wishes.sort_by_key(|&(_, wish)| wish);
    let mut left = wishes.len() as u16;
    for (slot, wish) in wishes {
        let share = remaining / left.max(1);
        let grant = wish.min(share);
        widths[slot] += grant;
        remaining -= grant;
        left -= 1;
    }
    widths
}

/// Case-insensitive substring test; `needle_lower` must be lowercase.
/// Avoids allocating a lowercased copy of `haystack` when it is plain ASCII.
pub(crate) fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let needle = needle_lower.as_bytes();
        needle.is_empty()
            || haystack
                .as_bytes()
                .windows(needle.len())
                .any(|window| window.eq_ignore_ascii_case(needle))
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

/// Width of `text` in terminal cells, the way ratatui lays it out: CJK
/// characters and most emoji take two cells, combining marks none.
pub(crate) fn display_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

/// Shorten `text` to `max_width` display cells, marking the cut with `…`.
///
/// Measures in terminal cells — a CJK character or an emoji takes two — and
/// cuts between characters, never inside one: slicing a `String` at a byte
/// offset inside a multi-byte character panics, and process names and mount
/// points are not guaranteed to be ASCII.
///
/// # Examples
///
/// ```ignore
/// assert_eq!(truncate_with_ellipsis("systemd-journald", 8), "systemd…");
/// assert_eq!(truncate_with_ellipsis("nginx", 8), "nginx");
/// assert_eq!(truncate_with_ellipsis("日本語のプロセス", 5), "日本…");
/// ```
pub(crate) fn truncate_with_ellipsis(text: &str, max_width: usize) -> String {
    use unicode_width::UnicodeWidthChar;

    if max_width == 0 {
        return String::new();
    }
    if display_width(text) <= max_width {
        return text.to_string();
    }
    // One cell goes to the ellipsis.
    let budget = max_width - 1;
    let mut out = String::with_capacity(budget + '…'.len_utf8());
    let mut used = 0;
    for ch in text.chars() {
        let width = ch.width().unwrap_or(0);
        if used + width > budget {
            break;
        }
        used += width;
        out.push(ch);
    }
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
    fn test_row_window_keeps_the_selection_in_view() {
        use ratatui::widgets::TableState;
        let mut state = TableState::default().with_selected(Some(50));
        let window = row_window(&mut state, 100, 10);
        assert_eq!(window.range(), 41..51, "scrolled just enough");
        assert_eq!(window.state.selected(), Some(9), "relative to the window");
        assert_eq!(state.offset(), 41, "the full table's offset is kept up");

        // Moving up within the window does not scroll.
        state.select(Some(45));
        assert_eq!(row_window(&mut state, 100, 10).range(), 41..51);
        // Moving above it scrolls up to the selection.
        state.select(Some(3));
        assert_eq!(row_window(&mut state, 100, 10).range(), 3..13);
    }

    #[test]
    fn test_row_window_clamps_to_the_rows_that_exist() {
        use ratatui::widgets::TableState;
        let mut state = TableState::default().with_selected(Some(500));
        let window = row_window(&mut state, 20, 10);
        assert_eq!(state.selected(), Some(19));
        assert_eq!(window.range(), 10..20);

        let mut state = TableState::default().with_selected(Some(3));
        let window = row_window(&mut state, 0, 10);
        assert_eq!(window.range(), 0..0);
        assert_eq!(state.selected(), None);

        // Fewer rows than lines: everything, from the top.
        let mut state = TableState::default();
        *state.offset_mut() = 7;
        assert_eq!(row_window(&mut state, 5, 10).range(), 0..5);
    }

    #[test]
    fn test_grow_columns_shares_the_leftover_up_to_the_widest_value() {
        let columns = [
            ColumnFit::new(5, 0),
            ColumnFit::new(10, 1),
            ColumnFit::new(10, 2),
        ];
        // 5 + 10 + 10 + 2 gaps = 27; 53 cells leave 26 to share.
        let widths = grow_columns(53, 1, &columns, &[0, 1, 2], &[(1, 14), (2, 60)]);
        assert_eq!(
            widths,
            vec![5, 14, 32],
            "the short one takes 4, the long one the rest"
        );
    }

    #[test]
    fn test_grow_columns_without_room_keeps_the_minimums() {
        let columns = [ColumnFit::new(5, 0), ColumnFit::new(10, 1)];
        assert_eq!(
            grow_columns(10, 1, &columns, &[0, 1], &[(1, 40)]),
            vec![5, 10]
        );
        // A growing column that is not visible is ignored.
        assert_eq!(grow_columns(30, 1, &columns, &[0], &[(1, 40)]), vec![5]);
    }

    #[test]
    fn test_header_hit_zones_follow_the_columns() {
        use ratatui::layout::{Constraint, Rect};

        let area = Rect::new(10, 3, 30, 1);
        let zones = header_hit_zones(
            area,
            &[
                Constraint::Length(7),
                Constraint::Length(6),
                Constraint::Min(5),
            ],
            1,
        );
        assert_eq!(zones.len(), 3);
        assert_eq!(zones[0], (10, 17));
        assert_eq!(zones[1], (18, 24));
        // The last column runs to the end of the area.
        assert_eq!(zones[2].1, 40);
    }

    #[test]
    fn test_header_hit_zones_empty_inputs() {
        use ratatui::layout::Rect;

        assert!(header_hit_zones(Rect::new(0, 0, 20, 1), &[], 1).is_empty());
    }

    #[test]
    fn test_zone_at_maps_a_click_to_its_column() {
        let zones = vec![(10, 17, "pid"), (18, 24, "cpu"), (25, 40, "command")];
        assert_eq!(zone_at(&zones, 10), Some("pid"));
        assert_eq!(zone_at(&zones, 16), Some("pid"));
        assert_eq!(zone_at(&zones, 18), Some("cpu"));
        assert_eq!(zone_at(&zones, 39), Some("command"));
    }

    #[test]
    fn test_zone_at_returns_none_in_the_gaps_and_outside() {
        let zones = vec![(10, 17, "pid"), (18, 24, "cpu")];
        assert_eq!(zone_at(&zones, 17), None, "the spacing between columns");
        assert_eq!(zone_at(&zones, 9), None);
        assert_eq!(zone_at(&zones, 99), None);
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
    fn test_truncate_with_ellipsis_never_splits_a_character() {
        // Byte slicing would panic in the middle of these characters.
        assert_eq!(truncate_with_ellipsis("Größenwahn", 5), "Größ…");
        assert_eq!(truncate_with_ellipsis("café", 4), "café");
    }

    #[test]
    fn test_truncate_with_ellipsis_counts_display_cells() {
        // CJK characters and most emoji take two cells each.
        assert_eq!(truncate_with_ellipsis("日本語のプロセス", 4), "日…");
        assert_eq!(truncate_with_ellipsis("日本語のプロセス", 5), "日本…");
        assert_eq!(truncate_with_ellipsis("日本", 4), "日本");
        assert_eq!(truncate_with_ellipsis("🦖raptor", 4), "🦖r…");
        for max in 0..20 {
            let cut = truncate_with_ellipsis("日本語のプロセス名🦖", max);
            assert!(display_width(&cut) <= max, "{cut:?} wider than {max}");
        }
    }

    #[test]
    fn test_contains_ignore_case() {
        assert!(contains_ignore_case("NetworkManager", "manager"));
        assert!(contains_ignore_case("anything", ""));
        assert!(!contains_ignore_case("sshd", "nginx"));
        assert!(
            contains_ignore_case("Größe", "größe"),
            "non-ASCII falls back"
        );
    }

    #[test]
    fn test_display_width_counts_cells() {
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("日本"), 4);
        assert_eq!(display_width("🧠 cpu"), 6);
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
