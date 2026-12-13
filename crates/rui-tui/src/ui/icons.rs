//! Icon mode resolution (Nerd Font vs Unicode fallback) and CI status glyphs.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use crate::config::IconPreference;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum IconMode {
    Unicode = 0,
    Nerd = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CiIconKind {
    Success,
    Failure,
    Running,
    Pending,
    Unknown,
}

static ICON_MODE: AtomicU8 = AtomicU8::new(IconMode::Unicode as u8);

#[cfg(test)]
thread_local! {
    static TEST_ICON_MODE_OVERRIDE: std::cell::Cell<Option<IconMode>> = const { std::cell::Cell::new(None) };
}

pub fn mode() -> IconMode {
    #[cfg(test)]
    if let Some(override_mode) = TEST_ICON_MODE_OVERRIDE.with(std::cell::Cell::get) {
        return override_mode;
    }
    match ICON_MODE.load(Ordering::Relaxed) {
        1 => IconMode::Nerd,
        _ => IconMode::Unicode,
    }
}

pub(crate) fn set_mode(mode: IconMode) {
    ICON_MODE.store(mode as u8, Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn with_mode<T>(mode: IconMode, render: impl FnOnce() -> T) -> T {
    struct Reset(Option<IconMode>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_ICON_MODE_OVERRIDE.with(|cell| cell.set(self.0));
        }
    }
    let previous = TEST_ICON_MODE_OVERRIDE.with(|cell| cell.replace(Some(mode)));
    let _reset = Reset(previous);
    render()
}

pub(crate) fn resolve_env_override(value: Option<&str>) -> Option<IconPreference> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "auto" => Some(IconPreference::Auto),
        "nerd" => Some(IconPreference::Nerd),
        "unicode" => Some(IconPreference::Unicode),
        _ => None,
    }
}

pub(crate) fn effective_preference(config_pref: IconPreference) -> IconPreference {
    resolve_env_override(std::env::var("RUI_ICONS").ok().as_deref()).unwrap_or(config_pref)
}

pub(crate) fn resolve_mode(config_pref: IconPreference) -> IconMode {
    match effective_preference(config_pref) {
        IconPreference::Nerd => IconMode::Nerd,
        IconPreference::Unicode => IconMode::Unicode,
        IconPreference::Auto => {
            if detect_nerd_font() {
                IconMode::Nerd
            } else {
                IconMode::Unicode
            }
        }
    }
}

pub(crate) fn detect_terminal_builtin_nerd_font(
    term_program: Option<&str>,
    term: Option<&str>,
    ghostty_resources: Option<&str>,
    wezterm_exe: Option<&str>,
) -> bool {
    let has_non_empty = |v: Option<&str>| v.is_some_and(|s| !s.trim().is_empty());
    if has_non_empty(ghostty_resources) || has_non_empty(wezterm_exe) {
        return true;
    }
    if term_program.is_some_and(|tp| {
        let lower = tp.trim().to_ascii_lowercase();
        lower == "ghostty" || lower == "wezterm"
    }) {
        return true;
    }
    term.is_some_and(|t| {
        let lower = t.trim().to_ascii_lowercase();
        lower == "xterm-ghostty" || lower == "wezterm"
    })
}

pub(crate) fn is_ssh_session(
    ssh_connection: Option<&str>,
    ssh_client: Option<&str>,
    ssh_tty: Option<&str>,
) -> bool {
    [ssh_connection, ssh_client, ssh_tty]
        .into_iter()
        .any(|v| v.is_some_and(|s| !s.trim().is_empty()))
}

pub(crate) fn filename_looks_like_nerd_font(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    let is_font = lower.ends_with(".ttf")
        || lower.ends_with(".otf")
        || lower.ends_with(".ttc")
        || lower.ends_with(".otc");
    if !is_font {
        return false;
    }
    let stem = filename
        .rsplit_once('.')
        .map_or(filename, |(prefix, _)| prefix);
    let lower_stem = stem.to_ascii_lowercase();
    if ["nerdfont", "nerd font", "nerd-font", "nerd_font"]
        .iter()
        .any(|needle| lower_stem.contains(needle))
    {
        return true;
    }
    let bytes = stem.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'N' && bytes[i + 1] == b'F' {
            let next = bytes.get(i + 2).copied();
            if matches!(next, None | Some(b'-' | b'_' | b' ' | b'M' | b'P')) {
                return true;
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    false
}

fn dir_contains_nerd_font(dir: &Path, remaining_depth: usize) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(name) = entry.file_name().to_str()
            && filename_looks_like_nerd_font(name)
        {
            return true;
        }
        if remaining_depth > 0
            && entry.file_type().is_ok_and(|ft| ft.is_dir())
            && dir_contains_nerd_font(&path, remaining_depth - 1)
        {
            return true;
        }
    }
    false
}

pub(crate) fn has_nerd_font_in_dirs(dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|dir| dir_contains_nerd_font(dir, 3))
}

fn local_font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Library/Fonts"));
        }
        dirs.push(PathBuf::from("/Library/Fonts"));
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(xdg_data) = std::env::var_os("XDG_DATA_HOME")
            && !xdg_data.is_empty()
        {
            dirs.push(PathBuf::from(xdg_data).join("fonts"));
        } else if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/share/fonts"));
        }
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".fonts"));
        }
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        dirs.push(PathBuf::from("/usr/share/fonts"));
    }
    dirs
}

