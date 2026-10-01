//! Splitting a bar's cells between its coloured segments.
//!
//! A stacked bar (CPU usr/sys/iowait/steal, RAM used/cached/buffers) has a
//! whole number of cells but fractional segments. Rounding each segment on
//! its own can overshoot the bar — four segments of 2.5 cells each round to
//! twelve cells in a ten-cell bar — or turn four 1% slivers into four whole
//! cells. [`split_cells`] hands out the cells so the total is right and each
//! segment is within one cell of its exact share.

/// Split `width` cells between segments covering `fractions` of the bar.
///
/// Each fraction is a share of the whole bar (`0.25` = a quarter). Negative
/// or non-finite ones count as zero, and if they add up to more than the
/// whole bar they are scaled down to fit. The filled cells add up to the
/// rounded total; every segment first gets the whole cells of its share and
/// the cells left over go to the largest remainders (ties: leftmost first).
///
/// # Examples
///
/// ```ignore
/// // Four 2.5-cell segments fill a ten-cell bar exactly.
/// assert_eq!(split_cells(&[0.25, 0.25, 0.25, 0.25], 10), vec![3, 3, 2, 2]);
/// // Four 1% slivers of a 40-cell bar: 1.6 cells in all, so two cells.
/// assert_eq!(split_cells(&[0.01; 4], 40).iter().sum::<usize>(), 2);
/// ```
pub(crate) fn split_cells(fractions: &[f64], width: usize) -> Vec<usize> {
    let clean: Vec<f64> = fractions
        .iter()
        .map(|&f| if f.is_finite() && f > 0.0 { f } else { 0.0 })
        .collect();
    let sum: f64 = clean.iter().sum();
    let scale = if sum > 1.0 { 1.0 / sum } else { 1.0 };

    let exact: Vec<f64> = clean.iter().map(|f| f * scale * width as f64).collect();
    let total = (exact.iter().sum::<f64>().round() as usize).min(width);
    let mut cells: Vec<usize> = exact.iter().map(|e| e.floor() as usize).collect();
    let given: usize = cells.iter().sum();

    let mut by_remainder: Vec<usize> = (0..exact.len()).collect();
    by_remainder.sort_by(|&a, &b| {
        let (ra, rb) = (exact[a] - exact[a].floor(), exact[b] - exact[b].floor());
        rb.total_cmp(&ra).then(a.cmp(&b))
    });
    for &i in by_remainder.iter().take(total.saturating_sub(given)) {
        cells[i] += 1;
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_split_cells_never_overshoots_the_bar() {
        assert_eq!(split_cells(&[0.25, 0.25, 0.25, 0.25], 10), vec![3, 3, 2, 2]);
        assert_eq!(split_cells(&[0.15; 4], 10).iter().sum::<usize>(), 6);
    }

    #[test]
    fn test_split_cells_does_not_inflate_slivers() {
        let cells = split_cells(&[0.01; 4], 40);
        assert_eq!(cells.iter().sum::<usize>(), 2, "{cells:?}");
    }

    #[test]
    fn test_split_cells_scales_down_an_overfull_bar() {
        let cells = split_cells(&[0.8, 0.8], 10);
        assert_eq!(cells, vec![5, 5]);
    }

    #[test]
    fn test_split_cells_ignores_nonsense() {
        assert_eq!(
            split_cells(&[f64::NAN, -0.5, f64::INFINITY, 0.5], 10),
            vec![0, 0, 0, 5]
        );
        assert_eq!(split_cells(&[], 10), Vec::<usize>::new());
        assert_eq!(split_cells(&[0.5], 0), vec![0]);
    }

    #[test]
    fn test_split_cells_stays_close_to_each_share() {
        let fractions = [0.123, 0.456, 0.078, 0.2];
        let cells = split_cells(&fractions, 37);
        for (cell, fraction) in cells.iter().zip(fractions) {
            assert!((*cell as f64 - fraction * 37.0).abs() < 1.0, "{cells:?}");
        }
    }
}
