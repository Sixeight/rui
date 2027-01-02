use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::num::NonZeroU16;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use base64::Engine as _;
use ratatui::{
    Frame,
    buffer::{Buffer, CellDiffOption},
    layout::Rect,
    style::Color,
};
use ratatui_image::picker::{Picker, ProtocolType};

const KITTY_PLACEHOLDER: char = '\u{10EEEE}';
const UNIT_CELL_WIDTH: CellDiffOption = CellDiffOption::ForcedWidth(NonZeroU16::MIN);
const KITTY_CHUNK_BYTES: usize = 4096 / 4 * 3;
const KITTY_SEND_ATTEMPTS: u8 = 3;

/// Row/column encoding table from the Kitty graphics protocol (Unicode placeholders).
const KITTY_DIACRITICS: [u32; 297] = [
    0x305, 0x30D, 0x30E, 0x310, 0x312, 0x33D, 0x33E, 0x33F, 0x346, 0x34A, 0x34B, 0x34C, 0x350,
    0x351, 0x352, 0x357, 0x35B, 0x363, 0x364, 0x365, 0x366, 0x367, 0x368, 0x369, 0x36A, 0x36B,
    0x36C, 0x36D, 0x36E, 0x36F, 0x483, 0x484, 0x485, 0x486, 0x487, 0x592, 0x593, 0x594, 0x595,
    0x597, 0x598, 0x599, 0x59C, 0x59D, 0x59E, 0x59F, 0x5A0, 0x5A1, 0x5A8, 0x5A9, 0x5AB, 0x5AC,
    0x5AF, 0x5C4, 0x610, 0x611, 0x612, 0x613, 0x614, 0x615, 0x616, 0x617, 0x657, 0x658, 0x659,
    0x65A, 0x65B, 0x65D, 0x65E, 0x6D6, 0x6D7, 0x6D8, 0x6D9, 0x6DA, 0x6DB, 0x6DC, 0x6DF, 0x6E0,
    0x6E1, 0x6E2, 0x6E4, 0x6E7, 0x6E8, 0x6EB, 0x6EC, 0x730, 0x732, 0x733, 0x735, 0x736, 0x73A,
    0x73D, 0x73F, 0x740, 0x741, 0x743, 0x745, 0x747, 0x749, 0x74A, 0x7EB, 0x7EC, 0x7ED, 0x7EE,
    0x7EF, 0x7F0, 0x7F1, 0x7F3, 0x816, 0x817, 0x818, 0x819, 0x81B, 0x81C, 0x81D, 0x81E, 0x81F,
    0x820, 0x821, 0x822, 0x823, 0x825, 0x826, 0x827, 0x829, 0x82A, 0x82B, 0x82C, 0x82D, 0x951,
    0x953, 0x954, 0xF82, 0xF83, 0xF86, 0xF87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17,
    0x1A75, 0x1A76, 0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F,
    0x1B70, 0x1B71, 0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0, 0x1DC1,
    0x1DC3, 0x1DC4, 0x1DC5, 0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1, 0x1DD2, 0x1DD3,
    0x1DD4, 0x1DD5, 0x1DD6, 0x1DD7, 0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC, 0x1DDD, 0x1DDE, 0x1DDF,
    0x1DE0, 0x1DE1, 0x1DE2, 0x1DE3, 0x1DE4, 0x1DE5, 0x1DE6, 0x1DFE, 0x20D0, 0x20D1, 0x20D4, 0x20D5,
    0x20D6, 0x20D7, 0x20DB, 0x20DC, 0x20E1, 0x20E7, 0x20E9, 0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0,
    0x2DE1, 0x2DE2, 0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6, 0x2DE7, 0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC,
    0x2DED, 0x2DEE, 0x2DEF, 0x2DF0, 0x2DF1, 0x2DF2, 0x2DF3, 0x2DF4, 0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8,
    0x2DF9, 0x2DFA, 0x2DFB, 0x2DFC, 0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C, 0xA67D, 0xA6F0, 0xA6F1,
    0xA8E0, 0xA8E1, 0xA8E2, 0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9, 0xA8EA, 0xA8EB,
    0xA8EC, 0xA8ED, 0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8, 0xAABE,
    0xAABF, 0xAAC1, 0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38,
    0x1D185, 0x1D186, 0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242,
    0x1D243, 0x1D244,
];

