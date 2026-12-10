use anyhow::{Context, Result, bail};
use libghostty_vt::Terminal;
use libghostty_vt::style::{PaletteIndex, RgbColor};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use crate::ui::theme::{self, ProbedTerminalColors, ThemeMode};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct GhosttyTheme {
    foreground: Option<RgbColor>,
    background: Option<RgbColor>,
    cursor_color: Option<RgbColor>,
    palette: Vec<(PaletteIndex, RgbColor)>,
}

static CACHED_GHOSTTY_THEME: OnceLock<Option<GhosttyTheme>> = OnceLock::new();

fn cached_ghostty_theme() -> Option<&'static GhosttyTheme> {
    CACHED_GHOSTTY_THEME
        .get_or_init(|| match read_config() {
            Ok(Some(config)) => Some(parse_config(&config)),
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(%error, "Could not load Ghostty terminal colors");
                None
            }
        })
        .as_ref()
}

pub(super) fn load(terminal: &mut Terminal<'_, '_>) {
    let probed = theme::probed_terminal_colors();
    let resolved = resolve_terminal_theme(theme::mode(), probed.as_ref(), cached_ghostty_theme());
    if let Err(error) = apply_theme(terminal, &resolved) {
        tracing::warn!(%error, "Could not apply embedded terminal colors");
    }
}

fn hex_color(color: RgbColor) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
}

fn rex_set_theme_args_for(
    mode: ThemeMode,
    probed: Option<&ProbedTerminalColors>,
    ghostty: Option<&GhosttyTheme>,
) -> serde_json::Value {
    let resolved = resolve_terminal_theme(mode, probed, ghostty);
    let mut args = serde_json::Map::new();
    if let Some(fg) = resolved.foreground {
        args.insert(
            "foreground".to_string(),
            serde_json::Value::String(hex_color(fg)),
        );
    }
    if let Some(bg) = resolved.background {
        args.insert(
            "background".to_string(),
            serde_json::Value::String(hex_color(bg)),
        );
    }
    if let Some(cursor) = resolved.cursor_color {
        args.insert(
            "cursor".to_string(),
            serde_json::Value::String(hex_color(cursor)),
        );
    }
    if !resolved.palette.is_empty() {
        let palette = resolved
            .palette
            .iter()
            .map(|&(index, color)| {
                serde_json::Value::String(format!("{}={}", index.0, hex_color(color)))
            })
            .collect();
        args.insert("palette".to_string(), serde_json::Value::Array(palette));
    }
    args.insert(
        "scheme".to_string(),
        serde_json::Value::String(
            match mode {
                ThemeMode::Light => "light",
                ThemeMode::Dark => "dark",
            }
            .to_string(),
        ),
    );
    serde_json::Value::Object(args)
}

/// Build arguments for Rex's `com.superlogical.terminal.set_theme` block method
/// so Rex's server-side terminal answers OSC 10/11 and CSI ?996n / mode 2031
/// queries from programs like Claude Code with the active light/dark scheme.
pub(super) fn rex_set_theme_args() -> serde_json::Value {
    let probed = theme::probed_terminal_colors();
    rex_set_theme_args_for(theme::mode(), probed.as_ref(), cached_ghostty_theme())
}

const fn rgb(r: u8, g: u8, b: u8) -> RgbColor {
    RgbColor { r, g, b }
}