fn detect_nerd_font() -> bool {
    if detect_terminal_builtin_nerd_font(
        std::env::var("TERM_PROGRAM").ok().as_deref(),
        std::env::var("TERM").ok().as_deref(),
        std::env::var("GHOSTTY_RESOURCES_DIR").ok().as_deref(),
        std::env::var("WEZTERM_EXECUTABLE").ok().as_deref(),
    ) {
        return true;
    }
    if is_ssh_session(
        std::env::var("SSH_CONNECTION").ok().as_deref(),
        std::env::var("SSH_CLIENT").ok().as_deref(),
        std::env::var("SSH_TTY").ok().as_deref(),
    ) {
        return false;
    }
    has_nerd_font_in_dirs(&local_font_dirs())
}

pub(crate) fn ci_symbol(kind: CiIconKind) -> &'static str {
    ci_symbol_for_mode(mode(), kind)
}

pub(crate) fn ci_symbol_for_mode(mode: IconMode, kind: CiIconKind) -> &'static str {
    match (mode, kind) {
        (IconMode::Unicode, CiIconKind::Success) => "✓",
        (IconMode::Unicode, CiIconKind::Failure) => "✗",
        (IconMode::Unicode, CiIconKind::Running) => "○",
        (IconMode::Unicode, CiIconKind::Pending) => "‖",
        (IconMode::Unicode, CiIconKind::Unknown) => "·",
        // Compact Codicons (U+EA60..U+EBEB) share one scale group without heavy
        // surrounding circles, matching neighboring gutter markers in size while
        // aligning on the same vertical axis.
        (IconMode::Nerd, CiIconKind::Success) => "\u{eab2}", // nf-cod-check
        (IconMode::Nerd, CiIconKind::Failure) => "\u{ea76}", // nf-cod-close
        (IconMode::Nerd, CiIconKind::Running) => "\u{eabc}", // nf-cod-circle
        (IconMode::Nerd, CiIconKind::Pending) => "\u{ead1}", // nf-cod-debug_pause
        (IconMode::Nerd, CiIconKind::Unknown) => "\u{eb8a}", // nf-cod-circle_small_filled
    }
}

pub(crate) fn selection_marker() -> &'static str {
    selection_marker_for_mode(mode())
}

pub(crate) fn selection_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => super::theme::SELECTION_MARKER,
        IconMode::Nerd => "\u{eab6} ", // nf-cod-chevron_right
    }
}

pub(crate) fn group_chevron(collapsed: bool) -> &'static str {
    group_chevron_for_mode(mode(), collapsed)
}

pub(crate) fn group_chevron_for_mode(mode: IconMode, collapsed: bool) -> &'static str {
    match (mode, collapsed) {
        (IconMode::Unicode, true) => "▸",
        (IconMode::Unicode, false) => "▾",
        (IconMode::Nerd, true) => "\u{eab6}", // nf-cod-chevron_right
        (IconMode::Nerd, false) => "\u{eab4}", // nf-cod-chevron_down
    }
}

pub(crate) fn agent_marker(state: Option<&str>) -> &'static str {
    agent_marker_for_mode(mode(), state)
}

pub(crate) fn agent_marker_for_mode(mode: IconMode, state: Option<&str>) -> &'static str {
    match (mode, state) {
        (IconMode::Unicode, Some("blocked")) => "? ",
        (IconMode::Unicode, Some("error")) => "! ",
        (IconMode::Unicode, _) => "⚙ ",
        (IconMode::Nerd, Some("blocked")) => "\u{eb32} ", // nf-cod-question
        (IconMode::Nerd, Some("error")) => "\u{ea87} ",   // nf-cod-error
        (IconMode::Nerd, _) => "\u{ec10} ",               // nf-cod-sparkle
    }
}

pub(crate) fn conflict_marker() -> &'static str {
    conflict_marker_for_mode(mode())
}

pub(crate) fn conflict_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "⚠ ",
        IconMode::Nerd => "\u{ea6c} ", // nf-cod-warning
    }
}

pub(crate) fn muted_marker() -> &'static str {
    muted_marker_for_mode(mode())
}

pub(crate) fn muted_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "⊘ ",
        IconMode::Nerd => "\u{eabd} ", // nf-cod-circle_slash
    }
}

pub(crate) fn pr_state_marker(draft: bool, auto_merge: bool) -> &'static str {
    pr_state_marker_for_mode(mode(), draft, auto_merge)
}

pub(crate) fn pr_state_marker_for_mode(
    mode: IconMode,
    draft: bool,
    auto_merge: bool,
) -> &'static str {
    match (mode, draft, auto_merge) {
        (IconMode::Unicode, _, true) => "◉ ",
        (IconMode::Unicode, false, false) => "● ",
        (IconMode::Unicode, true, false) => "◌ ",
        (IconMode::Nerd, _, true) => "\u{eafe} ", // nf-cod-git_merge
        (IconMode::Nerd, false, false) => "\u{ea64} ", // nf-cod-git_pull_request
        (IconMode::Nerd, true, false) => "\u{ebdb} ", // nf-cod-git_pull_request_draft
    }
}

pub(crate) fn pr_merged_marker() -> &'static str {
    pr_merged_marker_for_mode(mode())
}

pub(crate) fn pr_merged_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "● ",
        IconMode::Nerd => "\u{eafe} ", // nf-cod-git_merge
    }
}

pub(crate) fn pr_closed_marker() -> &'static str {
    pr_closed_marker_for_mode(mode())
}

pub(crate) fn pr_closed_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "× ",
        IconMode::Nerd => "\u{ebda} ", // nf-cod-git_pull_request_closed
    }
}

pub(crate) fn ci_legend_symbols() -> &'static str {
    ci_legend_symbols_for_mode(mode())
}