fn next_hidpi_kitty_id() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(0x00E0_0001);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if id >= 0x00FE_FF00 {
        NEXT.store(0x00E0_0001, Ordering::Relaxed);
        0x00E0_0001
    } else {
        id
    }
}

fn kitty_diacritic(index: u16) -> char {
    let idx = usize::from(index).min(KITTY_DIACRITICS.len() - 1);
    char::from_u32(KITTY_DIACRITICS[idx]).unwrap_or('\u{305}')
}

fn in_tmux_env() -> bool {
    std::env::var("TERM").is_ok_and(|term| term.starts_with("tmux"))
        || std::env::var("TERM_PROGRAM").is_ok_and(|program| program == "tmux")
}

struct HidpiKittyPlacement {
    id: u32,
    cells: (u16, u16),
    font_size: (u16, u16),
    transmit: Rc<str>,
    sends_left: u8,
}

/// Decoded image paired with its pixel byte footprint for cache budgeting.
pub struct LoadedImage {
    inner: mat::image::LoadedImage,
    hidpi_source: image::DynamicImage,
    hidpi_kitty: Option<HidpiKittyPlacement>,
    stale_kitty_id: Option<u32>,
    byte_size: usize,
}

impl LoadedImage {
    pub(crate) fn new(source: image::DynamicImage) -> Self {
        let byte_size = source.as_bytes().len();
        let hidpi_source = source.clone();
        Self {
            inner: mat::image::LoadedImage::new(source),
            hidpi_source,
            hidpi_kitty: None,
            stale_kitty_id: None,
            byte_size,
        }
    }

    pub(crate) fn byte_size(&self) -> usize {
        self.byte_size
    }

    #[cfg(test)]
    pub(crate) fn kitty_send_state(&self) -> Option<(u8, u8)> {
        self.hidpi_kitty
            .as_ref()
            .map(|k| (k.sends_left, 0))
            .or_else(|| self.inner.kitty_send_state())
    }

    /// Release off-screen Kitty placement state so scrolling back into view
    /// retransmits cleanly if the terminal dropped the image while off-screen.
    pub(crate) fn release(&mut self) {
        if let Some(old) = self.hidpi_kitty.take() {
            self.stale_kitty_id = Some(old.id);
        }
        self.inner.release();
    }

    pub(crate) fn release_all(&mut self) {
        if let Some(old) = self.hidpi_kitty.take() {
            self.stale_kitty_id = Some(old.id);
        }
        self.inner.release_all();
    }

