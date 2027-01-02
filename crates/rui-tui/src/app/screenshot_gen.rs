use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use super::*;
use crate::types::{
    CheckRun, ChecksState, CommentThread, DiffFile, DiffFocus, DiffViewMode, PendingReviewComment,
    PrGroups, PrLabel, PrPanelView, PullRequest, ReviewComment, ReviewState, ReviewerInfo,
    ReviewerState, Screen,
};
use crate::ui::icons::IconMode;
use crate::ui::theme::ThemeMode;

const BG_HEX: &str = "#1f1f28";
const FG_HEX: &str = "#dcd7ba";

fn ansi_color_hex(color: Color) -> Option<String> {
    match color {
        Color::Reset => None,
        Color::Rgb(r, g, b) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
        Color::Black => Some("#16161d".to_string()),
        Color::Red => Some("#c34043".to_string()),
        Color::Green => Some("#76946a".to_string()),
        Color::Yellow => Some("#c0a36e".to_string()),
        Color::Blue => Some("#7e9cd8".to_string()),
        Color::Magenta => Some("#957fb8".to_string()),
        Color::Cyan => Some("#6a9589".to_string()),
        Color::Gray => Some("#c8c093".to_string()),
        Color::DarkGray => Some("#727169".to_string()),
        Color::LightRed => Some("#e82424".to_string()),
        Color::LightGreen => Some("#98bb6c".to_string()),
        Color::LightYellow => Some("#e6c384".to_string()),
        Color::LightBlue => Some("#7fb4ca".to_string()),
        Color::LightMagenta => Some("#938aa9".to_string()),
        Color::LightCyan => Some("#7aa89f".to_string()),
        Color::White => Some("#dcd7ba".to_string()),
        Color::Indexed(idx) => Some(indexed_color_hex(idx)),
    }
}