pub(crate) fn ci_legend_symbols_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "✓ / ✗ / ○ / ‖ / ·",
        IconMode::Nerd => "\u{eab2} / \u{ea76} / \u{eabc} / \u{ead1} / \u{eb8a}",
    }
}

pub(crate) fn agent_legend_symbols() -> &'static str {
    agent_legend_symbols_for_mode(mode())
}

pub(crate) fn agent_legend_symbols_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "⚙ / ?",
        IconMode::Nerd => "\u{ec10} / \u{eb32}",
    }
}

pub(crate) fn muted_conflict_legend_symbols() -> &'static str {
    muted_conflict_legend_symbols_for_mode(mode())
}

pub(crate) fn muted_conflict_legend_symbols_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "⊘   ⚠",
        IconMode::Nerd => "\u{eabd}   \u{ea6c}",
    }
}

pub(crate) fn pr_state_legend_symbols() -> &'static str {
    pr_state_legend_symbols_for_mode(mode())
}

pub(crate) fn pr_state_legend_symbols_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "● / ◉ / ◌",
        IconMode::Nerd => "\u{ea64} / \u{eafe} / \u{ebdb}",
    }
}

pub(crate) fn check_marker() -> &'static str {
    check_marker_for_mode(mode())
}

pub(crate) fn check_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "✓ ",
        IconMode::Nerd => "\u{eab2} ", // nf-cod-check
    }
}

pub(crate) fn filter_check_slot(active: bool) -> &'static str {
    filter_check_slot_for_mode(mode(), active)
}

pub(crate) fn filter_check_slot_for_mode(mode: IconMode, active: bool) -> &'static str {
    match (mode, active) {
        (IconMode::Unicode, true) => "✓ ",
        (IconMode::Unicode, false) => "  ",
        // 2-cell Codicon plus a 1-cell gap before label text.
        (IconMode::Nerd, true) => "\u{eab2}  ",
        (IconMode::Nerd, false) => "   ",
    }
}

pub(crate) fn inline_ci_prefix(kind: CiIconKind) -> &'static str {
    inline_ci_prefix_for_mode(mode(), kind)
}

pub(crate) fn inline_ci_prefix_for_mode(mode: IconMode, kind: CiIconKind) -> &'static str {
    match (mode, kind) {
        (IconMode::Unicode, CiIconKind::Success) => "✓ ",
        (IconMode::Unicode, CiIconKind::Failure) => "✗ ",
        (IconMode::Unicode, CiIconKind::Running) => "○ ",
        (IconMode::Unicode, CiIconKind::Pending) => "‖ ",
        (IconMode::Unicode, CiIconKind::Unknown) => "· ",
        (IconMode::Nerd, CiIconKind::Success) => "\u{eab2}  ",
        (IconMode::Nerd, CiIconKind::Failure) => "\u{ea76}  ",
        (IconMode::Nerd, CiIconKind::Running) => "\u{eabc}  ",
        (IconMode::Nerd, CiIconKind::Pending) => "\u{ead1}  ",
        (IconMode::Nerd, CiIconKind::Unknown) => "\u{eb8a}  ",
    }
}

pub(crate) fn header_agent_prefix(blocked: bool) -> &'static str {
    header_agent_prefix_for_mode(mode(), blocked)
}

pub(crate) fn header_agent_prefix_for_mode(mode: IconMode, blocked: bool) -> &'static str {
    match (mode, blocked) {
        (IconMode::Unicode, true) => " ?",
        (IconMode::Unicode, false) => " ⚙",
        (IconMode::Nerd, true) => " \u{eb32} ",
        (IconMode::Nerd, false) => " \u{ec10} ",
    }
}

pub(crate) fn ci_filter_chip_icon(state: crate::types::CiState) -> &'static str {
    ci_filter_chip_icon_for_mode(mode(), state)
}

pub(crate) fn ci_filter_chip_icon_for_mode(
    mode: IconMode,
    state: crate::types::CiState,
) -> &'static str {
    use crate::types::CiState;
    match (mode, state) {
        (IconMode::Unicode, CiState::Passed) => "✓",
        (IconMode::Unicode, CiState::Failed) => "✗",
        (IconMode::Unicode, CiState::Pending) => "○",
        (IconMode::Nerd, CiState::Passed) => "\u{eab2}",
        (IconMode::Nerd, CiState::Failed) => "\u{ea76}",
        (IconMode::Nerd, CiState::Pending) => "\u{eabc}",
    }
}

pub(crate) fn back_chevron() -> &'static str {
    back_chevron_for_mode(mode())
}

pub(crate) fn back_chevron_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "‹",
        IconMode::Nerd => "\u{eab5}", // nf-cod-chevron_left
    }
}

pub(crate) fn unresolved_comment_symbol() -> &'static str {
    unresolved_comment_symbol_for_mode(mode())
}

pub(crate) fn unresolved_comment_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "●",
        IconMode::Nerd => "\u{ec0a}", // nf-cod-comment_unresolved
    }
}

pub(crate) fn conversation_marker() -> &'static str {
    conversation_marker_for_mode(mode())
}

pub(crate) fn conversation_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "◉ ",
        IconMode::Nerd => "\u{eac7} ", // nf-cod-comment_discussion
    }
}

pub(crate) fn inline_unresolved_comment_prefix() -> &'static str {
    inline_unresolved_comment_prefix_for_mode(mode())
}

pub(crate) fn inline_unresolved_comment_prefix_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "● ",
        IconMode::Nerd => "\u{ec0a}  ", // nf-cod-comment_unresolved
    }
}