fn built_in_theme(mode: ThemeMode) -> GhosttyTheme {
    match mode {
        ThemeMode::Dark => GhosttyTheme {
            foreground: Some(rgb(0xdc, 0xd7, 0xba)),
            background: Some(rgb(0x1f, 0x1f, 0x28)),
            cursor_color: Some(rgb(0xc8, 0xc0, 0x93)),
            palette: vec![
                (PaletteIndex(0), rgb(0x1f, 0x1f, 0x28)),
                (PaletteIndex(1), rgb(0xc3, 0x40, 0x43)),
                (PaletteIndex(2), rgb(0x76, 0x94, 0x6a)),
                (PaletteIndex(3), rgb(0xc0, 0xa3, 0x6e)),
                (PaletteIndex(4), rgb(0x7e, 0x9c, 0xd8)),
                (PaletteIndex(5), rgb(0x95, 0x7f, 0xb8)),
                (PaletteIndex(6), rgb(0x6a, 0x95, 0x89)),
                (PaletteIndex(7), rgb(0xdc, 0xd7, 0xba)),
                (PaletteIndex(8), rgb(0x54, 0x54, 0x6d)),
                (PaletteIndex(9), rgb(0xe8, 0x24, 0x24)),
                (PaletteIndex(10), rgb(0x98, 0xbb, 0x6c)),
                (PaletteIndex(11), rgb(0xe6, 0xc3, 0x84)),
                (PaletteIndex(12), rgb(0x7f, 0xb4, 0xca)),
                (PaletteIndex(13), rgb(0x93, 0x8a, 0xa9)),
                (PaletteIndex(14), rgb(0x7a, 0xa8, 0x9f)),
                (PaletteIndex(15), rgb(0xdc, 0xd7, 0xba)),
            ],
        },
        ThemeMode::Light => GhosttyTheme {
            foreground: Some(rgb(0x1f, 0x23, 0x28)),
            background: Some(rgb(0xff, 0xff, 0xff)),
            cursor_color: Some(rgb(0x09, 0x69, 0xda)),
            palette: vec![
                (PaletteIndex(0), rgb(0x24, 0x29, 0x2f)),
                (PaletteIndex(1), rgb(0xcf, 0x22, 0x2e)),
                (PaletteIndex(2), rgb(0x11, 0x63, 0x29)),
                (PaletteIndex(3), rgb(0x4d, 0x2d, 0x00)),
                (PaletteIndex(4), rgb(0x09, 0x69, 0xda)),
                (PaletteIndex(5), rgb(0x82, 0x50, 0xdf)),
                (PaletteIndex(6), rgb(0x1b, 0x7c, 0x83)),
                (PaletteIndex(7), rgb(0x6e, 0x77, 0x81)),
                (PaletteIndex(8), rgb(0x57, 0x60, 0x6a)),
                (PaletteIndex(9), rgb(0xa4, 0x0e, 0x26)),
                (PaletteIndex(10), rgb(0x1a, 0x7f, 0x37)),
                (PaletteIndex(11), rgb(0x63, 0x3c, 0x01)),
                (PaletteIndex(12), rgb(0x21, 0x8b, 0xff)),
                (PaletteIndex(13), rgb(0xa4, 0x75, 0xf9)),
                (PaletteIndex(14), rgb(0x31, 0x92, 0xaa)),
                (PaletteIndex(15), rgb(0x8c, 0x95, 0x9f)),
            ],
        },
    }
}

fn background_matches_mode(background: Option<RgbColor>, mode: ThemeMode) -> bool {
    let Some(bg) = background else {
        return false;
    };
    theme::color_is_light(bg.r, bg.g, bg.b) == (mode == ThemeMode::Light)
}

fn merge_theme(base: &mut GhosttyTheme, overlay: &GhosttyTheme) {
    if let Some(color) = overlay.foreground {
        base.foreground = Some(color);
    }
    if let Some(color) = overlay.background {
        base.background = Some(color);
    }
    if let Some(color) = overlay.cursor_color {
        base.cursor_color = Some(color);
    }
    for &(index, color) in &overlay.palette {
        if let Some(existing) = base.palette.iter_mut().find(|(i, _)| *i == index) {
            existing.1 = color;
        } else {
            base.palette.push((index, color));
        }
    }
}

fn theme_from_probed(probed: &ProbedTerminalColors) -> GhosttyTheme {
    GhosttyTheme {
        foreground: probed.foreground.map(|(r, g, b)| rgb(r, g, b)),
        background: probed.background.map(|(r, g, b)| rgb(r, g, b)),
        cursor_color: probed.cursor_color.map(|(r, g, b)| rgb(r, g, b)),
        palette: probed
            .palette
            .iter()
            .map(|&(index, (r, g, b))| (PaletteIndex(index), rgb(r, g, b)))
            .collect(),
    }
}

fn resolve_terminal_theme(
    mode: ThemeMode,
    probed: Option<&ProbedTerminalColors>,
    ghostty: Option<&GhosttyTheme>,
) -> GhosttyTheme {
    let mut resolved = built_in_theme(mode);
    if let Some(ghostty) = ghostty
        && background_matches_mode(ghostty.background, mode)
    {
        merge_theme(&mut resolved, ghostty);
    }
    if let Some(probed) = probed {
        let probed_theme = theme_from_probed(probed);
        if background_matches_mode(probed_theme.background, mode) {
            merge_theme(&mut resolved, &probed_theme);
        }
    }
    resolved
}

