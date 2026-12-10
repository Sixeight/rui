use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind};
use libghostty_vt::{
    Terminal,
    key::{self, Key, Mods},
    mouse,
    terminal::Mode,
};

pub(super) struct TerminalInputEncoder {
    key_encoder: key::Encoder<'static>,
    key_event: key::Event<'static>,
    mouse_encoder: mouse::Encoder<'static>,
    mouse_event: mouse::Event<'static>,
}

impl TerminalInputEncoder {
    pub(super) fn new() -> Result<Self> {
        Ok(Self {
            key_encoder: key::Encoder::new()?,
            key_event: key::Event::new()?,
            mouse_encoder: mouse::Encoder::new()?,
            mouse_event: mouse::Event::new()?,
        })
    }

    pub(super) fn encode_key(
        &mut self,
        terminal: &Terminal<'_, '_>,
        key: KeyEvent,
    ) -> Result<Vec<u8>> {
        self.key_event
            .set_unshifted_codepoint('\0')
            .set_utf8::<&str>(None);
        let physical = match key.code {
            KeyCode::Char(c) => {
                let unshifted = c.to_ascii_lowercase();
                self.key_event.set_unshifted_codepoint(unshifted);
                if !key.modifiers.contains(KeyModifiers::CONTROL) {
                    let c = if key.modifiers.contains(KeyModifiers::SHIFT) && c.is_ascii_lowercase()
                    {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    };
                    let mut utf8 = [0u8; 4];
                    self.key_event.set_utf8(Some(c.encode_utf8(&mut utf8)));
                }
                match unshifted {
                    'a'..='z' => [
                        Key::A,
                        Key::B,
                        Key::C,
                        Key::D,
                        Key::E,
                        Key::F,
                        Key::G,
                        Key::H,
                        Key::I,
                        Key::J,
                        Key::K,
                        Key::L,
                        Key::M,
                        Key::N,
                        Key::O,
                        Key::P,
                        Key::Q,
                        Key::R,
                        Key::S,
                        Key::T,
                        Key::U,
                        Key::V,
                        Key::W,
                        Key::X,
                        Key::Y,
                        Key::Z,
                    ][(unshifted as u8 - b'a') as usize],
                    '0'..='9' => [
                        Key::Digit0,
                        Key::Digit1,
                        Key::Digit2,
                        Key::Digit3,
                        Key::Digit4,
                        Key::Digit5,
                        Key::Digit6,
                        Key::Digit7,
                        Key::Digit8,
                        Key::Digit9,
                    ][(unshifted as u8 - b'0') as usize],
                    ' ' => Key::Space,
                    '[' => Key::BracketLeft,
                    ']' => Key::BracketRight,
                    '\\' => Key::Backslash,
                    '/' => Key::Slash,
                    '-' => Key::Minus,
                    '=' => Key::Equal,
                    '`' => Key::Backquote,
                    ',' => Key::Comma,
                    '.' => Key::Period,
                    ';' => Key::Semicolon,
                    '\'' => Key::Quote,
                    _ => Key::Unidentified,
                }
            }
            KeyCode::Enter => Key::Enter,
            KeyCode::Esc => Key::Escape,
            KeyCode::Backspace => Key::Backspace,
            KeyCode::Tab | KeyCode::BackTab => Key::Tab,
            KeyCode::Up => Key::ArrowUp,
            KeyCode::Down => Key::ArrowDown,
            KeyCode::Left => Key::ArrowLeft,
            KeyCode::Right => Key::ArrowRight,
            KeyCode::Home => Key::Home,
            KeyCode::End => Key::End,
            KeyCode::PageUp => Key::PageUp,
            KeyCode::PageDown => Key::PageDown,
            KeyCode::Delete => Key::Delete,
            KeyCode::Insert => Key::Insert,
            KeyCode::F(n @ 1..=12) => [
                Key::F1,
                Key::F2,
                Key::F3,
                Key::F4,
                Key::F5,
                Key::F6,
                Key::F7,
                Key::F8,
                Key::F9,
                Key::F10,
                Key::F11,
                Key::F12,
            ][usize::from(n - 1)],
            _ => return Ok(Vec::new()),
        };
        self.key_event.set_key(physical).set_action(match key.kind {
            KeyEventKind::Press => key::Action::Press,
            KeyEventKind::Repeat => key::Action::Repeat,
            KeyEventKind::Release => key::Action::Release,
        });
        let mut mods = Mods::empty();
        if key.modifiers.contains(KeyModifiers::SHIFT) || key.code == KeyCode::BackTab {
            mods |= Mods::SHIFT;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            mods |= Mods::CTRL;
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            mods |= Mods::ALT;
        }
        if key.modifiers.contains(KeyModifiers::SUPER) {
            mods |= Mods::SUPER;
        }
        self.key_event.set_mods(mods);
        self.key_encoder.set_options_from_terminal(terminal);
        let mut stack_buf = [0u8; 64];
        match self.key_encoder.encode(&self.key_event, &mut stack_buf) {
            Ok(len) => Ok(stack_buf[..len].to_vec()),
            Err(libghostty_vt::Error::OutOfSpace { required }) => {
                let mut output = Vec::with_capacity(required);
                self.key_encoder
                    .encode_to_vec(&self.key_event, &mut output)?;
                Ok(output)
            }
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn encode_mouse_scroll(
        &mut self,
        terminal: &Terminal<'_, '_>,
        event: MouseEvent,
        area: ratatui::layout::Rect,
    ) -> Result<Vec<u8>> {
        let button = match event.kind {
            MouseEventKind::ScrollUp => mouse::Button::Four,
            MouseEventKind::ScrollDown => mouse::Button::Five,
            _ => return Ok(Vec::new()),
        };
        self.mouse_event
            .set_action(mouse::Action::Press)
            .set_button(Some(button));
        self.mouse_event.set_position(mouse::Position {
            x: f32::from(event.column.saturating_sub(area.x)),
            y: f32::from(event.row.saturating_sub(area.y)),
        });
        let mut mods = Mods::empty();
        if event.modifiers.contains(KeyModifiers::SHIFT) {
            mods |= Mods::SHIFT;
        }
        if event.modifiers.contains(KeyModifiers::CONTROL) {
            mods |= Mods::CTRL;
        }
        if event.modifiers.contains(KeyModifiers::ALT) {
            mods |= Mods::ALT;
        }
        self.mouse_event.set_mods(mods);
        self.mouse_encoder
            .set_options_from_terminal(terminal)
            .set_size(mouse::EncoderSize {
                screen_width: u32::from(area.width),
                screen_height: u32::from(area.height),
                cell_width: 1,
                cell_height: 1,
                padding_top: 0,
                padding_bottom: 0,
                padding_left: 0,
                padding_right: 0,
            });
        let mut stack_buf = [0u8; 64];
        match self.mouse_encoder.encode(&self.mouse_event, &mut stack_buf) {
            Ok(len) => Ok(stack_buf[..len].to_vec()),
            Err(libghostty_vt::Error::OutOfSpace { required }) => {
                let mut output = Vec::with_capacity(required);
                self.mouse_encoder
                    .encode_to_vec(&self.mouse_event, &mut output)?;
                Ok(output)
            }
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(test)]
pub(super) fn encode_key(terminal: &Terminal<'_, '_>, key: KeyEvent) -> Result<Vec<u8>> {
    TerminalInputEncoder::new()?.encode_key(terminal, key)
}

pub(super) fn encode_paste(terminal: &Terminal<'_, '_>, text: &str) -> Result<Vec<u8>> {
    let mut data = text.replace("\r\n", "\n").replace('\r', "\n").into_bytes();
    let mut output = vec![0; data.len() + 12];
    let count = libghostty_vt::paste::encode(
        &mut data,
        terminal.mode(Mode::BRACKETED_PASTE)?,
        &mut output,
    )?;
    output.truncate(count);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_input_encoder_does_not_leak_previous_key_or_mouse_state() {
        let mut terminal = Terminal::new(20, 6).unwrap();
        let mut encoder = TerminalInputEncoder::new().unwrap();

        assert_eq!(
            encoder
                .encode_key(
                    &terminal,
                    KeyEvent::new(KeyCode::Char('日'), KeyModifiers::NONE)
                )
                .unwrap(),
            "日".as_bytes()
        );
        // Non-char key after unicode char must not carry over stale utf8/unshifted codepoint.
        assert_eq!(
            encoder
                .encode_key(&terminal, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE))
                .unwrap(),
            b"\x1b[A"
        );
        assert_eq!(
            encoder
                .encode_key(
                    &terminal,
                    KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
                )
                .unwrap(),
            b"\x03"
        );
        assert_eq!(
            encoder
                .encode_key(&terminal, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
                .unwrap(),
            b"\r"
        );
        assert_eq!(
            encoder
                .encode_key(
                    &terminal,
                    KeyEvent::new(KeyCode::Char('a'), KeyModifiers::SHIFT)
                )
                .unwrap(),
            b"A"
        );

        terminal.vt_write(b"\x1b[?1000h\x1b[?1006h");
        let area = ratatui::layout::Rect::new(10, 2, 20, 6);
        assert_eq!(
            encoder
                .encode_mouse_scroll(
                    &terminal,
                    MouseEvent {
                        kind: MouseEventKind::ScrollUp,
                        column: 15,
                        row: 4,
                        modifiers: KeyModifiers::NONE,
                    },
                    area,
                )
                .unwrap(),
            b"\x1b[<64;6;3M"
        );
        assert_eq!(
            encoder
                .encode_mouse_scroll(
                    &terminal,
                    MouseEvent {
                        kind: MouseEventKind::ScrollDown,
                        column: 12,
                        row: 3,
                        modifiers: KeyModifiers::NONE,
                    },
                    area,
                )
                .unwrap(),
            b"\x1b[<65;3;2M"
        );
    }
}