pub(crate) fn merged_symbol() -> &'static str {
    merged_symbol_for_mode(mode())
}

pub(crate) fn merged_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "●",
        IconMode::Nerd => "\u{eafe}", // nf-cod-git_merge
    }
}

pub(crate) fn warning_symbol() -> &'static str {
    warning_symbol_for_mode(mode())
}

pub(crate) fn warning_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "⚠",
        IconMode::Nerd => "\u{ea6c}", // nf-cod-warning
    }
}

pub(crate) fn info_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "ℹ",
        IconMode::Nerd => "\u{ea74}", // nf-cod-info
    }
}

pub(crate) fn question_symbol() -> &'static str {
    question_symbol_for_mode(mode())
}

pub(crate) fn question_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "?",
        IconMode::Nerd => "\u{eb32}", // nf-cod-question
    }
}

pub(crate) fn alert_symbol() -> &'static str {
    alert_symbol_for_mode(mode())
}

pub(crate) fn alert_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "!",
        IconMode::Nerd => "\u{ea6c}", // nf-cod-warning
    }
}

pub(crate) fn behind_symbol() -> &'static str {
    behind_symbol_for_mode(mode())
}

pub(crate) fn behind_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "↓",
        IconMode::Nerd => "\u{ea9a}", // nf-cod-arrow_down
    }
}

pub(crate) fn reviewer_state_symbol(state: crate::types::ReviewerState) -> &'static str {
    reviewer_state_symbol_for_mode(mode(), state)
}

pub(crate) fn reviewer_state_symbol_for_mode(
    mode: IconMode,
    state: crate::types::ReviewerState,
) -> &'static str {
    use crate::types::ReviewerState;
    match state {
        ReviewerState::Approved => ci_symbol_for_mode(mode, CiIconKind::Success),
        ReviewerState::ChangesRequested => match mode {
            IconMode::Unicode => "✗",
            IconMode::Nerd => "\u{eb43}", // nf-cod-request_changes
        },
        ReviewerState::Dismissed => match mode {
            IconMode::Unicode => "−",
            IconMode::Nerd => "\u{eacc}", // nf-cod-dash
        },
        ReviewerState::Commented => match mode {
            IconMode::Unicode => "○",
            IconMode::Nerd => "\u{ea6b}", // nf-cod-comment
        },
        ReviewerState::Pending => match mode {
            IconMode::Unicode => "○",
            IconMode::Nerd => "\u{eb7c}", // nf-cod-watch
        },
    }
}

pub(crate) fn review_needed_symbol() -> &'static str {
    review_needed_symbol_for_mode(mode())
}

pub(crate) fn review_needed_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "○",
        IconMode::Nerd => "\u{ea70}", // nf-cod-eye
    }
}

pub(crate) fn owner_state_symbol(approved: bool) -> &'static str {
    owner_state_symbol_for_mode(mode(), approved)
}

pub(crate) fn owner_state_symbol_for_mode(mode: IconMode, approved: bool) -> &'static str {
    match (mode, approved) {
        (IconMode::Unicode, true) => "✓",
        (IconMode::Unicode, false) => "○",
        (IconMode::Nerd, true) => "\u{eb77}", // nf-cod-verified
        (IconMode::Nerd, false) => "\u{eb53}", // nf-cod-shield
    }
}

pub(crate) fn waiting_symbol() -> &'static str {
    waiting_symbol_for_mode(mode())
}

pub(crate) fn waiting_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "○",
        IconMode::Nerd => "\u{eb7c}", // nf-cod-watch
    }
}

pub(crate) fn review_summary_symbol() -> &'static str {
    review_summary_symbol_for_mode(mode())
}

pub(crate) fn review_summary_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "○",
        IconMode::Nerd => "\u{ec37}", // nf-cod-code_review
    }
}

pub(crate) fn arrow_right_symbol() -> &'static str {
    arrow_right_symbol_for_mode(mode())
}

pub(crate) fn arrow_right_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "→",
        IconMode::Nerd => "\u{ea9c}", // nf-cod-arrow_right
    }
}

pub(crate) fn arrow_left_symbol() -> &'static str {
    arrow_left_symbol_for_mode(mode())
}

pub(crate) fn arrow_left_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "←",
        IconMode::Nerd => "\u{ea9b}", // nf-cod-arrow_left
    }
}

pub(crate) fn ci_annotation_symbol(level: &crate::pipeline::ci::AnnotationLevel) -> &'static str {
    ci_annotation_symbol_for_mode(mode(), level)
}

pub(crate) fn ci_annotation_symbol_for_mode(
    mode: IconMode,
    level: &crate::pipeline::ci::AnnotationLevel,
) -> &'static str {
    use crate::pipeline::ci::AnnotationLevel;
    match level {
        AnnotationLevel::Failure => ci_symbol_for_mode(mode, CiIconKind::Failure),
        AnnotationLevel::Warning => warning_symbol_for_mode(mode),
        AnnotationLevel::Notice => info_symbol_for_mode(mode),
    }
}

pub(crate) fn commit_symbol() -> &'static str {
    commit_symbol_for_mode(mode())
}

pub(crate) fn commit_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "●",
        IconMode::Nerd => "\u{eafc}", // nf-cod-git_commit
    }
}

pub(crate) fn comment_symbol() -> &'static str {
    comment_symbol_for_mode(mode())
}

pub(crate) fn comment_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "✎",
        IconMode::Nerd => "\u{ea6b}", // nf-cod-comment
    }
}

pub(crate) fn pending_comment_symbol() -> &'static str {
    pending_comment_symbol_for_mode(mode())
}

