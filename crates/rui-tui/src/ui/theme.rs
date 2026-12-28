//! Shared chrome and diff palette tokens with Dark (Kanagawa Wave) and Light
//! (Kanagawa Lotus–inspired) themes, plus terminal background auto-detection.

use std::sync::{
    Mutex,
    atomic::{AtomicU8, Ordering},
};

use ratatui::style::{Color, Modifier, Style};

use crate::config::ThemePreference;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProbedTerminalColors {
    pub(crate) foreground: Option<(u8, u8, u8)>,
    pub(crate) background: Option<(u8, u8, u8)>,
    pub(crate) cursor_color: Option<(u8, u8, u8)>,
    pub(crate) palette: Vec<(u8, (u8, u8, u8))>,
}

impl ProbedTerminalColors {
    pub(crate) fn is_empty(&self) -> bool {
        self.foreground.is_none()
            && self.background.is_none()
            && self.cursor_color.is_none()
            && self.palette.is_empty()
    }
}

static PROBED_TERMINAL_COLORS: Mutex<Option<ProbedTerminalColors>> = Mutex::new(None);

pub(crate) fn probed_terminal_colors() -> Option<ProbedTerminalColors> {
    PROBED_TERMINAL_COLORS
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
}

fn store_probed_terminal_colors(colors: ProbedTerminalColors) {
    if colors.is_empty() {
        return;
    }
    if let Ok(mut guard) = PROBED_TERMINAL_COLORS.lock() {
        *guard = Some(colors);
    }
}

#[inline]
pub(crate) fn color_is_light(r: u8, g: u8, b: u8) -> bool {
    let luma = (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) / 255.0;
    luma >= 0.5
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    const fn to_u8(self) -> u8 {
        match self {
            Self::Dark => 0,
            Self::Light => 1,
        }
    }

    const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Light,
            _ => Self::Dark,
        }
    }
}

static ACTIVE_THEME: AtomicU8 = AtomicU8::new(ThemeMode::Dark.to_u8());

#[cfg(test)]
thread_local! {
    static TEST_THEME_OVERRIDE: std::cell::Cell<Option<ThemeMode>> = const { std::cell::Cell::new(None) };
}

#[inline]
pub(crate) fn mode() -> ThemeMode {
    #[cfg(test)]
    if let Some(override_mode) = TEST_THEME_OVERRIDE.with(std::cell::Cell::get) {
        return override_mode;
    }
    ThemeMode::from_u8(ACTIVE_THEME.load(Ordering::Relaxed))
}

#[inline]
pub(crate) fn is_light() -> bool {
    mode() == ThemeMode::Light
}