    pub(crate) fn render(
        &mut self,
        frame: &mut Frame,
        picker: &Picker,
        full_slot: Rect,
        visible_height: u16,
        first_row: u16,
        first_of_frame: bool,
    ) -> bool {
        if full_slot.width == 0 || full_slot.height == 0 || visible_height == 0 {
            return false;
        }
        if picker.protocol_type() == ProtocolType::Kitty {
            let source = &self.hidpi_source;
            let font = picker.font_size();
            let font_size = (font.width.max(1), font.height.max(1));
            let encodable = KITTY_DIACRITICS.len() as u16;
            let (w_cells, h_cells) = fitted_image_cells(
                (source.width(), source.height()),
                font_size,
                (
                    full_slot.width.min(encodable),
                    full_slot.height.min(encodable),
                ),
            );
            if w_cells == 0 || h_cells == 0 {
                return false;
            }
            let vis_h = h_cells.saturating_sub(first_row).min(visible_height);
            if vis_h == 0 {
                return false;
            }
            let cells = (w_cells, h_cells);
            let needs_rebuild = match &self.hidpi_kitty {
                Some(existing) => existing.cells != cells || existing.font_size != font_size,
                None => true,
            };
            if needs_rebuild {
                let old_id = self
                    .hidpi_kitty
                    .take()
                    .map(|k| k.id)
                    .or_else(|| self.stale_kitty_id.take());
                let id = next_hidpi_kitty_id();
                // Transmit up to 2x Retina pixels when TIOCGWINSZ reports logical 1x cell
                // dimensions (`fh < 22`; `zi` zoom halves cell size further so `fh < 12` uses 4x),
                // paired with explicit `c=cols,r=rows` so Kitty / libghostty maps all Retina
                // pixels crisply into the exact cell rectangle.
                let pixel_scale = if font_size.1 < 12 {
                    4u32
                } else if font_size.1 < 22 {
                    2u32
                } else {
                    1u32
                };
                let max_w = u32::from(w_cells) * u32::from(font_size.0) * pixel_scale;
                let max_h = u32::from(h_cells) * u32::from(font_size.1) * pixel_scale;
                let in_tmux = in_tmux_env();
                let transmit: Rc<str> = if source.width() <= max_w && source.height() <= max_h {
                    encode_hidpi_kitty_transmit(source, id, old_id, cells, in_tmux).into()
                } else {
                    let resized =
                        source.resize_exact(max_w, max_h, image::imageops::FilterType::Lanczos3);
                    encode_hidpi_kitty_transmit(&resized, id, old_id, cells, in_tmux).into()
                };
                self.hidpi_kitty = Some(HidpiKittyPlacement {
                    id,
                    cells,
                    font_size,
                    transmit,
                    sends_left: KITTY_SEND_ATTEMPTS,
                });
            }
            if let Some(placement) = &mut self.hidpi_kitty {
                let transmit = (placement.sends_left > 0).then(|| placement.transmit.clone());
                let visible = Rect::new(full_slot.x, full_slot.y, w_cells, vis_h);
                render_hidpi_kitty_placeholders(
                    visible,
                    frame.buffer_mut(),
                    placement.id,
                    transmit.as_deref(),
                    first_row,
                );
                if transmit.is_some() {
                    placement.sends_left = placement.sends_left.saturating_sub(1);
                }
                force_unit_width_for_kitty_placeholders(frame.buffer_mut(), visible, vis_h);
                return true;
            }
        }
        self.inner.render(
            frame,
            picker,
            full_slot,
            visible_height,
            first_row,
            first_of_frame,
        )
    }
}

fn encode_hidpi_kitty_transmit(
    image: &image::DynamicImage,
    id: u32,
    delete_old_id: Option<u32>,
    cells: (u16, u16),
    in_tmux: bool,
) -> String {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};

    let rgba = image.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    let mut png = Vec::new();
    let _ = PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub)
        .write_image(
            rgba.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        );
    let chunks: Vec<&[u8]> = png.chunks(KITTY_CHUNK_BYTES).collect();
    let chunk_count = chunks.len();
    let (open, esc, close) = if in_tmux {
        ("\u{1b}Ptmux;", "\u{1b}\u{1b}", "\u{1b}\\")
    } else {
        ("", "\u{1b}", "")
    };
    let (cols, rows) = cells;
    let mut sequence = String::new();
    if let Some(old_id) = delete_old_id {
        let _ = write!(
            sequence,
            "{open}{esc}_Ga=d,d=I,i={old_id},q=2{esc}\\{close}"
        );
    }
    for (index, chunk) in chunks.into_iter().enumerate() {
        let payload = base64::engine::general_purpose::STANDARD.encode(chunk);
        let more = u8::from(index + 1 < chunk_count);
        sequence.push_str(open);
        sequence.push_str(esc);
        if index == 0 {
            let _ = write!(
                sequence,
                "_Gq=2,i={id},a=T,U=1,c={cols},r={rows},f=100,t=d,s={width},v={height},m={more};{payload}"
            );
        } else {
            let _ = write!(sequence, "_Gq=2,m={more};{payload}");
        }
        sequence.push_str(esc);
        sequence.push('\\');
        sequence.push_str(close);
    }
    sequence
}