fn read_config() -> Result<Option<String>> {
    let mut programs = vec![PathBuf::from("ghostty")];
    if cfg!(target_os = "macos") {
        programs.push("/Applications/Ghostty.app/Contents/MacOS/ghostty".into());
        if let Some(home) = std::env::var_os("HOME") {
            programs
                .push(PathBuf::from(home).join("Applications/Ghostty.app/Contents/MacOS/ghostty"));
        }
    }
    for program in programs {
        let output = match Command::new(program).arg("+show-config").output() {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).context("Could not read Ghostty configuration"),
        };
        if !output.status.success() {
            bail!(
                "Ghostty configuration command exited with {}",
                output.status
            );
        }
        return Ok(Some(String::from_utf8(output.stdout)?));
    }
    Ok(None)
}

fn color(value: &str) -> Option<RgbColor> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let rgb = u32::from_str_radix(hex, 16).ok()?;
    Some(RgbColor {
        r: (rgb >> 16) as u8,
        g: (rgb >> 8) as u8,
        b: rgb as u8,
    })
}

fn parse_config(config: &str) -> GhosttyTheme {
    let mut theme = GhosttyTheme::default();
    for line in config.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "foreground" => {
                if let Some(color) = color(value) {
                    theme.foreground = Some(color);
                }
            }
            "background" => {
                if let Some(color) = color(value) {
                    theme.background = Some(color);
                }
            }
            "cursor-color" => {
                if let Some(color) = color(value) {
                    theme.cursor_color = Some(color);
                }
            }
            "palette" => {
                if let Some((index, value)) = value.split_once('=')
                    && let Ok(index) = index.trim().parse::<u8>()
                    && let Some(color) = color(value)
                {
                    theme.palette.push((PaletteIndex(index), color));
                }
            }
            _ => {}
        }
    }
    theme
}

fn apply_theme(terminal: &mut Terminal<'_, '_>, theme: &GhosttyTheme) -> Result<()> {
    if let Some(color) = theme.foreground {
        terminal.set_default_fg_color(Some(color))?;
    }
    if let Some(color) = theme.background {
        terminal.set_default_bg_color(Some(color))?;
    }
    if let Some(color) = theme.cursor_color {
        terminal.set_default_cursor_color(Some(color))?;
    }
    if !theme.palette.is_empty() {
        let mut palette = terminal.default_color_palette()?;
        for &(index, color) in &theme.palette {
            palette.set(index, color);
        }
        terminal.set_default_color_palette(Some(palette))?;
    }
    Ok(())
}