pub(crate) fn set_mode(mode: ThemeMode) {
    ACTIVE_THEME.store(mode.to_u8(), Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn with_mode<T>(mode: ThemeMode, render: impl FnOnce() -> T) -> T {
    struct Reset(Option<ThemeMode>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_THEME_OVERRIDE.with(|cell| cell.set(self.0));
        }
    }
    let previous = TEST_THEME_OVERRIDE.with(|cell| cell.replace(Some(mode)));
    let _reset = Reset(previous);
    render()
}

pub(crate) struct Palette {
    pub(crate) border_focused: Color,
    pub(crate) border: Color,
    pub(crate) separator: Color,

    pub(crate) white: Color,
    pub(crate) gray: Color,
    pub(crate) dark_gray: Color,
    pub(crate) green: Color,
    pub(crate) red: Color,
    pub(crate) yellow: Color,
    pub(crate) cyan: Color,
    pub(crate) blue: Color,
    pub(crate) magenta: Color,
    pub(crate) orange: Color,

    pub(crate) text_body: Color,
    pub(crate) text_muted: Color,

    pub(crate) surface_subtle: Color,
    pub(crate) surface_card: Color,
    pub(crate) surface_header: Color,
    pub(crate) surface_sticky: Color,
    pub(crate) selected_row_bg: Color,
    pub(crate) selected_row_bg_unfocused: Color,
    pub(crate) marked_row_bg: Color,
    pub(crate) marked_selected_row_bg: Color,
    pub(crate) cursor_bg: Color,
    pub(crate) selection_cursor_fg: Color,

    pub(crate) tree_group: Color,
    pub(crate) scope: Color,
    pub(crate) reaction_fg: Color,
    pub(crate) substitution_fg: Color,
    pub(crate) cluster_header_fg: Color,
    pub(crate) expanded_context_bg: Color,
    pub(crate) expanded_context_ln: Color,
    pub(crate) search_match_bg: Color,
    pub(crate) search_match_focused_bg: Color,
    pub(crate) search_inline_bg: Color,
    pub(crate) search_inline_focused_bg: Color,
    pub(crate) search_inline_fg: Color,
    pub(crate) link: Color,

    pub(crate) on_accent_fg: Color,
    pub(crate) caret_fg: Color,
    pub(crate) backdrop_target: (u8, u8, u8),

    // Markdown chrome
    pub(crate) code_block_fg: Color,
    pub(crate) code_block_border_fg: Color,
    pub(crate) inline_code_fg: Color,
    pub(crate) inline_code_bg: Color,
    pub(crate) blockquote_fg: Color,
    pub(crate) blockquote_border_fg: Color,
    pub(crate) table_border_fg: Color,
    pub(crate) media_link_fg: Color,
    pub(crate) suggestion_fg: Color,
    pub(crate) detail_meta_fg: Color,
    pub(crate) detail_dim_fg: Color,
    pub(crate) detail_divider_fg: Color,
    pub(crate) path_accent_fg: Color,
    pub(crate) reply_accent_fg: Color,
    pub(crate) nit_accent_fg: Color,
    pub(crate) ci_warn_fg: Color,
    pub(crate) ci_dim_fg: Color,
    pub(crate) fold_preview_fg: Color,
    pub(crate) image_viewer_bg: Color,
    pub(crate) overlay_badge_fg: Color,
    pub(crate) overlay_badge_bg: Color,

    // Diff view tokens
    pub(crate) bg_added: Color,
    pub(crate) bg_removed: Color,
    pub(crate) bg_added_emph: Color,
    pub(crate) bg_removed_emph: Color,
    pub(crate) bg_gutter_added: Color,
    pub(crate) bg_gutter_removed: Color,
    pub(crate) bg_context: Color,
    pub(crate) fg_line_number: Color,
    pub(crate) bg_range_selection: Color,
    pub(crate) fg_comment_bar: Color,
    pub(crate) bg_pending: Color,
    pub(crate) fg_pending_body: Color,
    pub(crate) fg_pending_bar: Color,
    pub(crate) fg_pending_border: Color,
    pub(crate) bg_hunk_header: Color,
    pub(crate) fg_hunk_func: Color,
    pub(crate) bg_moved_added: Color,
    pub(crate) bg_moved_removed: Color,
    pub(crate) bg_changed_since_refresh: Color,
    pub(crate) bg_gutter_moved_added: Color,
    pub(crate) bg_gutter_moved_removed: Color,
    pub(crate) fg_line_length_marker: Color,
    pub(crate) fg_gutter_added_critical: Color,
    pub(crate) fg_gutter_removed_critical: Color,
    pub(crate) bg_gutter_added_critical: Color,
    pub(crate) bg_gutter_removed_critical: Color,
    pub(crate) bg_hidden_comment: Color,
    pub(crate) fg_fold: Color,
    pub(crate) bg_fold: Color,

    // Mascot tokens
    pub(crate) mascot_body: Color,
    pub(crate) mascot_wing: Color,
    pub(crate) mascot_face: Color,
    pub(crate) mascot_eye: Color,
    pub(crate) mascot_beak: Color,
    pub(crate) mascot_chest: Color,
}

const DARK_PALETTE: Palette = Palette {
    border_focused: Color::Rgb(122, 168, 159), // waveAqua2: #7AA89F
    border: Color::Rgb(84, 84, 109),           // sumiInk6: #54546D
    separator: Color::Rgb(84, 84, 109),

    // Kanagawa Wave dark palette
    white: Color::Rgb(220, 215, 186),     // fujiWhite: #DCD7BA
    gray: Color::Rgb(200, 192, 147),      // oldWhite: #C8C093
    dark_gray: Color::Rgb(114, 113, 105), // fujiGray: #727169
    green: Color::Rgb(152, 187, 108),     // springGreen: #98BB6C
    red: Color::Rgb(228, 104, 118),       // waveRed: #E46876
    yellow: Color::Rgb(230, 195, 132),    // carpYellow: #E6C384
    cyan: Color::Rgb(122, 168, 159),      // waveAqua2: #7AA89F
    blue: Color::Rgb(126, 156, 216),      // crystalBlue: #7E9CD8
    magenta: Color::Rgb(192, 132, 252),   // bright violet: #C084FC
    orange: Color::Rgb(255, 160, 102),    // surimiOrange: #FFA066

    text_body: Color::Rgb(200, 192, 147),
    text_muted: Color::Rgb(114, 113, 105),

    surface_subtle: Color::Rgb(24, 24, 34),
    surface_card: Color::Rgb(31, 31, 42),
    surface_header: Color::Rgb(37, 37, 50),
    surface_sticky: Color::Rgb(33, 38, 54),
    selected_row_bg: Color::Rgb(42, 42, 55),
    selected_row_bg_unfocused: Color::Rgb(32, 32, 44),
    marked_row_bg: Color::Rgb(43, 41, 36),
    marked_selected_row_bg: Color::Rgb(51, 49, 60),
    cursor_bg: Color::Rgb(48, 48, 66),
    selection_cursor_fg: Color::Rgb(255, 224, 130), // bright warm gold: #FFE082

    tree_group: Color::Rgb(147, 138, 169),
    scope: Color::Rgb(196, 182, 232),
    reaction_fg: Color::Rgb(156, 171, 202),
    substitution_fg: Color::Rgb(142, 178, 224),
    cluster_header_fg: Color::Rgb(156, 192, 232),
    expanded_context_bg: Color::Rgb(28, 28, 38),
    expanded_context_ln: Color::Rgb(92, 92, 114),
    search_match_bg: Color::Rgb(66, 56, 30),
    search_match_focused_bg: Color::Rgb(102, 74, 28),
    search_inline_bg: Color::Rgb(166, 132, 56),
    search_inline_focused_bg: Color::Rgb(235, 172, 68),
    search_inline_fg: Color::Rgb(22, 22, 29), // sumiInk0: #16161D
    link: Color::Rgb(126, 156, 216),

    on_accent_fg: Color::Rgb(22, 22, 29),
    caret_fg: Color::Rgb(22, 22, 29),
    backdrop_target: (0, 0, 0),

    code_block_fg: Color::Rgb(201, 209, 217),
    code_block_border_fg: Color::Rgb(74, 82, 96),
    inline_code_fg: Color::Rgb(255, 166, 87),
    inline_code_bg: Color::Rgb(33, 38, 45),
    blockquote_fg: Color::Rgb(139, 148, 158),
    blockquote_border_fg: Color::Rgb(56, 139, 253),
    table_border_fg: Color::Rgb(84, 84, 109),
    media_link_fg: Color::Rgb(120, 180, 255),
    suggestion_fg: Color::Rgb(180, 220, 180),
    detail_meta_fg: Color::Rgb(140, 150, 170),
    detail_dim_fg: Color::Rgb(100, 105, 120),
    detail_divider_fg: Color::Rgb(80, 85, 100),
    path_accent_fg: Color::Rgb(130, 180, 255),
    reply_accent_fg: Color::Rgb(180, 220, 130),
    nit_accent_fg: Color::Rgb(180, 180, 100),
    ci_warn_fg: Color::Rgb(255, 196, 140),
    ci_dim_fg: Color::Rgb(160, 165, 175),
    fold_preview_fg: Color::Rgb(205, 210, 220),
    image_viewer_bg: Color::Rgb(22, 22, 29),
    overlay_badge_fg: Color::Rgb(220, 215, 186),
    overlay_badge_bg: Color::Rgb(22, 22, 29),

    bg_added: Color::Rgb(22, 42, 34),
    bg_removed: Color::Rgb(58, 30, 36),
    bg_added_emph: Color::Rgb(34, 86, 50),
    bg_removed_emph: Color::Rgb(124, 48, 54),
    bg_gutter_added: Color::Rgb(29, 64, 44),
    bg_gutter_removed: Color::Rgb(96, 40, 46),
    bg_context: Color::Rgb(24, 24, 32),
    fg_line_number: Color::Rgb(110, 114, 132),
    bg_range_selection: Color::Rgb(52, 44, 74),
    fg_comment_bar: Color::Rgb(92, 92, 118),
    bg_pending: Color::Rgb(42, 36, 26),
    fg_pending_body: Color::Rgb(220, 212, 178),
    fg_pending_bar: Color::Rgb(186, 152, 74),
    fg_pending_border: Color::Rgb(136, 110, 52),
    bg_hunk_header: Color::Rgb(29, 36, 52),
    fg_hunk_func: Color::Rgb(156, 171, 202),
    bg_moved_added: Color::Rgb(26, 36, 58),
    bg_moved_removed: Color::Rgb(44, 30, 56),
    bg_changed_since_refresh: Color::Rgb(26, 40, 32),
    bg_gutter_moved_added: Color::Rgb(32, 52, 92),
    bg_gutter_moved_removed: Color::Rgb(68, 38, 86),
    fg_line_length_marker: Color::Rgb(96, 96, 120),
    fg_gutter_added_critical: Color::Rgb(158, 224, 136),
    fg_gutter_removed_critical: Color::Rgb(255, 130, 138),
    bg_gutter_added_critical: Color::Rgb(38, 88, 54),
    bg_gutter_removed_critical: Color::Rgb(126, 48, 54),
    bg_hidden_comment: Color::Rgb(28, 36, 54),
    fg_fold: Color::Rgb(134, 154, 192),
    bg_fold: Color::Rgb(26, 30, 44),

    mascot_body: Color::Rgb(84, 108, 118),
    mascot_wing: Color::Rgb(122, 168, 159), // waveAqua2
    mascot_face: Color::Rgb(220, 215, 186), // fujiWhite
    mascot_eye: Color::Rgb(31, 31, 40),     // sumiInk3
    mascot_beak: Color::Rgb(230, 195, 132), // carpYellow
    mascot_chest: Color::Rgb(155, 168, 166),
};

const LIGHT_PALETTE: Palette = Palette {
    border_focused: Color::Rgb(38, 110, 108), // deep lotus aqua
    border: Color::Rgb(186, 182, 174),
    separator: Color::Rgb(186, 182, 174),

    // Kanagawa Lotus / GitHub Light high-contrast ink palette
    white: Color::Rgb(31, 31, 40),        // primary ink: #1F1F28
    gray: Color::Rgb(67, 67, 79),         // secondary ink: #43434F
    dark_gray: Color::Rgb(118, 114, 128), // muted ink: #767280
    green: Color::Rgb(45, 122, 58),       // #2D7A3A
    red: Color::Rgb(196, 48, 62),         // #C4303E
    yellow: Color::Rgb(154, 103, 0),      // #9A6700
    cyan: Color::Rgb(38, 110, 108),       // #266E6C
    blue: Color::Rgb(28, 98, 178),        // #1C62B2
    magenta: Color::Rgb(137, 54, 196),    // #8936C4
    orange: Color::Rgb(186, 82, 22),      // #BA5216

    text_body: Color::Rgb(67, 67, 79),
    text_muted: Color::Rgb(118, 114, 128),

    surface_subtle: Color::Rgb(244, 243, 239),
    surface_card: Color::Rgb(236, 234, 228),
    surface_header: Color::Rgb(230, 228, 221),
    surface_sticky: Color::Rgb(226, 232, 242),
    selected_row_bg: Color::Rgb(222, 232, 244),
    selected_row_bg_unfocused: Color::Rgb(236, 237, 240),
    marked_row_bg: Color::Rgb(248, 240, 222),
    marked_selected_row_bg: Color::Rgb(235, 232, 226),
    cursor_bg: Color::Rgb(212, 226, 244),
    selection_cursor_fg: Color::Rgb(140, 72, 0), // deep amber: #8C4800

    tree_group: Color::Rgb(106, 92, 142),
    scope: Color::Rgb(102, 76, 158),
    reaction_fg: Color::Rgb(78, 96, 134),
    substitution_fg: Color::Rgb(42, 98, 164),
    cluster_header_fg: Color::Rgb(42, 94, 152),
    expanded_context_bg: Color::Rgb(245, 245, 242),
    expanded_context_ln: Color::Rgb(148, 146, 158),
    search_match_bg: Color::Rgb(252, 238, 178),
    search_match_focused_bg: Color::Rgb(248, 206, 112),
    search_inline_bg: Color::Rgb(246, 212, 112),
    search_inline_focused_bg: Color::Rgb(240, 172, 64),
    search_inline_fg: Color::Rgb(31, 31, 40),
    link: Color::Rgb(28, 98, 178),

    on_accent_fg: Color::Rgb(255, 255, 255),
    caret_fg: Color::Rgb(255, 255, 255),
    backdrop_target: (245, 244, 240),

    code_block_fg: Color::Rgb(36, 41, 47),
    code_block_border_fg: Color::Rgb(186, 182, 174),
    inline_code_fg: Color::Rgb(168, 66, 20),
    inline_code_bg: Color::Rgb(234, 232, 226),
    blockquote_fg: Color::Rgb(96, 102, 112),
    blockquote_border_fg: Color::Rgb(28, 98, 178),
    table_border_fg: Color::Rgb(186, 182, 174),
    media_link_fg: Color::Rgb(28, 98, 178),
    suggestion_fg: Color::Rgb(28, 100, 44),
    detail_meta_fg: Color::Rgb(100, 108, 122),
    detail_dim_fg: Color::Rgb(132, 136, 146),
    detail_divider_fg: Color::Rgb(186, 182, 174),
    path_accent_fg: Color::Rgb(28, 98, 178),
    reply_accent_fg: Color::Rgb(45, 122, 58),
    nit_accent_fg: Color::Rgb(142, 104, 18),
    ci_warn_fg: Color::Rgb(168, 86, 16),
    ci_dim_fg: Color::Rgb(118, 122, 132),
    fold_preview_fg: Color::Rgb(46, 48, 58),
    image_viewer_bg: Color::Rgb(244, 243, 239),
    overlay_badge_fg: Color::Rgb(31, 31, 40),
    overlay_badge_bg: Color::Rgb(236, 234, 228),

    bg_added: Color::Rgb(224, 246, 228),
    bg_removed: Color::Rgb(252, 228, 230),
    bg_added_emph: Color::Rgb(172, 228, 184),
    bg_removed_emph: Color::Rgb(246, 184, 190),
    bg_gutter_added: Color::Rgb(204, 238, 212),
    bg_gutter_removed: Color::Rgb(248, 206, 212),
    bg_context: Color::Rgb(248, 248, 245),
    fg_line_number: Color::Rgb(140, 142, 152),
    bg_range_selection: Color::Rgb(218, 212, 244),
    fg_comment_bar: Color::Rgb(152, 150, 168),
    bg_pending: Color::Rgb(252, 244, 220),
    fg_pending_body: Color::Rgb(62, 52, 28),
    fg_pending_bar: Color::Rgb(178, 132, 34),
    fg_pending_border: Color::Rgb(196, 164, 88),
    bg_hunk_header: Color::Rgb(226, 236, 248),
    fg_hunk_func: Color::Rgb(78, 96, 134),
    bg_moved_added: Color::Rgb(222, 234, 250),
    bg_moved_removed: Color::Rgb(240, 226, 248),
    bg_changed_since_refresh: Color::Rgb(224, 244, 228),
    bg_gutter_moved_added: Color::Rgb(186, 210, 244),
    bg_gutter_moved_removed: Color::Rgb(220, 192, 238),
    fg_line_length_marker: Color::Rgb(186, 184, 196),
    fg_gutter_added_critical: Color::Rgb(20, 110, 44),
    fg_gutter_removed_critical: Color::Rgb(186, 28, 42),
    bg_gutter_added_critical: Color::Rgb(174, 228, 186),
    bg_gutter_removed_critical: Color::Rgb(246, 180, 188),
    bg_hidden_comment: Color::Rgb(226, 236, 248),
    fg_fold: Color::Rgb(76, 98, 138),
    bg_fold: Color::Rgb(236, 239, 246),

    mascot_body: Color::Rgb(74, 96, 108),
    mascot_wing: Color::Rgb(38, 110, 108), // deep lotus aqua
    mascot_face: Color::Rgb(242, 238, 226),
    mascot_eye: Color::Rgb(31, 31, 40),
    mascot_beak: Color::Rgb(186, 120, 24),
    mascot_chest: Color::Rgb(142, 156, 162),
};

#[inline]
pub(crate) fn palette() -> &'static Palette {
    match mode() {
        ThemeMode::Dark => &DARK_PALETTE,
        ThemeMode::Light => &LIGHT_PALETTE,
    }
}