fn render_hidpi_kitty_placeholders(
    area: Rect,
    buffer: &mut Buffer,
    id: u32,
    transmit: Option<&str>,
    first_row: u16,
) {
    let [id_extra, red, green, blue] = id.to_be_bytes();
    let mut transmit = transmit;
    for row in 0..area.height {
        for col in 0..area.width {
            let Some(cell) = buffer.cell_mut((area.x + col, area.y + row)) else {
                continue;
            };
            let mut symbol = transmit.take().unwrap_or_default().to_string();
            symbol.push(KITTY_PLACEHOLDER);
            symbol.push(kitty_diacritic(first_row.saturating_add(row)));
            symbol.push(kitty_diacritic(col));
            symbol.push(kitty_diacritic(u16::from(id_extra)));
            cell.set_symbol(&symbol);
            cell.set_fg(Color::Rgb(red, green, blue));
        }
    }
}

fn fitted_image_cells(image: (u32, u32), font: (u16, u16), area: (u16, u16)) -> (u16, u16) {
    let (img_w, img_h) = image;
    let (fw, fh) = font;
    let (cols, rows) = area;
    if img_w == 0 || img_h == 0 || fw == 0 || fh == 0 || cols == 0 || rows == 0 {
        return (0, 0);
    }
    let avail_w = f64::from(cols) * f64::from(fw);
    let avail_h = f64::from(rows) * f64::from(fh);
    let scale = (avail_w / f64::from(img_w))
        .min(avail_h / f64::from(img_h))
        .min(1.0);
    let w_cells = ((f64::from(img_w) * scale) / f64::from(fw))
        .round()
        .clamp(1.0, f64::from(cols)) as u16;
    let h_cells = ((f64::from(img_h) * scale) / f64::from(fh))
        .round()
        .clamp(1.0, f64::from(rows)) as u16;
    (w_cells, h_cells)
}

fn force_unit_width_for_kitty_placeholders(
    buffer: &mut Buffer,
    full_slot: Rect,
    visible_height: u16,
) {
    let bounds = Rect::new(
        full_slot.x,
        full_slot.y,
        full_slot.width,
        full_slot.height.min(visible_height),
    )
    .intersection(*buffer.area());
    for y in bounds.top()..bounds.bottom() {
        let mut saw_placeholder = false;
        for x in bounds.left()..bounds.right() {
            let Some(cell) = buffer.cell_mut((x, y)) else {
                break;
            };
            if cell.symbol().contains(KITTY_PLACEHOLDER) {
                cell.set_diff_option(UNIT_CELL_WIDTH);
                saw_placeholder = true;
            } else {
                break;
            }
        }
        if !saw_placeholder {
            break;
        }
    }
}

impl std::ops::Deref for LoadedImage {
    type Target = mat::image::LoadedImage;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl std::ops::DerefMut for LoadedImage {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

pub enum ImageState {
    /// Previous fetch attempts let the caller keep retry placeholders compact.
    Loading {
        attempts: u8,
    },
    Loaded(Box<LoadedImage>),
    /// Remote URL turned out to be video; show a placeholder, not pixels.
    Video,
    Failed {
        /// Tick after which the fetch may be tried again.
        retry_after: usize,
    },
}

impl ImageState {
    pub(crate) fn byte_size(&self) -> usize {
        match self {
            Self::Loaded(loaded) => loaded.byte_size(),
            Self::Loading { .. } | Self::Video | Self::Failed { .. } => 0,
        }
    }
}

/// Decoded pixel memory budget for cached images (64 MiB).
pub(crate) const IMAGE_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Upper bound on total image cache entries (including Loading/Failed/Video markers).
pub(crate) const IMAGE_CACHE_MAX_ENTRIES: usize = 2048;

struct ImageCacheEntry {
    state: ImageState,
    last_used: u64,
}

pub(crate) struct ImageCache {
    map: HashMap<String, ImageCacheEntry>,
    clock: u64,
    max_bytes: usize,
    max_entries: usize,
}

impl ImageCache {
    pub(crate) fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            clock: 0,
            max_bytes,
            max_entries,
        }
    }