fn indexed_color_hex(idx: u8) -> String {
    match idx {
        0 => "#16161d".to_string(),
        1 => "#c34043".to_string(),
        2 => "#76946a".to_string(),
        3 => "#c0a36e".to_string(),
        4 => "#7e9cd8".to_string(),
        5 => "#957fb8".to_string(),
        6 => "#6a9589".to_string(),
        7 => "#c8c093".to_string(),
        8 => "#727169".to_string(),
        9 => "#e82424".to_string(),
        10 => "#98bb6c".to_string(),
        11 => "#e6c384".to_string(),
        12 => "#7fb4ca".to_string(),
        13 => "#938aa9".to_string(),
        14 => "#7aa89f".to_string(),
        15 => "#dcd7ba".to_string(),
        16..=231 => {
            let n = idx - 16;
            let r = n / 36;
            let g = (n % 36) / 6;
            let b = n % 6;
            let comp = |c: u8| if c == 0 { 0 } else { 55 + c * 40 };
            format!("#{:02x}{:02x}{:02x}", comp(r), comp(g), comp(b))
        }
        232..=255 => {
            let v = 8 + (idx - 232) * 10;
            format!("#{v:02x}{v:02x}{v:02x}")
        }
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn box_drawing_svg(sym: &str) -> Option<&'static str> {
    let inner = match sym {
        "─" => {
            r#"<line x1="0" y1="100" x2="100" y2="100" stroke="currentColor" stroke-width="11"/>"#
        }
        "━" => {
            r#"<line x1="0" y1="100" x2="100" y2="100" stroke="currentColor" stroke-width="22"/>"#
        }
        "│" => {
            r#"<line x1="50" y1="0" x2="50" y2="200" stroke="currentColor" stroke-width="11"/>"#
        }
        "┃" => {
            r#"<line x1="50" y1="0" x2="50" y2="200" stroke="currentColor" stroke-width="22"/>"#
        }
        "┌" => {
            r#"<path d="M 50 200 L 50 100 L 100 100" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "┐" => {
            r#"<path d="M 0 100 L 50 100 L 50 200" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "└" => {
            r#"<path d="M 50 0 L 50 100 L 100 100" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "┘" => {
            r#"<path d="M 50 0 L 50 100 L 0 100" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "╭" => {
            r#"<path d="M 100 100 L 82 100 Q 50 100 50 136 L 50 200" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "╮" => {
            r#"<path d="M 0 100 L 18 100 Q 50 100 50 136 L 50 200" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "╰" => {
            r#"<path d="M 50 0 L 50 64 Q 50 100 82 100 L 100 100" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "╯" => {
            r#"<path d="M 50 0 L 50 64 Q 50 100 18 100 L 0 100" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "├" => {
            r#"<path d="M 50 0 L 50 200 M 50 100 L 100 100" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "┤" => {
            r#"<path d="M 50 0 L 50 200 M 0 100 L 50 100" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "┬" => {
            r#"<path d="M 0 100 L 100 100 M 50 100 L 50 200" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "┴" => {
            r#"<path d="M 0 100 L 100 100 M 50 0 L 50 100" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "┼" => {
            r#"<path d="M 0 100 L 100 100 M 50 0 L 50 200" fill="none" stroke="currentColor" stroke-width="11"/>"#
        }
        "▏" => r#"<rect x="0" y="0" width="14" height="200" fill="currentColor"/>"#,
        "▎" => r#"<rect x="0" y="0" width="26" height="200" fill="currentColor"/>"#,
        "▍" => r#"<rect x="0" y="0" width="38" height="200" fill="currentColor"/>"#,
        "▌" => r#"<rect x="0" y="0" width="50" height="200" fill="currentColor"/>"#,
        "▋" => r#"<rect x="0" y="0" width="63" height="200" fill="currentColor"/>"#,
        "▊" => r#"<rect x="0" y="0" width="75" height="200" fill="currentColor"/>"#,
        "▉" => r#"<rect x="0" y="0" width="88" height="200" fill="currentColor"/>"#,
        "█" => r#"<rect x="0" y="0" width="100" height="200" fill="currentColor"/>"#,
        "▕" => r#"<rect x="86" y="0" width="14" height="200" fill="currentColor"/>"#,
        "▐" => r#"<rect x="50" y="0" width="50" height="200" fill="currentColor"/>"#,
        "▀" => r#"<rect x="0" y="0" width="100" height="100" fill="currentColor"/>"#,
        "▄" => r#"<rect x="0" y="100" width="100" height="100" fill="currentColor"/>"#,
        "▔" => r#"<rect x="0" y="0" width="100" height="25" fill="currentColor"/>"#,
        "▁" => r#"<rect x="0" y="175" width="100" height="25" fill="currentColor"/>"#,
        "\u{e0b8}" => r#"<polygon points="0,0 100,200 0,200" fill="currentColor"/>"#,
        "\u{e0ba}" => r#"<polygon points="100,0 100,200 0,200" fill="currentColor"/>"#,
        "\u{e0bc}" => r#"<polygon points="0,0 100,0 0,200" fill="currentColor"/>"#,
        "\u{e0be}" => r#"<polygon points="0,0 100,0 100,200" fill="currentColor"/>"#,
        _ => return None,
    };
    Some(inner)
}

fn needs_fixed_cell(sym: &str) -> bool {
    box_drawing_svg(sym).is_some()
        || sym.chars().any(|c| {
            let cp = c as u32;
            (0xE000..=0xF8FF).contains(&cp)
                || (0xF0000..=0xFFFFD).contains(&cp)
                || (0x100000..=0x10FFFD).contains(&cp)
                || (0x2500..=0x259F).contains(&cp)
                || (0x2600..=0x27BF).contains(&cp)
                || (0x1F300..=0x1FAFF).contains(&cp)
        })
}

fn buffer_to_html(buf: &Buffer, title: &str) -> String {
    let area = buf.area;
    let mut rows_html = String::new();

    for y in area.y..area.y + area.height {
        rows_html.push_str("<div class=\"row\">");
        let mut x = area.x;
        while x < area.x + area.width {
            let cell = &buf[(x, y)];
            let sym = cell.symbol();
            let display_sym = if sym.is_empty() { " " } else { sym };
            let cell_w = display_sym.width().max(1) as u16;

            let reversed = cell.modifier.contains(Modifier::REVERSED);
            let fg = if reversed {
                ansi_color_hex(cell.bg).unwrap_or_else(|| BG_HEX.to_string())
            } else {
                ansi_color_hex(cell.fg).unwrap_or_else(|| FG_HEX.to_string())
            };
            let bg = if reversed {
                Some(ansi_color_hex(cell.fg).unwrap_or_else(|| FG_HEX.to_string()))
            } else {
                ansi_color_hex(cell.bg)
            };

            let mut style = format!("color:{fg};");
            if let Some(bg_hex) = bg {
                style.push_str(&format!("background:{bg_hex};"));
            }
            if cell.modifier.contains(Modifier::BOLD) {
                style.push_str("font-weight:700;");
            }
            if cell.modifier.contains(Modifier::ITALIC) {
                style.push_str("font-style:italic;");
            }
            if cell.modifier.contains(Modifier::DIM) {
                style.push_str("opacity:0.62;");
            }
            let mut deco = Vec::new();
            if cell.modifier.contains(Modifier::UNDERLINED) {
                deco.push("underline");
            }
            if cell.modifier.contains(Modifier::CROSSED_OUT) {
                deco.push("line-through");
            }
            if !deco.is_empty() {
                style.push_str(&format!("text-decoration:{};", deco.join(" ")));
            }

            if let Some(svg_inner) = box_drawing_svg(display_sym) {
                style.push_str("width:1ch;");
                rows_html.push_str(&format!(
                    "<span class=\"c b\" style=\"{style}\"><svg viewBox=\"0 0 100 200\" preserveAspectRatio=\"none\">{svg_inner}</svg></span>"
                ));
                x += cell_w;
            } else if needs_fixed_cell(display_sym) || cell_w > 1 {
                style.push_str(&format!("width:{cell_w}ch;"));
                rows_html.push_str(&format!(
                    "<span class=\"c\" style=\"{style}\">{}</span>",
                    escape_html(display_sym)
                ));
                x += cell_w;
            } else {
                // Merge adjacent plain single-width cells with identical styling.
                let mut run = String::from(display_sym);
                let orig_fg = cell.fg;
                let orig_bg = cell.bg;
                let orig_mod = cell.modifier;
                x += 1;
                while x < area.x + area.width {
                    let next = &buf[(x, y)];
                    let next_sym = next.symbol();
                    let next_disp = if next_sym.is_empty() { " " } else { next_sym };
                    if next.fg != orig_fg
                        || next.bg != orig_bg
                        || next.modifier != orig_mod
                        || next_disp.width().max(1) != 1
                        || needs_fixed_cell(next_disp)
                    {
                        break;
                    }
                    run.push_str(next_disp);
                    x += 1;
                }
                rows_html.push_str(&format!(
                    "<span style=\"{style}\">{}</span>",
                    escape_html(&run)
                ));
            }
        }
        rows_html.push_str("</div>");
    }

    format!(
        r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<style>
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  html, body {{
    background: transparent;
    display: inline-block;
    padding: 36px;
    -webkit-font-smoothing: antialiased;
    text-rendering: geometricPrecision;
  }}
  .window {{
    background: {BG_HEX};
    border-radius: 12px;
    overflow: hidden;
    border: 1px solid rgba(220, 215, 186, 0.14);
    box-shadow:
      0 24px 60px rgba(0, 0, 0, 0.55),
      0 6px 18px rgba(0, 0, 0, 0.35);
    display: inline-block;
  }}
  .titlebar {{
    height: 34px;
    background: #181822;
    border-bottom: 1px solid rgba(220, 215, 186, 0.08);
    display: flex;
    align-items: center;
    padding: 0 14px;
    position: relative;
    font-family: "JetBrainsMono Nerd Font", "Noto Sans Mono CJK JP", monospace;
    font-size: 12px;
    color: #938aa9;
  }}
  .dots {{
    display: flex;
    gap: 8px;
  }}
  .dot {{
    width: 12px;
    height: 12px;
    border-radius: 50%;
  }}
  .dot.r {{ background: #e46876; }}
  .dot.y {{ background: #e6c384; }}
  .dot.g {{ background: #98bb6c; }}
  .title {{
    position: absolute;
    left: 50%;
    transform: translateX(-50%);
    letter-spacing: 0.02em;
  }}
  .term {{
    padding: 10px 14px 12px 14px;
    font-family: "JetBrainsMono Nerd Font", "Noto Sans Mono CJK JP", "Noto Sans Symbols 2", monospace;
    font-size: 14px;
    line-height: 19px;
    font-variant-ligatures: none;
    font-feature-settings: "liga" 0, "calt" 0;
    color: {FG_HEX};
    background: {BG_HEX};
  }}
  .row {{
    height: 19px;
    line-height: 19px;
    display: flex;
    align-items: stretch;
    white-space: pre;
  }}
  .row > span {{
    display: inline-block;
    height: 19px;
    line-height: 19px;
    white-space: pre;
  }}
  .c {{
    text-align: center;
  }}
  .b svg {{
    display: block;
    width: 100%;
    height: 100%;
    shape-rendering: geometricPrecision;
  }}
</style>
</head>
<body>
  <div class="window">
    <div class="titlebar">
      <div class="dots">
        <span class="dot r"></span>
        <span class="dot y"></span>
        <span class="dot g"></span>
      </div>
      <div class="title">{title}</div>
    </div>
    <div class="term">{rows_html}</div>
  </div>
</body>
</html>
"#,
        title = escape_html(title),
    )
}

fn render_html_to_png(html: &str, out_path: &Path) {
    let dir = tempfile::tempdir().expect("tempdir");
    let html_path = dir.path().join("shot.html");
    std::fs::write(&html_path, html).expect("write html");
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).expect("create output dir");
    }

    let status = Command::new("chromium")
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--hide-scrollbars",
            "--force-device-scale-factor=2",
            "--default-background-color=00000000",
            "--window-size=2200,1800",
        ])
        .arg(format!("--screenshot={}", out_path.display()))
        .arg(format!("file://{}", html_path.display()))
        .status()
        .expect("run chromium");
    assert!(status.success(), "chromium failed with {status}");

    let trim_status = Command::new("magick")
        .arg(out_path)
        .args([
            "-trim",
            "+repage",
            "-bordercolor",
            "none",
            "-border",
            "24x24",
        ])
        .arg(out_path)
        .status()
        .expect("run magick trim");
    assert!(
        trim_status.success(),
        "magick trim failed with {trim_status}"
    );
}

fn demo_repo() -> LocalRepo {
    LocalRepo {
        root: PathBuf::from("/workspace/flux"),
        owner: "acme".to_string(),
        repo: "flux".to_string(),
    }
}

fn label(name: &str, rgb: (u8, u8, u8)) -> PrLabel {
    PrLabel {
        name: name.to_string(),
        color: Some(rgb),
    }
}

fn reviewer(login: &str, state: ReviewerState) -> ReviewerInfo {
    ReviewerInfo {
        login: login.to_string(),
        state,
        is_bot: false,
        is_team: false,
    }
}

fn demo_prs() -> Vec<PullRequest> {
    let mut pr418 = PullRequest::for_test("acme", "flux", 418);
    pr418.title = "feat(router): add adaptive token-bucket rate limiter".to_string();
    pr418.author = "alex".to_string();
    pr418.is_author = true;
    pr418.head_ref_name = "feat/adaptive-rate-limiter".to_string();
    pr418.base_ref_name = "main".to_string();
    pr418.updated_at = "2026-12-09T14:20:00Z".to_string();
    pr418.created_at = "2026-12-09T09:00:00Z".to_string();
    pr418.checks_state = ChecksState::Success;
    pr418.status_hydrated = true;
    pr418.details_hydrated = true;
    pr418.review_state = ReviewState::Mine;
    pr418.review_decision = Some("REVIEW_REQUIRED".to_string());
    pr418.merge_state_status = Some("BLOCKED".to_string());
    pr418.reviewers = vec![
        reviewer("clara", ReviewerState::Approved),
        reviewer("maya", ReviewerState::Pending),
    ];
    pr418.labels = vec![
        label("area/router", (126, 156, 216)),
        label("perf", (152, 187, 108)),
    ];
    pr418.additions = 184;
    pr418.deletions = 32;
    pr418.changed_files = 6;
    pr418.unresolved_review_thread_count = 1;
    pr418.unresolved_threads_hydrated = true;
    pr418.stack_number = Some(1);
    pr418.stack_position = Some(1);
    pr418.stack_size = Some(2);

    let mut pr419 = PullRequest::for_test("acme", "flux", 419);
    pr419.title = "feat(router): expose per-route burst metrics to Prometheus".to_string();
    pr419.author = "alex".to_string();
    pr419.is_author = true;
    pr419.head_ref_name = "feat/rate-limit-metrics".to_string();
    pr419.base_ref_name = "feat/adaptive-rate-limiter".to_string();
    pr419.stacked_base_ref_name = "feat/adaptive-rate-limiter".to_string();
    pr419.updated_at = "2026-12-09T14:25:00Z".to_string();
    pr419.checks_state = ChecksState::Pending;
    pr419.check_runs = vec![CheckRun {
        name: "cargo test".to_string(),
        state: ChecksState::Pending,
        status: "IN_PROGRESS".to_string(),
        conclusion: String::new(),
        details_url: String::new(),
        started_at: None,
        completed_at: None,
        output_summary: String::new(),
    }];
    pr419.status_hydrated = true;
    pr419.details_hydrated = true;
    pr419.review_state = ReviewState::Mine;
    pr419.reviewers = vec![reviewer("clara", ReviewerState::Pending)];
    pr419.labels = vec![label("observability", (149, 127, 184))];
    pr419.additions = 96;
    pr419.deletions = 11;
    pr419.changed_files = 3;
    pr419.stack_number = Some(1);
    pr419.stack_position = Some(2);
    pr419.stack_size = Some(2);

    let mut pr415 = PullRequest::for_test("acme", "flux", 415);
    pr415.title = "fix(tls): reject expired intermediate certificates on reload".to_string();
    pr415.author = "clara".to_string();
    pr415.head_ref_name = "fix/tls-intermediate-reload".to_string();
    pr415.base_ref_name = "main".to_string();
    pr415.updated_at = "2026-12-09T13:50:00Z".to_string();
    pr415.checks_state = ChecksState::Success;
    pr415.status_hydrated = true;
    pr415.details_hydrated = true;
    pr415.review_state = ReviewState::Requested;
    pr415.directly_requested = true;
    pr415.review_decision = Some("REVIEW_REQUIRED".to_string());
    pr415.reviewers = vec![reviewer("alex", ReviewerState::Pending)];
    pr415.labels = vec![
        label("security", (228, 104, 118)),
        label("urgent", (255, 160, 102)),
    ];
    pr415.additions = 64;
    pr415.deletions = 19;
    pr415.changed_files = 4;
    pr415.unresolved_review_thread_count = 0;
    pr415.unresolved_threads_hydrated = true;

    let mut pr412 = PullRequest::for_test("acme", "flux", 412);
    pr412.title = "refactor(storage): switch WAL compaction to zero-copy reader".to_string();
    pr412.author = "maya".to_string();
    pr412.head_ref_name = "refactor/wal-zero-copy".to_string();
    pr412.base_ref_name = "main".to_string();
    pr412.updated_at = "2026-12-09T11:30:00Z".to_string();
    pr412.checks_state = ChecksState::Failure;
    pr412.status_hydrated = true;
    pr412.details_hydrated = true;
    pr412.review_state = ReviewState::Requested;
    pr412.directly_requested = true;
    pr412.review_decision = Some("CHANGES_REQUESTED".to_string());
    pr412.reviewers = vec![
        reviewer("alex", ReviewerState::ChangesRequested),
        reviewer("liam", ReviewerState::Commented),
    ];
    pr412.labels = vec![label("area/storage", (122, 168, 159))];
    pr412.additions = 312;
    pr412.deletions = 278;
    pr412.changed_files = 9;
    pr412.unresolved_review_thread_count = 3;
    pr412.unresolved_threads_hydrated = true;

    let mut pr410 = PullRequest::for_test("acme", "flux", 410);
    pr410.title = "feat(cli): add JSON streaming mode to flux bench".to_string();
    pr410.author = "liam".to_string();
    pr410.head_ref_name = "feat/bench-json-stream".to_string();
    pr410.base_ref_name = "main".to_string();
    pr410.updated_at = "2026-12-09T10:15:00Z".to_string();
    pr410.checks_state = ChecksState::Success;
    pr410.status_hydrated = true;
    pr410.details_hydrated = true;
    pr410.auto_merge_enabled = true;
    pr410.review_state = ReviewState::Reviewed;
    pr410.review_decision = Some("APPROVED".to_string());
    pr410.merge_state_status = Some("CLEAN".to_string());
    pr410.reviewers = vec![
        reviewer("alex", ReviewerState::Approved),
        reviewer("clara", ReviewerState::Approved),
    ];
    pr410.labels = vec![label("area/cli", (230, 195, 132))];
    pr410.additions = 128;
    pr410.deletions = 14;
    pr410.changed_files = 5;
    pr410.unresolved_threads_hydrated = true;

    let mut pr421 = PullRequest::for_test("acme", "flux", 421);
    pr421.title = "experiment(cache): evaluate adaptive segmented LRU eviction".to_string();
    pr421.author = "noah".to_string();
    pr421.head_ref_name = "exp/slru-eviction".to_string();
    pr421.base_ref_name = "main".to_string();
    pr421.updated_at = "2026-12-08T18:40:00Z".to_string();
    pr421.draft = true;
    pr421.checks_state = ChecksState::Success;
    pr421.status_hydrated = true;
    pr421.details_hydrated = true;
    pr421.review_state = ReviewState::Other;
    pr421.labels = vec![label("rfc", (192, 132, 252))];
    pr421.additions = 420;
    pr421.deletions = 88;
    pr421.changed_files = 7;
    pr421.unresolved_threads_hydrated = true;

    vec![pr415, pr418, pr419, pr412, pr410, pr421]
}

fn demo_diff_files() -> Vec<DiffFile> {
    let rate_limit_patch = "\
@@ -1,10 +1,19 @@
+use std::collections::HashMap;
+use std::sync::Mutex;
+use std::time::{Duration, Instant};
+
+use tracing::warn;
+
+use crate::config::RateLimitConfig;
+
 pub struct RateLimiter {
-    limit_per_sec: u32,
-    buckets: HashMap<String, u32>,
+    config: RateLimitConfig,
+    buckets: Mutex<HashMap<String, TokenBucket>>,
 }
 
 impl RateLimiter {
-    pub fn check(&mut self, key: &str) -> bool {
-        let count = self.buckets.entry(key.to_string()).or_insert(0);
-        if *count >= self.limit_per_sec { return false; }
-        *count += 1;
-        true
+    pub fn check(&self, route: &str, now: Instant) -> Decision {
+        let mut buckets = self.buckets.lock().expect(\"rate limiter poisoned\");
+        let bucket = buckets
+            .entry(route.to_owned())
+            .or_insert_with(|| TokenBucket::full(&self.config, now));
+        bucket.refill(now, self.config.refill_per_sec);
+        if bucket.try_consume(1.0) {
+            Decision::Allow { remaining: bucket.remaining() }
+        } else {
+            let retry_after = bucket.retry_after(self.config.refill_per_sec);
+            warn!(route, ?retry_after, \"rate limit exceeded\");
+            Decision::Throttle { retry_after }
+        }
     }
 }";

    let middleware_patch = "\
@@ -22,7 +22,12 @@ impl RouterMiddleware {
     pub async fn handle(&self, req: Request) -> Response {
-        if !self.limiter.check(req.path()) {
-            return Response::too_many_requests();
+        match self.limiter.check(req.route_pattern(), Instant::now()) {
+            Decision::Allow { remaining } => {
+                let mut res = self.next.handle(req).await;
+                res.insert_header(\"x-ratelimit-remaining\", remaining);
+                res
+            }
+            Decision::Throttle { retry_after } => Response::too_many_requests(retry_after),
         }
     }
 }";

    let config_patch = "\
@@ -40,4 +40,10 @@ pub struct RouterConfig {
     pub timeout_ms: u64,
+    pub rate_limit: RateLimitConfig,
+}
+
+pub struct RateLimitConfig {
+    pub burst_capacity: f64,
+    pub refill_per_sec: f64,
 }";

    let test_patch = "\
@@ -1,4 +1,18 @@
+#[test]
+fn refills_tokens_proportionally_after_burst() {
+    let limiter = RateLimiter::new(RateLimitConfig { burst_capacity: 2.0, refill_per_sec: 1.0 });
+    let t0 = Instant::now();
+    assert!(limiter.check(\"/v1/items\", t0).is_allowed());
+    assert!(limiter.check(\"/v1/items\", t0).is_allowed());
+    assert!(!limiter.check(\"/v1/items\", t0).is_allowed());
+    assert!(limiter.check(\"/v1/items\", t0 + Duration::from_secs(1)).is_allowed());
+}";

    let lockfile_patch = "\
@@ -120,6 +120,12 @@ name = \"flux\"
 [[package]]
+name = \"governor\"
+version = \"0.8.0\"
+source = \"registry+https://github.com/rust-lang/crates.io-index\"
+
+[[package]]
 name = \"tokio\"";

    let mut f0 = DiffFile::from_patch("src/router/rate_limit.rs", rate_limit_patch, "modified");
    f0.viewed = false;
    let mut f1 = DiffFile::from_patch("src/router/middleware.rs", middleware_patch, "modified");
    f1.viewed = true;
    let f2 = DiffFile::from_patch("src/config.rs", config_patch, "modified");
    let f3 = DiffFile::from_patch("tests/rate_limit_test.rs", test_patch, "added");
    let f4 = DiffFile::from_patch("Cargo.lock", lockfile_patch, "modified");
    vec![f0, f1, f2, f3, f4]
}

fn demo_comments() -> HashMap<String, Vec<CommentThread>> {
    HashMap::from([(
        "src/router/rate_limit.rs".to_string(),
        vec![CommentThread {
            node_id: "PRRT_1".to_string(),
            path: "src/router/rate_limit.rs".to_string(),
            line: Some(18),
            original_line: Some(18),
            side: "RIGHT".to_string(),
            is_resolved: false,
            is_outdated: false,
            comments: vec![
                ReviewComment {
                    is_minimized: false,
                    id: 101,
                    node_id: "PRRC_101".to_string(),
                    html_url: String::new(),
                    review_id: Some(1),
                    author: "clara".to_string(),
                    body: "Should we bound `buckets` cardinality or evict idle routes so dynamic paths can't grow memory unbounded?".to_string(),
                    created_at: "2026-12-09T13:42:00Z".to_string(),
                    updated_at: String::new(),
                    path: "src/router/rate_limit.rs".to_string(),
                    line: Some(18),
                    original_line: Some(18),
                    side: "RIGHT".to_string(),
                    reactions: HashMap::from([("THUMBS_UP".to_string(), 2)]),
                },
                ReviewComment {
                    is_minimized: false,
                    id: 102,
                    node_id: "PRRC_102".to_string(),
                    html_url: String::new(),
                    review_id: Some(2),
                    author: "alex".to_string(),
                    body: "Good catch — `middleware.rs` passes normalized `route_pattern()`, and I'll add a cap + LRU sweep in the next commit.".to_string(),
                    created_at: "2026-12-09T14:05:00Z".to_string(),
                    updated_at: String::new(),
                    path: "src/router/rate_limit.rs".to_string(),
                    line: Some(18),
                    original_line: Some(18),
                    side: "RIGHT".to_string(),
                    reactions: HashMap::new(),
                },
            ],
        }],
    )])
}

fn build_list_app() -> App {
    let mut app = App::new_test(demo_repo());
    app.loading = false;
    app.pull_requests = demo_prs();

    let mut groups = PrGroups::default();
    groups.create("Release v1.4").unwrap();
    groups
        .set_issue_url("Release v1.4", "https://github.com/acme/flux/milestone/14")
        .unwrap();
    groups.assign(418, Some("Release v1.4")).unwrap();
    groups.assign(419, Some("Release v1.4")).unwrap();
    groups.assign(421, Some("Later")).unwrap();
    app.pr_groups = groups;
    app.versions.bump_prs();
    app.selected_index = 0;
    app
}

fn build_review_app(diff_view_mode: DiffViewMode, show_which_key: bool) -> App {
    let mut app = App::new_test(demo_repo());
    app.loading = false;
    app.diff_loading = false;
    app.pull_requests = demo_prs();
    app.screen = Screen::Review(1); // PR #418
    app.pr_panel_view = PrPanelView::None;
    app.diff_focus = DiffFocus::DiffContent;
    app.diff_view_mode = diff_view_mode;
    app.hide_viewed = false;
    app.diff_files = demo_diff_files();
    app.diff_file_index = 0;
    app.diff_comments = Arc::new(demo_comments());
    app.review.reviewing = true;
    app.review.pending_comments = vec![PendingReviewComment {
        id: 1,
        path: "src/router/rate_limit.rs".to_string(),
        line: Some(17),
        side: "RIGHT".to_string(),
        body: "nit: avoid `.expect(...)` on lock poisoning; recover with `.unwrap_or_else(|e| e.into_inner())`.".to_string(),
        start_line: None,
        start_side: None,
        in_reply_to: None,
    }];
    app.diff_cursor = 14;
    app.versions.bump_files();
    app.versions.bump_comments();
    if show_which_key {
        app.pending_prefix = Some(PendingPrefix::Jump);
        app.reveal_pending_prefix_now();
    }
    app
}

fn capture_app(app: App, width: u16, height: u16, title: &str, out_path: &Path) {
    crate::ui::theme::with_mode(ThemeMode::Dark, || {
        crate::ui::icons::with_mode(IconMode::Nerd, || {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let html = buffer_to_html(terminal.backend().buffer(), title);
            render_html_to_png(&html, out_path);
        });
    });
}

#[test]
#[ignore = "Generates README screenshots into docs/images/ using local chromium and magick"]
fn generate_readme_screenshots() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let out_dir = workspace_root.join("docs/images");

    capture_app(
        build_review_app(DiffViewMode::Unified, false),
        148,
        42,
        "rui — acme/flux #418",
        &out_dir.join("review.png"),
    );
    capture_app(
        build_list_app(),
        148,
        22,
        "rui — acme/flux",
        &out_dir.join("pr-list.png"),
    );
    capture_app(
        build_review_app(DiffViewMode::SideBySide, true),
        156,
        40,
        "rui — acme/flux #418 (side-by-side)",
        &out_dir.join("which-key.png"),
    );
    println!("Generated screenshots in {}", out_dir.display());
}

#[test]
#[ignore = "Generates side-by-side connector and smart lockfile preview screenshots into RUI_PREVIEW_OUT_DIR"]
fn generate_connector_preview_screenshots() {
    let out_dir = PathBuf::from(
        std::env::var("RUI_PREVIEW_OUT_DIR").expect("RUI_PREVIEW_OUT_DIR must be set"),
    );

    // 1. Side-by-side diff showcasing modified wedges, pure add/remove, and same-file moved-with-edits.
    let moved_patch = "\
@@ -1,26 +1,28 @@
 pub struct Surface {
     pub cols: usize,
     pub rows: usize,
+    pub hidpi_scale: f32,
 }

-pub fn render_card(title: &str, width: usize) -> String {
-    let tag = \"card\";
-    let accent = theme_accent();
-    let padding = 16;
-    let border = 2;
-    let inner = width.saturating_sub(padding + border);
-    format!(\"[{tag}:{accent}] {title} ({inner})\")
-}
-
 pub fn compute_metrics(rows: usize, top: usize) -> usize {
     let clamped = top.clamp(1, rows.max(1));
-    clamped.saturating_sub(1)
+    let visible = clamped.min(rows);
+    let ratio = (visible * 100) / rows.max(1);
+    ratio
 }

+pub fn render_card(title: &str, width: usize) -> String {
+    let tag = \"card\";
+    let accent = theme_accent();
+    let padding = 24;
+    let border = 2;
+    let inner = width.saturating_sub(padding + border);
+    format!(\"[{tag}:{accent}] {title} ({inner})\")
+}
+
 pub fn clear_surface(surface: &mut Surface) {
     surface.cols = 0;
     surface.rows = 0;
 }";

    let lockfile_patch = "\
@@ -1,20 +1,25 @@
 [[package]]
 name = \"crossterm\"
-version = \"0.27.0\"
+version = \"0.28.1\"
 [[package]]
 name = \"ratatui\"
-version = \"0.29.0\"
+version = \"0.30.2\"
 [[package]]
 name = \"serde\"
-version = \"1.0.197\"
+version = \"1.0.217\"
+[[package]]
+name = \"zstd\"
+version = \"0.13.2\"
-[[package]]
-name = \"old-hash\"
-version = \"0.4.1\"";

    let files = vec![
        DiffFile::from_patch("src/renderer.rs", moved_patch, "modified"),
        DiffFile::from_patch("Cargo.lock", lockfile_patch, "modified"),
    ];

    let make_app = |file_index: usize, cursor: usize| {
        let mut app = App::new_test(demo_repo());
        app.loading = false;
        app.diff_loading = false;
        app.pull_requests = demo_prs();
        app.screen = Screen::Review(1);
        app.pr_panel_view = PrPanelView::None;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.hide_viewed = false;
        app.density_mode = crate::types::DensityMode::Normal;
        app.adaptive_context = false;
        app.set_diff_files_for_test(files.clone());
        app.moved_code = crate::moved::detect_moved_code(&app.diff_files, 3);
        app.diff_file_index = file_index;
        app.diff_cursor = cursor;
        app
    };

    capture_app(
        make_app(0, 17),
        152,
        36,
        "rui — Side-by-Side (Powerline wedges & moved-with-edits)",
        &out_dir.join("sbs-moved-nerd.png"),
    );
    capture_app(
        make_app(1, 3),
        140,
        24,
        "rui — Smart Lockfile Delta View (Cargo.lock · vx raw)",
        &out_dir.join("sbs-lockfile.png"),
    );
    // Also capture Unicode fallback mode (non-Nerd font).
    crate::ui::theme::with_mode(ThemeMode::Dark, || {
        crate::ui::icons::with_mode(IconMode::Unicode, || {
            let app = make_app(0, 17);
            let mut terminal = Terminal::new(TestBackend::new(152, 36)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let html = buffer_to_html(
                terminal.backend().buffer(),
                "rui — Side-by-Side (Unicode fallback)",
            );
            render_html_to_png(&html, &out_dir.join("sbs-moved-unicode.png"));
        });
    });
}