#[inline]
pub(crate) fn border_focused() -> Color {
    palette().border_focused
}
#[inline]
pub(crate) fn border() -> Color {
    palette().border
}
#[inline]
pub(crate) fn separator_color() -> Color {
    palette().separator
}
#[inline]
pub(crate) fn white() -> Color {
    palette().white
}
#[inline]
pub(crate) fn gray() -> Color {
    palette().gray
}
#[inline]
pub(crate) fn dark_gray() -> Color {
    palette().dark_gray
}
#[inline]
pub(crate) fn green() -> Color {
    palette().green
}
#[inline]
pub(crate) fn red() -> Color {
    palette().red
}
#[inline]
pub(crate) fn yellow() -> Color {
    palette().yellow
}
#[inline]
pub(crate) fn cyan() -> Color {
    palette().cyan
}
#[inline]
pub(crate) fn blue() -> Color {
    palette().blue
}
#[inline]
pub(crate) fn magenta() -> Color {
    palette().magenta
}
#[inline]
pub(crate) fn orange() -> Color {
    palette().orange
}
#[inline]
pub(crate) fn text_body() -> Color {
    palette().text_body
}
#[inline]
pub(crate) fn text_muted() -> Color {
    palette().text_muted
}
#[inline]
pub(crate) fn surface_subtle() -> Color {
    palette().surface_subtle
}
#[inline]
pub(crate) fn surface_card() -> Color {
    palette().surface_card
}
#[inline]
pub(crate) fn surface_header() -> Color {
    palette().surface_header
}
#[inline]
pub(crate) fn surface_sticky() -> Color {
    palette().surface_sticky
}
#[inline]
pub(crate) fn selected_row_bg() -> Color {
    palette().selected_row_bg
}
#[inline]
pub(crate) fn selected_row_bg_unfocused() -> Color {
    palette().selected_row_bg_unfocused
}
#[inline]
pub(crate) fn marked_row_bg() -> Color {
    palette().marked_row_bg
}
#[inline]
pub(crate) fn marked_selected_row_bg() -> Color {
    palette().marked_selected_row_bg
}
#[inline]
pub(crate) fn cursor_bg() -> Color {
    palette().cursor_bg
}
#[inline]
pub(crate) fn tree_group() -> Color {
    palette().tree_group
}
#[inline]
pub(crate) fn scope() -> Color {
    palette().scope
}
#[inline]
pub(crate) fn reaction_fg() -> Color {
    palette().reaction_fg
}
#[inline]
pub(crate) fn substitution_fg() -> Color {
    palette().substitution_fg
}
#[inline]
pub(crate) fn cluster_header_fg() -> Color {
    palette().cluster_header_fg
}
#[inline]
pub(crate) fn expanded_context_bg() -> Color {
    palette().expanded_context_bg
}
#[inline]
pub(crate) fn expanded_context_ln() -> Color {
    palette().expanded_context_ln
}
#[inline]
pub(crate) fn search_match_bg() -> Color {
    palette().search_match_bg
}
#[inline]
pub(crate) fn search_match_focused_bg() -> Color {
    palette().search_match_focused_bg
}
#[inline]
pub(crate) fn search_inline_bg() -> Color {
    palette().search_inline_bg
}
#[inline]
pub(crate) fn search_inline_focused_bg() -> Color {
    palette().search_inline_focused_bg
}
#[inline]
pub(crate) fn search_inline_fg() -> Color {
    palette().search_inline_fg
}
#[inline]
pub(crate) fn link() -> Color {
    palette().link
}
#[inline]
pub(crate) fn on_accent_fg() -> Color {
    palette().on_accent_fg
}
#[inline]
pub(crate) fn code_block_fg() -> Color {
    palette().code_block_fg
}
#[inline]
pub(crate) fn code_block_border_fg() -> Color {
    palette().code_block_border_fg
}
#[inline]
pub(crate) fn inline_code_fg() -> Color {
    palette().inline_code_fg
}
#[inline]
pub(crate) fn inline_code_bg() -> Color {
    palette().inline_code_bg
}
#[inline]
pub(crate) fn blockquote_fg() -> Color {
    palette().blockquote_fg
}
#[inline]
pub(crate) fn blockquote_border_fg() -> Color {
    palette().blockquote_border_fg
}
#[inline]
pub(crate) fn table_border_fg() -> Color {
    palette().table_border_fg
}
#[inline]
pub(crate) fn mascot_body() -> Color {
    palette().mascot_body
}
#[inline]
pub(crate) fn mascot_wing() -> Color {
    palette().mascot_wing
}
#[inline]
pub(crate) fn mascot_face() -> Color {
    palette().mascot_face
}
#[inline]
pub(crate) fn mascot_eye() -> Color {
    palette().mascot_eye
}
#[inline]
pub(crate) fn mascot_beak() -> Color {
    palette().mascot_beak
}
#[inline]
pub(crate) fn mascot_chest() -> Color {
    palette().mascot_chest
}