pub(crate) fn pending_comment_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "✏",
        IconMode::Nerd => "\u{ea73}", // nf-cod-edit
    }
}

pub(crate) fn pending_review_symbol() -> &'static str {
    pending_review_symbol_for_mode(mode())
}

pub(crate) fn pending_review_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "●",
        IconMode::Nerd => "\u{ec0e}", // nf-cod-comment_draft
    }
}

pub(crate) fn folder_group_marker() -> &'static str {
    folder_group_marker_for_mode(mode())
}

pub(crate) fn folder_group_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "◦ ",
        IconMode::Nerd => "\u{ea83} ", // nf-cod-folder
    }
}

pub(crate) fn outdated_symbol() -> &'static str {
    outdated_symbol_for_mode(mode())
}

pub(crate) fn outdated_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "◌",
        IconMode::Nerd => "\u{ea82}", // nf-cod-history
    }
}

pub(crate) fn reply_symbol() -> &'static str {
    reply_symbol_for_mode(mode())
}

pub(crate) fn reply_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "↩",
        IconMode::Nerd => "\u{ea7d}", // nf-cod-reply
    }
}

pub(crate) fn rename_symbol() -> &'static str {
    rename_symbol_for_mode(mode())
}

pub(crate) fn rename_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "↻",
        IconMode::Nerd => "\u{eae0}", // nf-cod-diff_renamed
    }
}

pub(crate) fn substitution_symbol() -> &'static str {
    substitution_symbol_for_mode(mode())
}

pub(crate) fn substitution_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "↻",
        IconMode::Nerd => "\u{eb3c}", // nf-cod-replace_all
    }
}

pub(crate) fn moved_symbol() -> &'static str {
    moved_symbol_for_mode(mode())
}

pub(crate) fn moved_symbol_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "↕",
        IconMode::Nerd => "\u{ebcb}", // nf-cod-arrow_swap
    }
}

pub(crate) fn image_marker() -> &'static str {
    image_marker_for_mode(mode())
}

pub(crate) fn image_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "🖼  ",
        IconMode::Nerd => "\u{eaea}  ", // nf-cod-file_media
    }
}

pub(crate) fn video_marker() -> &'static str {
    video_marker_for_mode(mode())
}

pub(crate) fn video_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "▶  ",
        IconMode::Nerd => "\u{eb2c}  ", // nf-cod-play
    }
}

pub(crate) fn suggestion_marker() -> &'static str {
    suggestion_marker_for_mode(mode())
}

