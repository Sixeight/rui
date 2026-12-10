use std::str::FromStr;
use std::sync::OnceLock;

pub use mat::syntax::{default_theme, find_syntax};
use ratatui::{
    style::{Color as TerminalColor, Style},
    text::Span,
};
use syntect::easy::HighlightLines;
use syntect::highlighting::{
    Color, FontStyle, ScopeSelectors, StyleModifier, Theme, ThemeItem, ThemeSet, ThemeSettings,
};
use syntect::parsing::{SyntaxDefinition, SyntaxReference, SyntaxSet};

use crate::ui::theme::{self, ThemeMode};

pub fn syntax_set() -> &'static SyntaxSet {
    static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
    SYNTAX_SET.get_or_init(|| {
        let mut builder = mat::syntax::syntax_set().clone().into_builder();
        builder.add(
            SyntaxDefinition::load_from_str(
                include_str!("syntaxes/Quint.sublime-syntax"),
                false,
                None,
            )
            .expect("invalid built-in Quint syntax"),
        );
        builder.add(
            SyntaxDefinition::load_from_str(
                include_str!("syntaxes/TLA+.sublime-syntax"),
                false,
                None,
            )
            .expect("invalid built-in TLA+ syntax"),
        );
        builder.build()
    })
}

fn color(r: u8, g: u8, b: u8) -> Color {
    Color { r, g, b, a: 0xff }
}

fn theme_item(scope: &str, foreground: Color, font_style: FontStyle) -> ThemeItem {
    ThemeItem {
        scope: ScopeSelectors::from_str(scope).expect("invalid built-in scope selector"),
        style: StyleModifier {
            foreground: Some(foreground),
            background: None,
            font_style: Some(font_style),
        },
    }
}

pub fn default_light_theme() -> Theme {
    Theme {
        name: Some("Rui Light".to_string()),
        author: Some("rui".to_string()),
        settings: ThemeSettings {
            foreground: Some(color(36, 41, 47)),
            background: Some(color(255, 255, 255)),
            caret: Some(color(36, 41, 47)),
            line_highlight: Some(color(244, 243, 239)),
            selection: Some(color(212, 226, 244)),
            gutter: Some(color(255, 255, 255)),
            gutter_foreground: Some(color(118, 114, 128)),
            ..ThemeSettings::default()
        },
        scopes: vec![
            theme_item("comment", color(106, 115, 125), FontStyle::ITALIC),
            theme_item("string", color(10, 48, 105), FontStyle::empty()),
            theme_item("constant.numeric", color(149, 56, 0), FontStyle::empty()),
            theme_item("keyword", color(207, 34, 46), FontStyle::BOLD),
            theme_item("storage", color(207, 34, 46), FontStyle::BOLD),
            theme_item("entity.name", color(130, 80, 223), FontStyle::empty()),
            theme_item("variable", color(36, 41, 47), FontStyle::empty()),
            theme_item("support.type", color(5, 80, 174), FontStyle::empty()),
            theme_item("support.class", color(5, 80, 174), FontStyle::empty()),
            theme_item("meta.path", color(130, 80, 223), FontStyle::empty()),
        ],
    }
}

pub(crate) fn default_theme_for_mode(mode: ThemeMode) -> Theme {
    match mode {
        ThemeMode::Dark => default_theme(),
        ThemeMode::Light => default_light_theme(),
    }
}

pub(crate) fn resolve_theme_for_mode(path: Option<&str>, mode: ThemeMode) -> Theme {
    path.and_then(|path| ThemeSet::get_theme(path).ok())
        .unwrap_or_else(|| default_theme_for_mode(mode))
}

pub fn resolve_theme(path: Option<&str>) -> Theme {
    resolve_theme_for_mode(path, theme::mode())
}

pub fn boost_fg(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    if theme::is_light() {
        // Keep dark syntax colors crisp on light diff tints; only darken colors
        // that would otherwise wash out against light backgrounds.
        let luma = r as f32 * 0.299 + g as f32 * 0.587 + b as f32 * 0.114;
        const MAX_LUMA: f32 = 135.0;
        if luma <= MAX_LUMA {
            return (r, g, b);
        }
        let scale = MAX_LUMA / luma;
        (
            (r as f32 * scale) as u8,
            (g as f32 * scale) as u8,
            (b as f32 * scale) as u8,
        )
    } else {
        mat::syntax::boost_fg(r, g, b)
    }
}

pub fn dim_color(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    if theme::is_light() {
        // Soften context lines gently toward light neutral gray.
        let mix = 0.16;
        let target = 165.0;
        (
            (r as f32 * (1.0 - mix) + target * mix).min(255.0) as u8,
            (g as f32 * (1.0 - mix) + target * mix).min(255.0) as u8,
            (b as f32 * (1.0 - mix) + target * mix).min(255.0) as u8,
        )
    } else {
        mat::syntax::dim_color(r, g, b)
    }
}

pub fn highlight_content_inner(
    content: &str,
    syntax: &SyntaxReference,
    ss: &SyntaxSet,
    theme: &Theme,
    bg: Option<TerminalColor>,
    dim: bool,
) -> Vec<Span<'static>> {
    let mut h = HighlightLines::new(syntax, theme);
    match h.highlight_line(content, ss) {
        Ok(ranges) => ranges
            .into_iter()
            .map(|(style, text)| {
                let (r, g, b) = if dim {
                    dim_color(style.foreground.r, style.foreground.g, style.foreground.b)
                } else if bg.is_some() {
                    boost_fg(style.foreground.r, style.foreground.g, style.foreground.b)
                } else {
                    (style.foreground.r, style.foreground.g, style.foreground.b)
                };
                let fg = TerminalColor::Rgb(r, g, b);
                let mut s = Style::default().fg(fg);
                if let Some(bg) = bg {
                    s = s.bg(bg);
                }
                Span::styled(text.to_string(), s)
            })
            .collect(),
        Err(_) => {
            let mut s = Style::default();
            if let Some(bg) = bg {
                s = s.bg(bg);
            }
            vec![Span::styled(content.to_string(), s)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boost_fg_keeps_dark_syntax_readable_in_light_mode() {
        theme::with_mode(ThemeMode::Light, || {
            assert_eq!(boost_fg(36, 41, 47), (36, 41, 47));
            assert_eq!(boost_fg(207, 34, 46), (207, 34, 46));
            let (r, g, b) = boost_fg(230, 230, 230);
            assert!(r < 150 && g < 150 && b < 150);
        });
    }

    #[test]
    fn resolve_theme_for_mode_selects_dark_and_light_defaults() {
        assert_eq!(
            resolve_theme_for_mode(None, ThemeMode::Dark)
                .name
                .as_deref(),
            Some("Rui Default")
        );
        assert_eq!(
            resolve_theme_for_mode(None, ThemeMode::Light)
                .name
                .as_deref(),
            Some("Rui Light")
        );
    }
}