pub(crate) const SELECTION_MARKER: &str = "\u{25B6} ";
pub(crate) const SELECTION_MARKER_BLANK: &str = "  ";
pub(crate) const VERTICAL_SEPARATOR: &str = " \u{2502} ";

pub(crate) fn panel_border(focused: bool) -> Style {
    Style::default().fg(if focused { border_focused() } else { border() })
}

pub(crate) fn separator() -> Style {
    Style::default().fg(separator_color())
}

pub(crate) fn body() -> Style {
    Style::default().fg(text_body())
}

pub(crate) fn muted() -> Style {
    Style::default().fg(text_muted())
}

pub(crate) fn emphasis(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

pub(crate) fn selection_cursor_fg() -> Color {
    palette().selection_cursor_fg
}

pub(crate) fn selection_cursor_style() -> Style {
    emphasis(selection_cursor_fg())
}

pub(crate) fn input_text() -> Style {
    Style::default().fg(white())
}

pub(crate) fn input_caret() -> Style {
    let p = palette();
    Style::default().fg(p.caret_fg).bg(p.white)
}

pub(crate) fn resolve_env_override(value: Option<&str>) -> Option<ThemePreference> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "auto" => Some(ThemePreference::Auto),
        "dark" => Some(ThemePreference::Dark),
        "light" => Some(ThemePreference::Light),
        _ => None,
    }
}