#[cfg(test)]
fn apply_config(terminal: &mut Terminal<'_, '_>, config: &str) -> Result<()> {
    apply_theme(terminal, &parse_config(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use libghostty_vt::style::{PaletteIndex, RgbColor};

    #[test]
    #[ignore = "requires installed Ghostty with foreground and background settings"]
    fn embedded_agent_ghostty_theme_loads_installed_configuration() {
        let config = read_config().unwrap().expect("Ghostty is not installed");
        let expected = |key: &str| {
            config
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once('=')?;
                    (name.trim() == key).then(|| color(value)).flatten()
                })
                .expect("appearance setting is missing")
        };
        let mut terminal = Terminal::new(12, 4).unwrap();
        load(&mut terminal);
        let mut state = libghostty_vt::RenderState::new().unwrap();
        let snapshot = state.update(&terminal).unwrap();
        let colors = snapshot.colors().unwrap();
        assert_eq!(colors.foreground, expected("foreground"));
        assert_eq!(colors.background, expected("background"));
    }

    #[test]
    fn embedded_agent_ghostty_theme_applies_effective_colors_and_palette() {
        let mut terminal = Terminal::new(12, 4).unwrap();
        apply_config(&mut terminal, "theme = Kanagawa Wave\nforeground = #e2dfce\nbackground = #1f1f28\ncursor-color = #c8c093\npalette = 1=#c34043\npalette = 255=#abcdef\nfont-size = 18\n").unwrap();
        assert_eq!(
            terminal.default_fg_color().unwrap(),
            Some(RgbColor {
                r: 0xe2,
                g: 0xdf,
                b: 0xce
            })
        );
        assert_eq!(
            terminal.default_bg_color().unwrap(),
            Some(RgbColor {
                r: 0x1f,
                g: 0x1f,
                b: 0x28
            })
        );
        assert_eq!(
            terminal.default_cursor_color().unwrap(),
            Some(RgbColor {
                r: 0xc8,
                g: 0xc0,
                b: 0x93
            })
        );
        let palette = terminal.default_color_palette().unwrap();
        assert_eq!(
            palette.get(PaletteIndex(1)),
            RgbColor {
                r: 0xc3,
                g: 0x40,
                b: 0x43
            }
        );
        assert_eq!(
            palette.get(PaletteIndex(255)),
            RgbColor {
                r: 0xab,
                g: 0xcd,
                b: 0xef
            }
        );
        let mut state = libghostty_vt::RenderState::new().unwrap();
        let snapshot = state.update(&terminal).unwrap();
        assert_eq!(
            snapshot.colors().unwrap().background,
            RgbColor {
                r: 0x1f,
                g: 0x1f,
                b: 0x28
            }
        );
    }

    #[test]
    fn embedded_agent_ghostty_theme_ignores_other_settings_and_bad_colors() {
        let mut terminal = Terminal::new(12, 4).unwrap();
        let palette = terminal.default_color_palette().unwrap();
        apply_config(&mut terminal, "background = #123456\nbackground = invalid\nforeground = #éabcd\npalette = 256=#abcdef\npalette = 1=oops\ncommand = ignored\n").unwrap();
        assert_eq!(
            terminal.default_bg_color().unwrap(),
            Some(RgbColor {
                r: 0x12,
                g: 0x34,
                b: 0x56
            })
        );
        assert_eq!(terminal.default_fg_color().unwrap(), None);
        assert_eq!(
            terminal
                .default_color_palette()
                .unwrap()
                .get(PaletteIndex(1)),
            palette.get(PaletteIndex(1))
        );
    }

    #[test]
    fn light_mode_ignores_dark_ghostty_config_and_uses_light_palette() {
        let dark_ghostty =
            parse_config("foreground = #dcd7ba\nbackground = #1f1f28\npalette = 1=#c34043\n");
        let resolved = resolve_terminal_theme(ThemeMode::Light, None, Some(&dark_ghostty));
        let bg = resolved.background.unwrap();
        let fg = resolved.foreground.unwrap();
        assert!(theme::color_is_light(bg.r, bg.g, bg.b));
        assert!(!theme::color_is_light(fg.r, fg.g, fg.b));
    }

    #[test]
    fn probed_terminal_colors_override_ghostty_when_polarity_matches_mode() {
        let light_ghostty =
            parse_config("foreground = #222222\nbackground = #f0f0f0\npalette = 1=#aa0000\n");
        let probed = ProbedTerminalColors {
            foreground: Some((0x14, 0x14, 0x13)),
            background: Some((0xfa, 0xf9, 0xf5)),
            cursor_color: Some((0xd9, 0x77, 0x57)),
            palette: vec![(1, (0xa8, 0x4b, 0x3a))],
        };
        let resolved =
            resolve_terminal_theme(ThemeMode::Light, Some(&probed), Some(&light_ghostty));
        assert_eq!(resolved.foreground, Some(rgb(0x14, 0x14, 0x13)));
        assert_eq!(resolved.background, Some(rgb(0xfa, 0xf9, 0xf5)));
        assert_eq!(resolved.cursor_color, Some(rgb(0xd9, 0x77, 0x57)));
        assert!(
            resolved
                .palette
                .contains(&(PaletteIndex(1), rgb(0xa8, 0x4b, 0x3a)))
        );
    }

    #[test]
    fn dark_mode_applies_matching_dark_ghostty_config() {
        let dark_ghostty =
            parse_config("foreground = #e2dfce\nbackground = #1f1f28\npalette = 1=#c34043\n");
        let resolved = resolve_terminal_theme(ThemeMode::Dark, None, Some(&dark_ghostty));
        assert_eq!(resolved.foreground, Some(rgb(0xe2, 0xdf, 0xce)));
        assert_eq!(resolved.background, Some(rgb(0x1f, 0x1f, 0x28)));
    }

    #[test]
    fn rex_set_theme_args_includes_scheme_and_mode_matching_colors() {
        let dark_ghostty =
            parse_config("foreground = #dcd7ba\nbackground = #1f1f28\npalette = 1=#c34043\n");
        let light = rex_set_theme_args_for(ThemeMode::Light, None, Some(&dark_ghostty));
        assert_eq!(light["scheme"], "light");
        assert_eq!(light["background"], "#ffffff");
        assert_eq!(light["foreground"], "#1f2328");
        assert!(
            light["palette"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "1=#cf222e")
        );

        let dark = rex_set_theme_args_for(ThemeMode::Dark, None, Some(&dark_ghostty));
        assert_eq!(dark["scheme"], "dark");
        assert_eq!(dark["background"], "#1f1f28");
        assert_eq!(dark["foreground"], "#dcd7ba");
    }
}
