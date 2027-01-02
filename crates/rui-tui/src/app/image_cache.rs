use std::collections::{HashMap, HashSet};
use std::num::NonZeroU16;

use ratatui::{
    Frame,
    buffer::{Buffer, CellDiffOption},
    layout::Rect,
};
use ratatui_image::picker::{Picker, ProtocolType};

const KITTY_PLACEHOLDER: char = '\u{10EEEE}';
const UNIT_CELL_WIDTH: CellDiffOption = CellDiffOption::ForcedWidth(NonZeroU16::MIN);

/// Decoded image paired with its pixel byte footprint for cache budgeting.
pub struct LoadedImage {
    inner: mat::image::LoadedImage,
    byte_size: usize,
}

impl LoadedImage {
    pub(crate) fn new(source: image::DynamicImage) -> Self {
        let byte_size = source.as_bytes().len();
        Self {
            inner: mat::image::LoadedImage::new(source),
            byte_size,
        }
    }

    pub(crate) fn byte_size(&self) -> usize {
        self.byte_size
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
        let drawn = self.inner.render(
            frame,
            picker,
            full_slot,
            visible_height,
            first_row,
            first_of_frame,
        );
        if drawn && picker.protocol_type() == ProtocolType::Kitty {
            // `mat`'s Kitty renderer prefixes the first placeholder cell with
            // the graphics transmit escape sequence. Without a forced width of
            // 1, ratatui 0.30's `BufferDiff` treats the escape sequence's
            // string width as a multi-column grapheme and skips hundreds of
            // following cells.
            force_unit_width_for_kitty_placeholders(frame.buffer_mut(), full_slot, visible_height);
        }
        drawn
    }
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
}