pub(crate) fn effective_preference(config_pref: ThemePreference) -> ThemePreference {
    resolve_env_override(std::env::var("RUI_THEME").ok().as_deref()).unwrap_or(config_pref)
}

pub(crate) fn resolve_non_interactive_mode(config_pref: ThemePreference) -> ThemeMode {
    match effective_preference(config_pref) {
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
        ThemePreference::Auto => detect_from_colorfgbg(std::env::var("COLORFGBG").ok().as_deref())
            .unwrap_or(ThemeMode::Dark),
    }
}

pub(crate) fn should_probe_terminal(config_pref: ThemePreference) -> bool {
    use std::io::IsTerminal;
    effective_preference(config_pref) == ThemePreference::Auto
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
}

pub(crate) fn detect_from_colorfgbg(value: Option<&str>) -> Option<ThemeMode> {
    let bg = value?.rsplit(';').next()?.trim().parse::<u8>().ok()?;
    Some(match bg {
        0..=6 | 8 => ThemeMode::Dark,
        7 | 9..=15 => ThemeMode::Light,
        _ => return None,
    })
}

fn parse_osc_hex_channel_u8(hex: &str) -> Option<u8> {
    let digits = hex.len();
    if !(1..=4).contains(&digits) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let raw = u32::from_str_radix(hex, 16).ok()?;
    let max = (1u32 << (digits * 4)) - 1;
    Some(
        ((raw as f32 / max as f32) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8,
    )
}

fn parse_osc_color_spec(spec: &str) -> Option<(u8, u8, u8)> {
    let spec = spec.trim();
    if let Some(rgb) = spec
        .strip_prefix("rgb:")
        .or_else(|| spec.strip_prefix("rgba:"))
    {
        let mut channels = rgb.split('/');
        Some((
            parse_osc_hex_channel_u8(channels.next()?)?,
            parse_osc_hex_channel_u8(channels.next()?)?,
            parse_osc_hex_channel_u8(channels.next()?)?,
        ))
    } else if let Some(hex) = spec.strip_prefix('#')
        && hex.len() == 6
        && hex.is_ascii()
    {
        Some((
            parse_osc_hex_channel_u8(&hex[0..2])?,
            parse_osc_hex_channel_u8(&hex[2..4])?,
            parse_osc_hex_channel_u8(&hex[4..6])?,
        ))
    } else {
        None
    }
}

/// Extract OSC 10 (foreground), OSC 11 (background), OSC 12 (cursor), and
/// OSC 4 (ANSI palette) color replies from a terminal probe buffer.
pub(crate) fn parse_terminal_colors_reply(reply: &[u8]) -> ProbedTerminalColors {
    let text = String::from_utf8_lossy(reply);
    let mut colors = ProbedTerminalColors::default();
    let mut rest = text.as_ref();

    while let Some(osc_start) = rest.find("\x1b]") {
        let after_osc = &rest[osc_start + 2..];
        let payload_end = after_osc
            .find(['\x07', '\x1b', '\u{9c}'])
            .unwrap_or(after_osc.len());
        let payload = &after_osc[..payload_end];
        rest = &after_osc[payload_end..];

        let Some((code, body)) = payload.split_once(';') else {
            continue;
        };
        match code {
            "10" => {
                if let Some(rgb) = parse_osc_color_spec(body) {
                    colors.foreground = Some(rgb);
                }
            }
            "11" => {
                if let Some(rgb) = parse_osc_color_spec(body) {
                    colors.background = Some(rgb);
                }
            }
            "12" => {
                if let Some(rgb) = parse_osc_color_spec(body) {
                    colors.cursor_color = Some(rgb);
                }
            }
            "4" => {
                let mut parts = body.split(';');
                while let (Some(idx_str), Some(spec)) = (parts.next(), parts.next()) {
                    if let Ok(index) = idx_str.trim().parse::<u8>()
                        && let Some(rgb) = parse_osc_color_spec(spec)
                    {
                        colors.palette.push((index, rgb));
                    }
                }
            }
            _ => {}
        }
    }

    colors
}

/// Parse CSI `?997;<1|2>n` (DEC mode 2031 color scheme DSR) or OSC 11
/// (`]11;rgb:RRRR/GGGG/BBBB`, `]11;rgba:...`, or `]11;#RRGGBB`) replies from a
/// terminal probe buffer.
pub(crate) fn parse_terminal_theme_reply(reply: &[u8]) -> Option<ThemeMode> {
    let text = String::from_utf8_lossy(reply);
    if text.contains("\x1b[?997;2n") {
        return Some(ThemeMode::Light);
    }
    if text.contains("\x1b[?997;1n") {
        return Some(ThemeMode::Dark);
    }

    let (r, g, b) = parse_terminal_colors_reply(reply).background?;
    Some(if color_is_light(r, g, b) {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    })
}

/// Probe the terminal's light/dark preference and live colors using CSI `?996n`,
/// OSC 10/11/12, and OSC 4 (ANSI 0..=15), bounded by a DSR `\x1b[5n` sentinel
/// and a short `poll(2)` deadline so it never blocks or leaks a reader thread.
/// Must run in raw mode before the crossterm event stream starts.
#[cfg(unix)]
pub(crate) fn probe_terminal_theme_mode() -> Option<ThemeMode> {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    const PROBE_QUERY: &[u8] = concat!(
        "\x1b[?996n",
        "\x1b]10;?\x1b\\",
        "\x1b]11;?\x1b\\",
        "\x1b]12;?\x1b\\",
        "\x1b]4;0;?\x1b\\\x1b]4;1;?\x1b\\\x1b]4;2;?\x1b\\\x1b]4;3;?\x1b\\",
        "\x1b]4;4;?\x1b\\\x1b]4;5;?\x1b\\\x1b]4;6;?\x1b\\\x1b]4;7;?\x1b\\",
        "\x1b]4;8;?\x1b\\\x1b]4;9;?\x1b\\\x1b]4;10;?\x1b\\\x1b]4;11;?\x1b\\",
        "\x1b]4;12;?\x1b\\\x1b]4;13;?\x1b\\\x1b]4;14;?\x1b\\\x1b]4;15;?\x1b\\",
        "\x1b[5n",
    )
    .as_bytes();

    let mut stdout = std::io::stdout().lock();
    if stdout.write_all(PROBE_QUERY).is_err() || stdout.flush().is_err() {
        return detect_from_colorfgbg(std::env::var("COLORFGBG").ok().as_deref());
    }
    drop(stdout);

    let stdin_fd = std::io::stdin().as_raw_fd();
    let deadline = Instant::now() + Duration::from_millis(150);
    let mut reply = Vec::with_capacity(768);
    let mut chunk = [0u8; 256];

    while reply.len() < 2048 {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let timeout_ms = remaining.as_millis().min(150) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd: stdin_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` points to a valid single `pollfd` struct for the duration of the syscall.
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if ready <= 0 || (pfd.revents & libc::POLLIN) == 0 {
            break;
        }
        // SAFETY: `chunk` is a valid writable buffer of `chunk.len()` bytes.
        let read = unsafe {
            libc::read(
                stdin_fd,
                chunk.as_mut_ptr().cast::<libc::c_void>(),
                chunk.len(),
            )
        };
        if read <= 0 {
            break;
        }
        reply.extend_from_slice(&chunk[..read as usize]);
        if reply.windows(4).any(|w| w == b"\x1b[0n") {
            break;
        }
    }

    store_probed_terminal_colors(parse_terminal_colors_reply(&reply));

    parse_terminal_theme_reply(&reply)
        .or_else(|| detect_from_colorfgbg(std::env::var("COLORFGBG").ok().as_deref()))
}

#[cfg(not(unix))]
pub(crate) fn probe_terminal_theme_mode() -> Option<ThemeMode> {
    detect_from_colorfgbg(std::env::var("COLORFGBG").ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_terminal_theme_reply_detects_mode_2031_and_osc11() {
        assert_eq!(
            parse_terminal_theme_reply(b"\x1b[?997;2n\x1b[0n"),
            Some(ThemeMode::Light)
        );
        assert_eq!(
            parse_terminal_theme_reply(b"\x1b[?997;1n\x1b[0n"),
            Some(ThemeMode::Dark)
        );
        assert_eq!(
            parse_terminal_theme_reply(b"\x1b]11;rgb:ffff/ffff/ffff\x07\x1b[0n"),
            Some(ThemeMode::Light)
        );
        assert_eq!(
            parse_terminal_theme_reply(b"\x1b]11;rgb:f2f2/ecec/bcbc\x1b\\\x1b[0n"),
            Some(ThemeMode::Light)
        );
        assert_eq!(
            parse_terminal_theme_reply(b"\x1b]11;rgb:1f1f/1f1f/2828\x1b\\\x1b[0n"),
            Some(ThemeMode::Dark)
        );
        assert_eq!(
            parse_terminal_theme_reply(b"\x1b]11;rgb:ff/ff/ff\x07"),
            Some(ThemeMode::Light)
        );
        assert_eq!(
            parse_terminal_theme_reply(b"\x1b]11;rgba:ffff/ffff/ffff/cccc\x1b\\\x1b[0n"),
            Some(ThemeMode::Light)
        );
        assert_eq!(
            parse_terminal_theme_reply(b"\x1b]11;#ffffff\x07\x1b[0n"),
            Some(ThemeMode::Light)
        );
        assert_eq!(
            parse_terminal_theme_reply(b"\x1b]11;#1f1f28\x07\x1b[0n"),
            Some(ThemeMode::Dark)
        );
        assert_eq!(parse_terminal_theme_reply(b"\x1b[0n"), None);
        // 6-byte non-ASCII / invalid-UTF8 payloads after '#' must not panic on byte slicing.
        assert_eq!(
            parse_terminal_theme_reply("\x1b]11;#日本\x07".as_bytes()),
            None
        );
        assert_eq!(parse_terminal_theme_reply(b"\x1b]11;#\xff\xff\x07"), None);
    }

    #[test]
    fn parse_terminal_colors_reply_extracts_fg_bg_cursor_and_palette() {
        let reply = concat!(
            "\x1b[?997;2n",
            "\x1b]10;rgb:1f1f/2323/2828\x1b\\",
            "\x1b]11;rgb:ffff/ffff/ffff\x07",
            "\x1b]12;#0969da\x1b\\",
            "\x1b]4;1;rgb:cfcf/2222/2e2e\x1b\\",
            "\x1b]4;2;rgb:1111/6363/2929;4;rgb:0909/6969/dada\x07",
            "\x1b[0n",
        );
        let parsed = parse_terminal_colors_reply(reply.as_bytes());
        assert_eq!(parsed.foreground, Some((0x1f, 0x23, 0x28)));
        assert_eq!(parsed.background, Some((0xff, 0xff, 0xff)));
        assert_eq!(parsed.cursor_color, Some((0x09, 0x69, 0xda)));
        assert_eq!(
            parsed.palette,
            vec![
                (1, (0xcf, 0x22, 0x2e)),
                (2, (0x11, 0x63, 0x29)),
                (4, (0x09, 0x69, 0xda)),
            ]
        );
    }

    #[test]
    fn detect_from_colorfgbg_maps_ansi_background_indices() {
        assert_eq!(detect_from_colorfgbg(Some("0;15")), Some(ThemeMode::Light));
        assert_eq!(detect_from_colorfgbg(Some("15;0")), Some(ThemeMode::Dark));
        assert_eq!(
            detect_from_colorfgbg(Some("default;default;7")),
            Some(ThemeMode::Light)
        );
        assert_eq!(detect_from_colorfgbg(Some("7;8")), Some(ThemeMode::Dark));
        assert_eq!(detect_from_colorfgbg(Some("invalid")), None);
        assert_eq!(detect_from_colorfgbg(None), None);
    }

    #[test]
    fn resolve_env_override_parses_known_values_case_insensitively() {
        assert_eq!(
            resolve_env_override(Some("light")),
            Some(ThemePreference::Light)
        );
        assert_eq!(
            resolve_env_override(Some("DARK")),
            Some(ThemePreference::Dark)
        );
        assert_eq!(
            resolve_env_override(Some(" Auto ")),
            Some(ThemePreference::Auto)
        );
        assert_eq!(resolve_env_override(Some("unknown")), None);
        assert_eq!(resolve_env_override(None), None);
    }

    #[test]
    fn with_mode_switches_palette_for_current_thread_only() {
        assert_eq!(mode(), ThemeMode::Dark);
        let dark_white = white();
        let light_white = with_mode(ThemeMode::Light, || {
            assert_eq!(mode(), ThemeMode::Light);
            white()
        });
        assert_ne!(dark_white, light_white);
        assert_eq!(mode(), ThemeMode::Dark);
    }

    #[test]
    fn palettes_use_explicit_rgb_instead_of_terminal_ansi_black_or_white() {
        for palette in [&DARK_PALETTE, &LIGHT_PALETTE] {
            for color in [
                palette.search_inline_fg,
                palette.on_accent_fg,
                palette.caret_fg,
                palette.image_viewer_bg,
                palette.overlay_badge_fg,
                palette.overlay_badge_bg,
            ] {
                assert!(
                    !matches!(color, Color::Black | Color::White),
                    "expected explicit RGB token, got {color:?}"
                );
            }
        }
    }

    #[test]
    fn magenta_tokens_use_bright_violet_for_clear_separation_from_gray() {
        assert_eq!(DARK_PALETTE.magenta, Color::Rgb(192, 132, 252));
        assert_eq!(LIGHT_PALETTE.magenta, Color::Rgb(137, 54, 196));
    }

    #[test]
    fn dark_moved_gutter_symbols_maintain_readable_contrast() {
        fn rel_luma(c: Color) -> f64 {
            let Color::Rgb(r, g, b) = c else {
                panic!("expected rgb");
            };
            let chan = |v: u8| {
                let s = f64::from(v) / 255.0;
                if s <= 0.03928 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * chan(r) + 0.7152 * chan(g) + 0.0722 * chan(b)
        }
        fn contrast(a: Color, b: Color) -> f64 {
            let (la, lb) = (rel_luma(a), rel_luma(b));
            (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
        }

        let added_ratio = contrast(DARK_PALETTE.blue, DARK_PALETTE.bg_gutter_moved_added);
        let removed_ratio = contrast(DARK_PALETTE.magenta, DARK_PALETTE.bg_gutter_moved_removed);
        assert!(
            added_ratio >= 4.0,
            "dark moved-added gutter contrast too low: {added_ratio:.2}"
        );
        assert!(
            removed_ratio >= 4.0,
            "dark moved-removed gutter contrast too low: {removed_ratio:.2}"
        );
    }
}
