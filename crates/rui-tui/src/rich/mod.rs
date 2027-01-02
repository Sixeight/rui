//! High-DPI inline media helpers for `rui-tui`:
//! - Pure-Rust Mermaid SVG -> Retina PNG diagram rendering (`mermaid`)
//! - Rex terminal detection and exact `TIOCGWINSZ` cell pixel sizing for Kitty Graphics

pub(crate) mod mermaid;

use std::sync::atomic::{AtomicBool, Ordering};

static MERMAID_IMAGES_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Enable or disable high-DPI Mermaid diagram image rendering (used whenever
/// the terminal supports native inline graphics like Rex / Ghostty / Kitty).
pub fn set_mermaid_images_enabled(enabled: bool) {
    MERMAID_IMAGES_ACTIVE.store(enabled, Ordering::SeqCst);
}

/// Returns true if ` ```mermaid ` fences should be rendered as HiDPI inline images.
#[inline]
pub fn mermaid_images_enabled() -> bool {
    MERMAID_IMAGES_ACTIVE.load(Ordering::Relaxed)
}

/// Returns true if this process is running inside a Rex terminal or Rex Block,
/// which natively supports Kitty Graphics Protocol via `libghostty`.
pub fn is_rex_terminal() -> bool {
    let rex_block = std::env::var("REX_BLOCK").ok();
    let term = std::env::var("TERM").ok();
    is_rex_terminal_env(rex_block.as_deref(), term.as_deref())
}

fn is_rex_terminal_env(rex_block: Option<&str>, term: Option<&str>) -> bool {
    rex_block.is_some_and(|v| !v.trim().is_empty())
        || term.is_some_and(|t| t == "xterm-rex" || t.starts_with("rex"))
}

/// Compute the exact cell `(width, height)` in pixels reported by `TIOCGWINSZ`,
/// without Retina supersampling. Kitty `U=1` placements rely on the terminal's
/// true cell pixel dimensions so images match their cell slots without cropping.
pub(crate) fn exact_terminal_cell_size(
    cols: u16,
    rows: u16,
    width_px: u16,
    height_px: u16,
) -> Option<(u16, u16)> {
    if cols == 0 || rows == 0 || width_px == 0 || height_px == 0 {
        return None;
    }
    let cw = (width_px / cols).max(1);
    let ch = (height_px / rows).max(1);
    Some((cw, ch))
}

/// Query the terminal's exact cell `(width, height)` in pixels from `TIOCGWINSZ`
/// for initializing or refreshing `ratatui_image::picker::Picker`.
pub(crate) fn terminal_font_size_for_picker() -> Option<(u16, u16)> {
    let ws = crossterm::terminal::window_size().ok()?;
    exact_terminal_cell_size(ws.columns, ws.rows, ws.width, ws.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_rex_terminal_from_block_or_term_env() {
        assert!(is_rex_terminal_env(Some("block:123"), None));
        assert!(is_rex_terminal_env(None, Some("xterm-rex")));
        assert!(!is_rex_terminal_env(Some(""), Some("xterm-256color")));
        assert!(!is_rex_terminal_env(None, Some("xterm-ghostty")));
    }

    #[test]
    fn picker_cell_size_uses_exact_tiocgwinsz_without_retina_doubling() {
        assert_eq!(
            exact_terminal_cell_size(140, 54, 140 * 8, 54 * 16),
            Some((8, 16))
        );
        assert_eq!(
            exact_terminal_cell_size(140, 54, 140 * 16, 54 * 32),
            Some((16, 32))
        );
        assert_eq!(exact_terminal_cell_size(140, 54, 0, 0), None);
    }
}