    fn next_clock(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    #[cfg(test)]
    pub(crate) fn get(&mut self, key: &str) -> Option<&ImageState> {
        let tick = self.next_clock();
        self.map.get_mut(key).map(|entry| {
            entry.last_used = tick;
            &entry.state
        })
    }

    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut ImageState> {
        let tick = self.next_clock();
        self.map.get_mut(key).map(|entry| {
            entry.last_used = tick;
            &mut entry.state
        })
    }

    pub(crate) fn peek(&self, key: &str) -> Option<&ImageState> {
        self.map.get(key).map(|entry| &entry.state)
    }

    pub(crate) fn contains_key(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    #[cfg(test)]
    pub(crate) fn remove(&mut self, key: &str) -> Option<ImageState> {
        self.map.remove(key).map(|entry| entry.state)
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (&String, &mut ImageState)> {
        self.map.iter_mut().map(|(k, entry)| (k, &mut entry.state))
    }

    pub(crate) fn loaded_bytes(&self) -> usize {
        self.map.values().map(|entry| entry.state.byte_size()).sum()
    }

    pub(crate) fn is_at_budget(&self) -> bool {
        self.loaded_bytes() >= self.max_bytes || self.map.len() >= self.max_entries
    }

    #[cfg(test)]
    pub(crate) fn insert(&mut self, key: String, state: ImageState) {
        let empty = HashSet::new();
        self.insert_protecting(key, state, &empty);
    }

    pub(crate) fn insert_protecting(
        &mut self,
        key: String,
        state: ImageState,
        protected: &HashSet<String>,
    ) {
        let tick = self.next_clock();
        self.map.insert(
            key.clone(),
            ImageCacheEntry {
                state,
                last_used: tick,
            },
        );
        self.evict_if_needed(protected, Some(&key));
    }

    pub(crate) fn evict_unprotected(&mut self, protected: &HashSet<String>) {
        self.evict_if_needed(protected, None);
    }

    fn evict_if_needed(&mut self, protected: &HashSet<String>, keep: Option<&str>) {
        let is_protected =
            |k: &String| keep.is_some_and(|kept| kept == k.as_str()) || protected.contains(k);

        let mut loaded_bytes = self.loaded_bytes();
        while loaded_bytes > self.max_bytes {
            let victim = self
                .map
                .iter()
                .filter(|(k, entry)| entry.state.byte_size() > 0 && !is_protected(k))
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone());
            let Some(victim) = victim else {
                break;
            };
            if let Some(removed) = self.map.remove(&victim) {
                loaded_bytes = loaded_bytes.saturating_sub(removed.state.byte_size());
            }
        }

        while self.map.len() > self.max_entries {
            let victim = self
                .map
                .iter()
                .filter(|(k, _)| !is_protected(k))
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone());
            let Some(victim) = victim else {
                break;
            };
            self.map.remove(&victim);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_limits_for_test(&mut self, max_bytes: usize, max_entries: usize) {
        self.max_bytes = max_bytes;
        self.max_entries = max_entries;
    }
}

/// How many times a single image URL is fetched before giving up on it.
pub(crate) const MAX_IMAGE_FETCH_ATTEMPTS: u8 = 3;
/// Ticks to wait before retrying a failed fetch (~3s at the fast tick rate).
pub(crate) const IMAGE_RETRY_TICKS: usize = 40;

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{
        Terminal,
        backend::TestBackend,
        buffer::CellDiffOption,
        layout::Rect,
        style::{Color, Style},
        text::{Line, Span},
        widgets::Paragraph,
    };
    use ratatui_image::picker::{Picker, ProtocolType};

    #[test]
    fn kitty_render_forces_unit_cell_width_so_buffer_diff_preserves_following_cells() {
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);

        let pixels = image::RgbaImage::from_fn(64, 16, |x, y| {
            let seed = (x.wrapping_mul(37) ^ y.wrapping_mul(91)) as u8;
            image::Rgba([seed, seed.wrapping_mul(3), seed.wrapping_add(77), 255])
        });
        let mut loaded = LoadedImage::new(image::DynamicImage::ImageRgba8(pixels));
        let mut terminal = Terminal::new(TestBackend::new(30, 3)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Paragraph::new(vec![
                        Line::from("L|        |RIGHT"),
                        Line::from(vec![
                            Span::styled(
                                " v1.45.0 ",
                                Style::default().fg(Color::Yellow).bg(Color::DarkGray),
                            ),
                            Span::raw(" → "),
                            Span::styled(
                                " v1.48.0 ",
                                Style::default().fg(Color::Yellow).bg(Color::DarkGray),
                            ),
                        ]),
                    ]),
                    frame.area(),
                );
                assert!(loaded.render(frame, &picker, Rect::new(2, 0, 8, 1), 1, 0, true));
            })
            .unwrap();

