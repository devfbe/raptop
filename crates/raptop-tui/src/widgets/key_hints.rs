//! # ⌨️ Contextual Key Hints
//!
//! Most of raptop's keys only do something in one view: `l` filters listeners
//! in the connections view, `c` collapses a tree in the cgroup explorer and
//! sorts by CPU in the process table. The help overlay lists all of them at
//! once, which is the wrong moment — what a user wants to know is what the
//! keys do *here*.
//!
//! This builds the one-line hint that sits in a panel's bottom border, so every
//! view advertises its own keys in the same shape.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::theme::Theme;

/// A key and what it does, e.g. `("s", "sort")`.
pub(crate) type KeyHint<'a> = (&'a str, &'a str);

/// Build a bottom-border hint line: `key`:action, spaced and dimmed.
///
/// Keys are highlighted, descriptions dimmed, so the line reads as a legend
/// rather than competing with the data above it.
pub(crate) fn hint_line<'a>(theme: &Theme, hints: &[KeyHint<'a>]) -> Line<'a> {
    let key_style = Style::default()
        .fg(theme.fg_highlight)
        .add_modifier(Modifier::BOLD);
    let text_style = Style::default().fg(theme.fg_dim);

    let mut spans: Vec<Span> = Vec::with_capacity(hints.len() * 3 + 1);
    spans.push(Span::styled(" ", text_style));

    for (i, (key, action)) in hints.iter().enumerate() {
        spans.push(Span::styled(*key, key_style));
        spans.push(Span::styled(":", text_style));
        spans.push(Span::styled(*action, text_style));
        if i < hints.len() - 1 {
            spans.push(Span::styled("  ", text_style));
        }
    }

    spans.push(Span::styled(" ", text_style));
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_hint_line_in_a_bottom_border() {
        use ratatui::widgets::{Block, Borders};
        let theme = Theme::cyberpunk();
        let backend = ratatui::backend::TestBackend::new(60, 3);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let block = Block::default()
                    .borders(Borders::ALL)
                    .title_bottom(hint_line(
                        &theme,
                        &[
                            ("l", "listen-only"),
                            ("s", "sort"),
                            ("r", "reverse"),
                            ("/", "filter"),
                        ],
                    ));
                frame.render_widget(block, frame.area());
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let screen: Vec<String> = (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        insta::assert_snapshot!("hint_line_in_a_bottom_border", screen.join("\n"));
    }

    fn rendered(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn test_hint_line_reads_as_a_legend() {
        let theme = Theme::cyberpunk();
        let line = hint_line(&theme, &[("s", "sort"), ("r", "reverse")]);
        assert_eq!(rendered(&line), " s:sort  r:reverse ");
    }

    #[test]
    fn test_hint_line_highlights_only_the_keys() {
        let theme = Theme::cyberpunk();
        let line = hint_line(&theme, &[("l", "listen-only")]);
        let key_span = line
            .spans
            .iter()
            .find(|s| s.content == "l")
            .expect("key span");
        assert_eq!(key_span.style.fg, Some(theme.fg_highlight));

        let action_span = line
            .spans
            .iter()
            .find(|s| s.content == "listen-only")
            .expect("action span");
        assert_eq!(action_span.style.fg, Some(theme.fg_dim));
    }

    #[test]
    fn test_hint_line_with_a_single_hint_has_no_trailing_gap() {
        let theme = Theme::cyberpunk();
        let line = hint_line(&theme, &[("Enter", "details")]);
        assert_eq!(rendered(&line), " Enter:details ");
    }

    #[test]
    fn test_hint_line_empty() {
        let theme = Theme::cyberpunk();
        assert_eq!(rendered(&hint_line(&theme, &[])), "  ");
    }
}