pub(crate) fn suggestion_marker_for_mode(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Unicode => "💡 ",
        IconMode::Nerd => "\u{ea61}  ", // nf-cod-lightbulb
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_override_parses_auto_nerd_and_unicode() {
        assert_eq!(
            resolve_env_override(Some("auto")),
            Some(IconPreference::Auto)
        );
        assert_eq!(
            resolve_env_override(Some("NERD")),
            Some(IconPreference::Nerd)
        );
        assert_eq!(
            resolve_env_override(Some(" unicode ")),
            Some(IconPreference::Unicode)
        );
        assert_eq!(resolve_env_override(Some("invalid")), None);
        assert_eq!(resolve_env_override(None), None);
    }

    #[test]
    fn detects_terminals_with_builtin_nerd_font_symbols() {
        assert!(detect_terminal_builtin_nerd_font(
            Some("ghostty"),
            None,
            None,
            None
        ));
        assert!(detect_terminal_builtin_nerd_font(
            None,
            Some("xterm-ghostty"),
            None,
            None
        ));
        assert!(detect_terminal_builtin_nerd_font(
            None,
            Some("tmux-256color"),
            Some("/Applications/Ghostty.app/Contents/Resources/ghostty"),
            None
        ));
        assert!(detect_terminal_builtin_nerd_font(
            Some("WezTerm"),
            None,
            None,
            None
        ));
        assert!(detect_terminal_builtin_nerd_font(
            None,
            Some("wezterm"),
            None,
            None
        ));
        assert!(!detect_terminal_builtin_nerd_font(
            Some("Apple_Terminal"),
            Some("xterm-256color"),
            None,
            None
        ));
    }

    #[test]
    fn ssh_session_detection_checks_standard_env_vars() {
        assert!(is_ssh_session(Some("1.2.3.4 1234 5.6.7.8 22"), None, None));
        assert!(is_ssh_session(None, Some("1.2.3.4 1234 22"), None));
        assert!(is_ssh_session(None, None, Some("/dev/pts/1")));
        assert!(!is_ssh_session(None, Some(""), Some("   ")));
    }

    #[test]
    fn filename_detector_matches_nerd_fonts_and_avoids_false_positives() {
        for name in [
            "JetBrainsMonoNerdFont-Regular.ttf",
            "SymbolsNerdFontMono-Regular.ttf",
            "MesloLGS NF Regular.ttf",
            "UDEVGothicNF-Regular.ttf",
            "HackGenConsoleNF-Regular.ttf",
            "MoralerspaceNeonHWNF-Regular.otf",
            "FiraCode-Nerd-Font.ttf",
        ] {
            assert!(filename_looks_like_nerd_font(name), "should match {name}");
        }
        for name in [
            "JetBrainsMono-Regular.ttf",
            "NotoSansCJK-Regular.ttc",
            "Info-Regular.ttf",
            "Conf-Bold.otf",
            "README.md",
            "NerdFont.txt",
        ] {
            assert!(
                !filename_looks_like_nerd_font(name),
                "should not match {name}"
            );
        }
    }

    #[test]
    fn has_nerd_font_in_dirs_walks_nested_font_folders() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("TTF");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("NotoSans-Regular.ttf"), b"").unwrap();
        assert!(!has_nerd_font_in_dirs(&[dir.path().to_path_buf()]));

        std::fs::write(nested.join("UDEVGothicNF-Regular.ttf"), b"").unwrap();
        assert!(has_nerd_font_in_dirs(&[dir.path().to_path_buf()]));
    }

    #[test]
    fn ci_legend_symbols_reflect_icon_mode() {
        assert_eq!(
            ci_legend_symbols_for_mode(IconMode::Unicode),
            "✓ / ✗ / ○ / ‖ / ·"
        );
        assert_eq!(
            ci_legend_symbols_for_mode(IconMode::Nerd),
            "\u{eab2} / \u{ea76} / \u{eabc} / \u{ead1} / \u{eb8a}"
        );
    }

    #[test]
    fn gutter_and_navigation_symbols_align_in_nerd_mode_and_keep_unicode_fallback() {
        use unicode_width::UnicodeWidthStr;

        assert_eq!(selection_marker_for_mode(IconMode::Unicode), "▶ ");
        assert_eq!(selection_marker_for_mode(IconMode::Nerd), "\u{eab6} ");
        assert_eq!(
            UnicodeWidthStr::width(selection_marker_for_mode(IconMode::Nerd)),
            2
        );

        assert_eq!(group_chevron_for_mode(IconMode::Unicode, true), "▸");
        assert_eq!(group_chevron_for_mode(IconMode::Unicode, false), "▾");
        assert_eq!(group_chevron_for_mode(IconMode::Nerd, true), "\u{eab6}");
        assert_eq!(group_chevron_for_mode(IconMode::Nerd, false), "\u{eab4}");

        assert_eq!(agent_marker_for_mode(IconMode::Unicode, None), "⚙ ");
        assert_eq!(
            agent_marker_for_mode(IconMode::Unicode, Some("blocked")),
            "? "
        );
        assert_eq!(
            agent_marker_for_mode(IconMode::Unicode, Some("error")),
            "! "
        );
        for (state, expected) in [
            (None, "\u{ec10} "),
            (Some("working"), "\u{ec10} "),
            (Some("blocked"), "\u{eb32} "),
            (Some("error"), "\u{ea87} "),
        ] {
            let marker = agent_marker_for_mode(IconMode::Nerd, state);
            assert_eq!(marker, expected);
            assert_eq!(UnicodeWidthStr::width(marker), 2);
        }

        assert_eq!(conflict_marker_for_mode(IconMode::Unicode), "⚠ ");
        assert_eq!(conflict_marker_for_mode(IconMode::Nerd), "\u{ea6c} ");
        assert_eq!(
            UnicodeWidthStr::width(conflict_marker_for_mode(IconMode::Nerd)),
            2
        );

        assert_eq!(muted_marker_for_mode(IconMode::Unicode), "⊘ ");
        assert_eq!(muted_marker_for_mode(IconMode::Nerd), "\u{eabd} ");
        assert_eq!(
            UnicodeWidthStr::width(muted_marker_for_mode(IconMode::Nerd)),
            2
        );

        assert_eq!(
            pr_state_marker_for_mode(IconMode::Unicode, false, false),
            "● "
        );
        assert_eq!(
            pr_state_marker_for_mode(IconMode::Unicode, false, true),
            "◉ "
        );
        assert_eq!(
            pr_state_marker_for_mode(IconMode::Unicode, true, false),
            "◌ "
        );
        assert_eq!(
            pr_state_marker_for_mode(IconMode::Unicode, true, true),
            "◉ "
        );
        assert_eq!(
            pr_state_marker_for_mode(IconMode::Nerd, false, false),
            "\u{ea64} "
        );
        assert_eq!(
            pr_state_marker_for_mode(IconMode::Nerd, false, true),
            "\u{eafe} "
        );
        assert_eq!(
            pr_state_marker_for_mode(IconMode::Nerd, true, false),
            "\u{ebdb} "
        );
        assert_eq!(
            pr_state_marker_for_mode(IconMode::Nerd, true, true),
            "\u{eafe} "
        );
        for (draft, auto_merge) in [(false, false), (false, true), (true, false), (true, true)] {
            assert_eq!(
                UnicodeWidthStr::width(pr_state_marker_for_mode(IconMode::Nerd, draft, auto_merge)),
                2
            );
            assert_eq!(
                UnicodeWidthStr::width(pr_state_marker_for_mode(
                    IconMode::Unicode,
                    draft,
                    auto_merge
                )),
                2
            );
        }

        for mode in [IconMode::Unicode, IconMode::Nerd] {
            assert_eq!(UnicodeWidthStr::width(pr_merged_marker_for_mode(mode)), 2);
            assert_eq!(UnicodeWidthStr::width(pr_closed_marker_for_mode(mode)), 2);
        }

        assert_eq!(agent_legend_symbols_for_mode(IconMode::Unicode), "⚙ / ?");
        assert_eq!(
            agent_legend_symbols_for_mode(IconMode::Nerd),
            "\u{ec10} / \u{eb32}"
        );
        assert_eq!(
            pr_state_legend_symbols_for_mode(IconMode::Unicode),
            "● / ◉ / ◌"
        );
        assert_eq!(
            pr_state_legend_symbols_for_mode(IconMode::Nerd),
            "\u{ea64} / \u{eafe} / \u{ebdb}"
        );
        assert_eq!(
            muted_conflict_legend_symbols_for_mode(IconMode::Unicode),
            "⊘   ⚠"
        );
        assert_eq!(
            muted_conflict_legend_symbols_for_mode(IconMode::Nerd),
            "\u{eabd}   \u{ea6c}"
        );
    }

    #[test]
    fn inline_and_header_icon_prefixes_reserve_breathing_room_in_nerd_mode() {
        use crate::types::CiState;

        assert_eq!(check_marker_for_mode(IconMode::Unicode), "✓ ");
        assert_eq!(check_marker_for_mode(IconMode::Nerd), "\u{eab2} ");

        assert_eq!(filter_check_slot_for_mode(IconMode::Unicode, true), "✓ ");
        assert_eq!(filter_check_slot_for_mode(IconMode::Unicode, false), "  ");
        assert_eq!(
            filter_check_slot_for_mode(IconMode::Nerd, true),
            "\u{eab2}  "
        );
        assert_eq!(filter_check_slot_for_mode(IconMode::Nerd, false), "   ");

        assert_eq!(
            inline_ci_prefix_for_mode(IconMode::Unicode, CiIconKind::Success),
            "✓ "
        );
        assert_eq!(
            inline_ci_prefix_for_mode(IconMode::Nerd, CiIconKind::Success),
            "\u{eab2}  "
        );
        assert_eq!(
            inline_ci_prefix_for_mode(IconMode::Nerd, CiIconKind::Failure),
            "\u{ea76}  "
        );
        assert_eq!(
            inline_ci_prefix_for_mode(IconMode::Nerd, CiIconKind::Running),
            "\u{eabc}  "
        );
        assert_eq!(
            inline_ci_prefix_for_mode(IconMode::Unicode, CiIconKind::Pending),
            "‖ "
        );
        assert_eq!(
            inline_ci_prefix_for_mode(IconMode::Nerd, CiIconKind::Pending),
            "\u{ead1}  "
        );

        assert_eq!(header_agent_prefix_for_mode(IconMode::Unicode, true), " ?");
        assert_eq!(header_agent_prefix_for_mode(IconMode::Unicode, false), " ⚙");
        assert_eq!(
            header_agent_prefix_for_mode(IconMode::Nerd, true),
            " \u{eb32} "
        );
        assert_eq!(
            header_agent_prefix_for_mode(IconMode::Nerd, false),
            " \u{ec10} "
        );

        assert_eq!(
            ci_filter_chip_icon_for_mode(IconMode::Unicode, CiState::Pending),
            "○"
        );
        assert_eq!(
            ci_filter_chip_icon_for_mode(IconMode::Nerd, CiState::Passed),
            "\u{eab2}"
        );
        assert_eq!(
            ci_filter_chip_icon_for_mode(IconMode::Nerd, CiState::Failed),
            "\u{ea76}"
        );
        assert_eq!(
            ci_filter_chip_icon_for_mode(IconMode::Nerd, CiState::Pending),
            "\u{eabc}"
        );

        assert_eq!(back_chevron_for_mode(IconMode::Unicode), "‹");
        assert_eq!(back_chevron_for_mode(IconMode::Nerd), "\u{eab5}");
        assert_eq!(unresolved_comment_symbol_for_mode(IconMode::Unicode), "●");
        assert_eq!(
            unresolved_comment_symbol_for_mode(IconMode::Nerd),
            "\u{ec0a}"
        );
        assert_eq!(conversation_marker_for_mode(IconMode::Unicode), "◉ ");
        assert_eq!(conversation_marker_for_mode(IconMode::Nerd), "\u{eac7} ");
        assert_eq!(
            inline_unresolved_comment_prefix_for_mode(IconMode::Unicode),
            "● "
        );
        assert_eq!(
            inline_unresolved_comment_prefix_for_mode(IconMode::Nerd),
            "\u{ec0a}  "
        );
        assert_eq!(merged_symbol_for_mode(IconMode::Unicode), "●");
        assert_eq!(merged_symbol_for_mode(IconMode::Nerd), "\u{eafe}");
    }

    #[test]
    fn review_screen_symbols_map_to_codicons_in_nerd_mode_and_keep_unicode_fallback() {
        use crate::pipeline::ci::AnnotationLevel;
        use crate::types::ReviewerState;
        use unicode_width::UnicodeWidthStr;

        assert_eq!(warning_symbol_for_mode(IconMode::Unicode), "⚠");
        assert_eq!(warning_symbol_for_mode(IconMode::Nerd), "\u{ea6c}");
        assert_eq!(info_symbol_for_mode(IconMode::Unicode), "ℹ");
        assert_eq!(info_symbol_for_mode(IconMode::Nerd), "\u{ea74}");
        assert_eq!(question_symbol_for_mode(IconMode::Unicode), "?");
        assert_eq!(question_symbol_for_mode(IconMode::Nerd), "\u{eb32}");
        assert_eq!(alert_symbol_for_mode(IconMode::Unicode), "!");
        assert_eq!(alert_symbol_for_mode(IconMode::Nerd), "\u{ea6c}");
        assert_eq!(behind_symbol_for_mode(IconMode::Unicode), "↓");
        assert_eq!(behind_symbol_for_mode(IconMode::Nerd), "\u{ea9a}");

        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Unicode, ReviewerState::Approved),
            "✓"
        );
        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Nerd, ReviewerState::Approved),
            "\u{eab2}"
        );
        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Unicode, ReviewerState::ChangesRequested),
            "✗"
        );
        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Nerd, ReviewerState::ChangesRequested),
            "\u{eb43}"
        );
        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Unicode, ReviewerState::Dismissed),
            "−"
        );
        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Nerd, ReviewerState::Dismissed),
            "\u{eacc}"
        );
        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Unicode, ReviewerState::Commented),
            "○"
        );
        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Nerd, ReviewerState::Commented),
            "\u{ea6b}"
        );
        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Unicode, ReviewerState::Pending),
            "○"
        );
        assert_eq!(
            reviewer_state_symbol_for_mode(IconMode::Nerd, ReviewerState::Pending),
            "\u{eb7c}"
        );

        assert_eq!(review_needed_symbol_for_mode(IconMode::Unicode), "○");
        assert_eq!(review_needed_symbol_for_mode(IconMode::Nerd), "\u{ea70}");
        assert_eq!(owner_state_symbol_for_mode(IconMode::Unicode, true), "✓");
        assert_eq!(owner_state_symbol_for_mode(IconMode::Unicode, false), "○");
        assert_eq!(
            owner_state_symbol_for_mode(IconMode::Nerd, true),
            "\u{eb77}"
        );
        assert_eq!(
            owner_state_symbol_for_mode(IconMode::Nerd, false),
            "\u{eb53}"
        );
        assert_eq!(waiting_symbol_for_mode(IconMode::Unicode), "○");
        assert_eq!(waiting_symbol_for_mode(IconMode::Nerd), "\u{eb7c}");
        assert_eq!(review_summary_symbol_for_mode(IconMode::Unicode), "○");
        assert_eq!(review_summary_symbol_for_mode(IconMode::Nerd), "\u{ec37}");
        assert_eq!(arrow_right_symbol_for_mode(IconMode::Unicode), "→");
        assert_eq!(arrow_right_symbol_for_mode(IconMode::Nerd), "\u{ea9c}");
        assert_eq!(arrow_left_symbol_for_mode(IconMode::Unicode), "←");
        assert_eq!(arrow_left_symbol_for_mode(IconMode::Nerd), "\u{ea9b}");

        assert_eq!(
            ci_annotation_symbol_for_mode(IconMode::Unicode, &AnnotationLevel::Failure),
            "✗"
        );
        assert_eq!(
            ci_annotation_symbol_for_mode(IconMode::Nerd, &AnnotationLevel::Failure),
            "\u{ea76}"
        );
        assert_eq!(
            ci_annotation_symbol_for_mode(IconMode::Unicode, &AnnotationLevel::Warning),
            "⚠"
        );
        assert_eq!(
            ci_annotation_symbol_for_mode(IconMode::Nerd, &AnnotationLevel::Warning),
            "\u{ea6c}"
        );
        assert_eq!(
            ci_annotation_symbol_for_mode(IconMode::Unicode, &AnnotationLevel::Notice),
            "ℹ"
        );
        assert_eq!(
            ci_annotation_symbol_for_mode(IconMode::Nerd, &AnnotationLevel::Notice),
            "\u{ea74}"
        );

        assert_eq!(commit_symbol_for_mode(IconMode::Unicode), "●");
        assert_eq!(commit_symbol_for_mode(IconMode::Nerd), "\u{eafc}");
        assert_eq!(comment_symbol_for_mode(IconMode::Unicode), "✎");
        assert_eq!(comment_symbol_for_mode(IconMode::Nerd), "\u{ea6b}");
        assert_eq!(pending_comment_symbol_for_mode(IconMode::Unicode), "✏");
        assert_eq!(pending_comment_symbol_for_mode(IconMode::Nerd), "\u{ea73}");
        assert_eq!(pending_review_symbol_for_mode(IconMode::Unicode), "●");
        assert_eq!(pending_review_symbol_for_mode(IconMode::Nerd), "\u{ec0e}");

        assert_eq!(folder_group_marker_for_mode(IconMode::Unicode), "◦ ");
        assert_eq!(folder_group_marker_for_mode(IconMode::Nerd), "\u{ea83} ");
        assert_eq!(
            UnicodeWidthStr::width(folder_group_marker_for_mode(IconMode::Nerd)),
            2
        );

        assert_eq!(outdated_symbol_for_mode(IconMode::Unicode), "◌");
        assert_eq!(outdated_symbol_for_mode(IconMode::Nerd), "\u{ea82}");
        assert_eq!(reply_symbol_for_mode(IconMode::Unicode), "↩");
        assert_eq!(reply_symbol_for_mode(IconMode::Nerd), "\u{ea7d}");
        assert_eq!(rename_symbol_for_mode(IconMode::Unicode), "↻");
        assert_eq!(rename_symbol_for_mode(IconMode::Nerd), "\u{eae0}");
        assert_eq!(substitution_symbol_for_mode(IconMode::Unicode), "↻");
        assert_eq!(substitution_symbol_for_mode(IconMode::Nerd), "\u{eb3c}");
        assert_eq!(moved_symbol_for_mode(IconMode::Unicode), "↕");
        assert_eq!(moved_symbol_for_mode(IconMode::Nerd), "\u{ebcb}");

        assert_eq!(image_marker_for_mode(IconMode::Unicode), "🖼  ");
        assert_eq!(image_marker_for_mode(IconMode::Nerd), "\u{eaea}  ");
        assert_eq!(video_marker_for_mode(IconMode::Unicode), "▶  ");
        assert_eq!(video_marker_for_mode(IconMode::Nerd), "\u{eb2c}  ");
        assert_eq!(suggestion_marker_for_mode(IconMode::Unicode), "💡 ");
        assert_eq!(suggestion_marker_for_mode(IconMode::Nerd), "\u{ea61}  ");
    }
}