        let backend_buf = terminal.backend().buffer();
        for x in 2..10 {
            let cell = backend_buf.cell((x, 0)).unwrap();
            assert!(
                cell.symbol().contains('\u{10EEEE}'),
                "expected kitty placeholder at col {x}, got {:?}",
                cell.symbol()
            );
            assert_eq!(
                cell.diff_option,
                CellDiffOption::ForcedWidth(std::num::NonZeroU16::MIN),
                "expected unit forced width at col {x}"
            );
        }
        let after_image: String = (10..16)
            .map(|x| backend_buf.cell((x, 0)).unwrap().symbol())
            .collect();
        assert_eq!(after_image, "|RIGHT");

        let second_row: String = (0..21)
            .map(|x| backend_buf.cell((x, 1)).unwrap().symbol())
            .collect();
        assert_eq!(second_row, " v1.45.0  →  v1.48.0 ");
    }

    #[test]
    fn kitty_render_transmits_2x_retina_pixels_with_explicit_cell_dimensions() {
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);

        let pixels = image::RgbaImage::from_pixel(1600, 640, image::Rgba([40, 80, 120, 255]));
        let mut loaded = LoadedImage::new(image::DynamicImage::ImageRgba8(pixels));
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal
            .draw(|frame| {
                assert!(loaded.render(frame, &picker, Rect::new(0, 0, 100, 20), 20, 0, true));
            })
            .unwrap();

        let first = terminal.backend().buffer().cell((0, 0)).unwrap().symbol();
        assert!(
            first.contains("U=1,c=100,r=20,"),
            "expected explicit c=100,r=20 virtual placement in kitty header, got {:?}",
            &first[..first.len().min(120)]
        );
        assert!(
            first.contains("s=1600,v=640,"),
            "expected full 2x Retina pixel dimensions s=1600,v=640 (not 1x 800x320), got {:?}",
            &first[..first.len().min(120)]
        );
    }

    #[test]
    fn kitty_render_replaces_image_id_and_deletes_old_placement_after_zoom_and_release() {
        #[allow(deprecated)]
        let mut normal_picker = Picker::from_fontsize((8, 16).into());
        normal_picker.set_protocol_type(ProtocolType::Kitty);
        #[allow(deprecated)]
        let mut zoom_picker = Picker::from_fontsize((4, 8).into());
        zoom_picker.set_protocol_type(ProtocolType::Kitty);

        let pixels = image::RgbaImage::from_pixel(1600, 640, image::Rgba([40, 80, 120, 255]));
        let mut loaded = LoadedImage::new(image::DynamicImage::ImageRgba8(pixels));
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();

        let extract_id = |sym: &str| -> u32 {
            sym.split("i=")
                .nth(1)
                .and_then(|s| s.split(',').next())
                .and_then(|s| s.parse().ok())
                .expect("kitty image id")
        };

        // 1. Initial inline render
        terminal
            .draw(|frame| {
                assert!(loaded.render(frame, &normal_picker, Rect::new(0, 0, 80, 16), 16, 0, true));
            })
            .unwrap();
        let sym1 = terminal
            .backend()
            .buffer()
            .cell((0, 0))
            .unwrap()
            .symbol()
            .to_string();
        let id1 = extract_id(&sym1);
        assert!(sym1.contains("U=1,c=80,r=16,"));

        // 2. Zoomed render (`zi`)
        terminal
            .draw(|frame| {
                assert!(loaded.render(frame, &zoom_picker, Rect::new(0, 0, 120, 40), 40, 0, true));
            })
            .unwrap();
        let sym2 = terminal
            .backend()
            .buffer()
            .cell((0, 0))
            .unwrap()
            .symbol()
            .to_string();
        assert!(
            sym2.contains(&format!("a=d,d=I,i={id1}")),
            "zoom should delete previous inline placement id={id1}, got {:?}",
            &sym2[..sym2.len().min(120)]
        );
        let id2 = extract_id(
            sym2.split("a=T")
                .next()
                .unwrap_or(&sym2)
                .rsplit("i=")
                .next()
                .map_or(&sym2, |_| {
                    &sym2[sym2.find("a=T").unwrap_or(0).saturating_sub(24)..]
                }),
        );
        assert_ne!(id2, id1, "zoom should allocate a fresh kitty image id");

        // 3. Close zoom (`release_all`) and return to inline render
        loaded.release_all();
        terminal
            .draw(|frame| {
                assert!(loaded.render(frame, &normal_picker, Rect::new(0, 0, 80, 16), 16, 0, true));
            })
            .unwrap();
        let sym3 = terminal
            .backend()
            .buffer()
            .cell((0, 0))
            .unwrap()
            .symbol()
            .to_string();
        assert!(
            sym3.contains(&format!("a=d,d=I,i={id2}")),
            "returning from zoom should delete zoomed placement id={id2}, got {:?}",
            &sym3[..sym3.len().min(140)]
        );
        assert!(
            sym3.contains("U=1,c=80,r=16,"),
            "returning from zoom should restore inline c=80,r=16 placement, got {:?}",
            &sym3[..sym3.len().min(140)]
        );
    }

    #[test]
    fn kitty_offscreen_release_rearms_hidpi_transmit_on_return() {
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);

        let pixels = image::RgbaImage::from_pixel(640, 256, image::Rgba([20, 40, 60, 255]));
        let mut loaded = LoadedImage::new(image::DynamicImage::ImageRgba8(pixels));
        assert_eq!(loaded.byte_size(), 640 * 256 * 4);

        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        // Exhaust initial send budget (3 frames)
        for _ in 0..KITTY_SEND_ATTEMPTS {
            terminal
                .draw(|frame| {
                    assert!(loaded.render(frame, &picker, Rect::new(0, 0, 80, 16), 16, 0, true));
                })
                .unwrap();
        }
        // Next static frame emits no transmit sequence
        terminal
            .draw(|frame| {
                assert!(loaded.render(frame, &picker, Rect::new(0, 0, 80, 16), 16, 0, true));
            })
            .unwrap();
        assert!(
            !terminal
                .backend()
                .buffer()
                .cell((0, 0))
                .unwrap()
                .symbol()
                .contains("a=T,U=1,")
        );

        // Scroll off-screen -> `release()` must re-arm HiDPI transmit on return
        loaded.release();
        terminal
            .draw(|frame| {
                assert!(loaded.render(frame, &picker, Rect::new(0, 0, 80, 16), 16, 0, true));
            })
            .unwrap();
        let sym = terminal.backend().buffer().cell((0, 0)).unwrap().symbol();
        assert!(
            sym.contains("a=d,d=I,i=") && sym.contains("a=T,U=1,"),
            "expected offscreen release to delete old id and retransmit, got {:?}",
            &sym[..sym.len().min(140)]
        );
    }
}
