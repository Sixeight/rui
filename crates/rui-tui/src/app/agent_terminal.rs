use anyhow::{Context, Result, bail};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use libghostty_vt::Terminal;
use libghostty_vt::terminal::{
    ClipboardLocation, ClipboardWriteError, ColorScheme, Mode, ProgramStatusKind,
    ProgramStatusState, SemanticPromptKind,
};
use portable_pty::{Child, CommandBuilder, MasterPty, NativePtySystem, PtySize, PtySystem};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    text::{Line, Span},
};
use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::rc::Rc;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, SyncSender, TryRecvError},
};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use unicode_width::UnicodeWidthStr;

use crate::rex_status::{BlockedKind, ProgramState, ProgramStatusStore, ReceivedProgramStatus};

#[cfg(test)]
use super::agent_terminal_input::encode_key;
use super::agent_terminal_input::{TerminalInputEncoder, encode_paste};
use super::agent_terminal_view::{
    NARROW_AGENT_PANEL_WIDTH, TerminalRenderer, effective_panel_area, inner_area,
    is_narrow_agent_area, panel_area, panel_layout,
};

const PTY_READ_BUFFER_SIZE: usize = 32 * 1024;
const PTY_OUTPUT_CHANNEL_CAPACITY: usize = 128;
const MAX_POLL_CHUNKS: usize = 64;
const MAX_POLL_BYTES: usize = 512 * 1024;
const SYNC_OUTPUT_HOLD_TIMEOUT: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentInputOutcome {
    Ignored,
    Forwarded,
    Redraw,
}

fn prefix_key(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char(']' | '5')) && key.modifiers == KeyModifiers::CONTROL
}

fn focus_toggle_key(key: KeyEvent) -> bool {
    (matches!(key.code, KeyCode::Char('\\' | '4')) && key.modifiers == KeyModifiers::CONTROL)
        || (key.code == KeyCode::F(6) && key.modifiers.is_empty())
}

fn focus_rui_key(key: KeyEvent) -> bool {
    (key.code == KeyCode::Esc && key.modifiers == KeyModifiers::SHIFT)
        || (matches!(key.code, KeyCode::Char('h' | 'H')) && key.modifiers == KeyModifiers::ALT)
}

fn focus_agent_key(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('l' | 'L')) && key.modifiers == KeyModifiers::ALT
}

fn agent_terminal_root_hints(width: u16, focused: bool) -> [super::KeyHint; 2] {
    if focused {
        if width >= 38 {
            [
                super::KeyHint {
                    keys: "F6",
                    desc: "back to rui",
                },
                super::KeyHint {
                    keys: "Ctrl-]",
                    desc: "panel menu",
                },
            ]
        } else {
            [
                super::KeyHint {
                    keys: "F6",
                    desc: "rui",
                },
                super::KeyHint {
                    keys: "Ctrl-]",
                    desc: "menu",
                },
            ]
        }
    } else if width >= 38 {
        [
            super::KeyHint {
                keys: "F6",
                desc: "focus agent",
            },
            super::KeyHint {
                keys: "Ctrl-]",
                desc: "panel menu",
            },
        ]
    } else {
        [
            super::KeyHint {
                keys: "F6",
                desc: "focus",
            },
            super::KeyHint {
                keys: "Ctrl-]",
                desc: "menu",
            },
        ]
    }
}

fn agent_terminal_prefix_hints(fullscreen: bool) -> [super::KeyHint; 6] {
    [
        super::KeyHint {
            keys: "f",
            desc: "focus",
        },
        super::KeyHint {
            keys: "h",
            desc: "hide",
        },
        super::KeyHint {
            keys: "z",
            desc: if fullscreen { "split" } else { "full" },
        },
        super::KeyHint {
            keys: "a",
            desc: "switch",
        },
        super::KeyHint {
            keys: "r",
            desc: "repo",
        },
        super::KeyHint {
            keys: "l",
            desc: "list",
        },
    ]
}

pub(super) fn agent_terminal_footer_line(
    width: u16,
    focused: bool,
    fullscreen: bool,
    visible_prefix_pending: bool,
) -> Line<'static> {
    use crate::ui::theme;
    use ratatui::style::{Modifier, Style};

    let groups = if visible_prefix_pending {
        let mut groups = vec![vec![
            Span::styled(
                "Ctrl-] ",
                Style::default()
                    .fg(theme::cyan())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Panel  ", Style::default().fg(theme::cyan())),
        ]];
        groups.extend(crate::ui::hint_groups_from_hints(
            &agent_terminal_prefix_hints(fullscreen),
            4,
        ));
        groups
    } else {
        crate::ui::hint_groups_from_hints(&agent_terminal_root_hints(width, focused), 4)
    };
    crate::ui::help_line(groups)
}

enum TerminalOutput {
    Vt(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    ChildExited,
    StreamClosed,
}

enum TerminalTransport {
    Pty {
        master: Box<dyn MasterPty + Send>,
        child: Option<Box<dyn Child + Send + Sync>>,
    },
    Rex {
        control: std::sync::Arc<rui_core::rex_client::RexLiveControl>,
        session_id: String,
        block_id: String,
        stream_closer: rui_core::rex_client::RexStreamCloser,
    },
}

pub(super) struct AgentTerminal {
    pub(super) title: String,
    terminal: Terminal<'static, 'static>,
    renderer: TerminalRenderer,
    encoder: TerminalInputEncoder,
    transport: TerminalTransport,
    input: SyncSender<Vec<u8>>,
    output: Receiver<std::io::Result<TerminalOutput>>,
    output_notify: Arc<Notify>,
    error: Rc<RefCell<Option<String>>>,
    program_status: Rc<RefCell<ProgramStatusStore>>,
    status_changed: Rc<Cell<bool>>,
    focused_flag: Rc<Cell<bool>>,
    render_held: Rc<Cell<bool>>,
    render_hold_started: Rc<Cell<Option<Instant>>>,
    render_hold_released: Rc<Cell<bool>>,
    size: (u16, u16),
    focused: bool,
    visible: bool,
    fullscreen: bool,
    prefix_pending: bool,
    prefix_show_at: Option<Instant>,
    area: Rect,
}

impl AgentTerminal {
    fn clear_prefix(&mut self) {
        self.prefix_pending = false;
        self.prefix_show_at = None;
    }

    fn visible_prefix_pending_at(&self, now: Instant) -> bool {
        if !self.prefix_pending {
            return false;
        }
        match self.prefix_show_at {
            None => true,
            Some(show_at) => now >= show_at,
        }
    }

    fn visible_prefix_pending(&self) -> bool {
        self.visible_prefix_pending_at(Instant::now())
    }
    pub(super) fn reload_theme(&mut self) {
        super::agent_terminal_theme::load(&mut self.terminal);
        if let TerminalTransport::Rex {
            control,
            session_id,
            block_id,
            ..
        } = &self.transport
        {
            let _ = control.block_method(
                session_id,
                block_id,
                "com.superlogical.terminal.set_theme",
                Some(super::agent_terminal_theme::rex_set_theme_args()),
            );
        }
        notify_color_scheme_if_subscribed(&self.terminal, &self.input);
    }

    pub(super) fn inherit_display(&mut self, current: &Self) {
        self.fullscreen = current.fullscreen;
    }

    pub(super) fn show_and_focus(&mut self) {
        self.visible = true;
        self.set_focused(true);
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.focused_flag.set(focused);
        if focused && self.program_status.borrow_mut().acknowledge_seen() {
            self.status_changed.set(true);
        }
    }

    pub(super) fn program_status_snapshot(
        &self,
    ) -> (Vec<ReceivedProgramStatus>, Vec<(String, Option<String>)>) {
        let store = self.program_status.borrow();
        let records: Vec<ReceivedProgramStatus> = store.records().cloned().collect();
        let apps: Vec<(String, Option<String>)> = records
            .iter()
            .map(|record| {
                (
                    record.id.clone(),
                    store.effective_app(&record.id).map(str::to_string),
                )
            })
            .collect();
        (records, apps)
    }

    #[cfg(test)]
    pub(super) fn inject_vt_for_test(&mut self, bytes: &[u8]) {
        self.terminal.vt_write(bytes);
    }

    #[cfg(test)]
    fn child_pid(&self) -> Option<u32> {
        match &self.transport {
            TerminalTransport::Pty { child, .. } => child.as_ref().and_then(|c| c.process_id()),
            TerminalTransport::Rex { .. } => None,
        }
    }

    pub(super) fn start_from_spec(
        spec: super::background_agent::EmbeddedAttachSpec,
        title: String,
        cols: u16,
        rows: u16,
        output_notify: Arc<Notify>,
    ) -> Result<Self> {
        match spec {
            super::background_agent::EmbeddedAttachSpec::Pty(command) => {
                Self::start_with_notify(command, title, cols, rows, output_notify)
            }
            super::background_agent::EmbeddedAttachSpec::RexBlock {
                endpoint,
                session_id,
                block_id,
            } => Self::start_rex_with_notify(
                endpoint,
                session_id,
                block_id,
                title,
                cols,
                rows,
                output_notify,
            ),
        }
    }

    #[cfg(test)]
    pub(super) fn start(
        command: CommandBuilder,
        title: String,
        cols: u16,
        rows: u16,
    ) -> Result<Self> {
        Self::start_with_notify(command, title, cols, rows, Arc::new(Notify::new()))
    }

    pub(super) fn start_with_notify(
        mut command: CommandBuilder,
        title: String,
        cols: u16,
        rows: u16,
        output_notify: Arc<Notify>,
    ) -> Result<Self> {
        command.env(
            "COLORFGBG",
            if crate::ui::theme::is_light() {
                "0;15"
            } else {
                "15;0"
            },
        );
        let cols = cols.max(1);
        let rows = rows.max(1);
        let pair = NativePtySystem::default().openpty(pty_size(cols, rows))?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let (input, writes) = mpsc::sync_channel::<Vec<u8>>(256);
        let (outputs, output) = mpsc::sync_channel(PTY_OUTPUT_CHANNEL_CAPACITY);
        let error = Rc::new(RefCell::new(None));
        let program_status = Rc::new(RefCell::new(ProgramStatusStore::default()));
        let status_changed = Rc::new(Cell::new(false));
        let focused_flag = Rc::new(Cell::new(true));
        let render_held = Rc::new(Cell::new(false));
        let render_hold_started = Rc::new(Cell::new(None));
        let render_hold_released = Rc::new(Cell::new(false));
        let mut terminal = Terminal::new(cols, rows)?;
        configure_embedded_terminal(
            &mut terminal,
            input.clone(),
            error.clone(),
            program_status.clone(),
            status_changed.clone(),
            focused_flag.clone(),
            render_held.clone(),
            render_hold_started.clone(),
            render_hold_released.clone(),
        )?;
        let child = pair
            .slave
            .spawn_command(command)
            .context("Could not start agent attach")?;
        drop(pair.slave);
        let writer_output = outputs.clone();
        let writer_notify = Arc::clone(&output_notify);
        std::thread::spawn(move || {
            while let Ok(bytes) = writes.recv() {
                if let Err(error) = writer.write_all(&bytes).and_then(|_| writer.flush()) {
                    let _ = writer_output.send(Err(error));
                    writer_notify.notify_one();
                    break;
                }
            }
        });
        let reader_notify = Arc::clone(&output_notify);
        std::thread::spawn(move || {
            let mut bytes = [0; PTY_READ_BUFFER_SIZE];
            loop {
                match reader.read(&mut bytes) {
                    Ok(0) => {
                        reader_notify.notify_one();
                        break;
                    }
                    Ok(count) => {
                        if outputs
                            .send(Ok(TerminalOutput::Vt(bytes[..count].to_vec())))
                            .is_err()
                        {
                            break;
                        }
                        reader_notify.notify_one();
                    }
                    Err(error) => {
                        let _ = outputs.send(Err(error));
                        reader_notify.notify_one();
                        break;
                    }
                }
            }
        });
        Ok(Self {
            title,
            terminal,
            renderer: TerminalRenderer::new()?,
            encoder: TerminalInputEncoder::new()?,
            transport: TerminalTransport::Pty {
                master: pair.master,
                child: Some(child),
            },
            input,
            output,
            output_notify,
            error,
            program_status,
            status_changed,
            focused_flag,
            render_held,
            render_hold_started,
            render_hold_released,
            size: (cols, rows),
            focused: true,
            visible: true,
            fullscreen: false,
            prefix_pending: false,
            prefix_show_at: None,
            area: Rect::default(),
        })
    }

    #[cfg(test)]
    pub(super) fn start_rex(
        endpoint: rui_core::rex_client::RexEndpoint,
        session_id: String,
        block_id: String,
        title: String,
        cols: u16,
        rows: u16,
    ) -> Result<Self> {
        Self::start_rex_with_notify(
            endpoint,
            session_id,
            block_id,
            title,
            cols,
            rows,
            Arc::new(Notify::new()),
        )
    }

    pub(super) fn start_rex_with_notify(
        endpoint: rui_core::rex_client::RexEndpoint,
        session_id: String,
        block_id: String,
        title: String,
        cols: u16,
        rows: u16,
        output_notify: Arc<Notify>,
    ) -> Result<Self> {
        use rui_core::rex_client::{
            RexLiveControl, RexStreamEvent, RexStreamSplitter, RexTerminalDataStream,
            TERMINAL_DATA_SUBPROTOCOL,
        };
        use serde_json::json;

        let cols = cols.max(1);
        let rows = rows.max(1);
        let control = std::sync::Arc::new(RexLiveControl::connect(&endpoint)?);
        control.call("session.attach", Some(json!({"session_id": session_id})))?;
        let _ = control.call(
            "session.own_block",
            Some(json!({
                "session_id": session_id,
                "block_ids": [block_id],
                "mode": "take",
            })),
        );
        let _ = control.block_method(
            &session_id,
            &block_id,
            "com.superlogical.terminal.resize",
            Some(json!({"columns": cols, "rows": rows})),
        );
        let _ = control.block_method(
            &session_id,
            &block_id,
            "com.superlogical.terminal.set_theme",
            Some(super::agent_terminal_theme::rex_set_theme_args()),
        );
        let ticket_reply = control.call(
            "data.connect",
            Some(json!({
                "session_id": session_id,
                "block_id": block_id,
                "data_ref_id": "terminal",
                "subprotocol": TERMINAL_DATA_SUBPROTOCOL,
            })),
        )?;
        let ticket = ticket_reply
            .get("ticket")
            .and_then(serde_json::Value::as_str)
            .context("Rex data.connect did not return a ticket")?;
        let mut data_stream = RexTerminalDataStream::connect(&endpoint, ticket)?;
        let channel_nonce = data_stream.welcome.channel_nonce;
        let stream_closer = data_stream.close_handle();

        let mut terminal = {
            let decoder = libghostty_vt::snapshot::Decoder::new(&mut data_stream)
                .context("Could not initialize Ghostty snapshot decoder")?;
            decoder
                .decode()
                .context("Could not decode Rex terminal snapshot")?
        };
        let actual_cols = terminal.cols().unwrap_or(cols).max(1);
        let actual_rows = terminal.rows().unwrap_or(rows).max(1);

        let (input, writes) = mpsc::sync_channel::<Vec<u8>>(256);
        let (outputs, output) = mpsc::sync_channel(PTY_OUTPUT_CHANNEL_CAPACITY);
        let error = Rc::new(RefCell::new(None));
        let program_status = Rc::new(RefCell::new(ProgramStatusStore::default()));
        let status_changed = Rc::new(Cell::new(false));
        let focused_flag = Rc::new(Cell::new(true));
        let render_held = Rc::new(Cell::new(false));
        let render_hold_started = Rc::new(Cell::new(None));
        let render_hold_released = Rc::new(Cell::new(false));

        configure_embedded_terminal(
            &mut terminal,
            input.clone(),
            error.clone(),
            program_status.clone(),
            status_changed.clone(),
            focused_flag.clone(),
            render_held.clone(),
            render_hold_started.clone(),
            render_hold_released.clone(),
        )?;

        // Seed current OSC 7501 records so the title badge is accurate immediately.
        if let Ok(reply) = control.block_method(
            &session_id,
            &block_id,
            "com.superlogical.terminal.program_status",
            None,
        ) {
            seed_program_status_from_rex(&mut program_status.borrow_mut(), &reply);
        }

        let writer_control = std::sync::Arc::clone(&control);
        let writer_session = session_id.clone();
        let writer_block = block_id.clone();
        let writer_output = outputs.clone();
        let writer_notify = Arc::clone(&output_notify);
        std::thread::spawn(move || {
            while let Ok(bytes) = writes.recv() {
                if bytes.is_empty() {
                    continue;
                }
                let text = String::from_utf8_lossy(&bytes).into_owned();
                if let Err(err) = writer_control.block_method(
                    &writer_session,
                    &writer_block,
                    "com.superlogical.terminal.write",
                    Some(json!({"data": text})),
                ) {
                    let _ = writer_output.send(Err(std::io::Error::other(err.to_string())));
                    writer_notify.notify_one();
                    break;
                }
            }
        });

        let reader_notify = Arc::clone(&output_notify);
        std::thread::spawn(move || {
            let mut splitter = RexStreamSplitter::new(channel_nonce);
            loop {
                match data_stream.read_chunk() {
                    Ok(Some(bytes)) => {
                        let mut sent_any = false;
                        for event in splitter.push(&bytes) {
                            let mapped = match event {
                                RexStreamEvent::Vt(vt) => TerminalOutput::Vt(vt),
                                RexStreamEvent::Resize { cols, rows } => {
                                    TerminalOutput::Resize { cols, rows }
                                }
                                RexStreamEvent::ChildExited { .. } => TerminalOutput::ChildExited,
                            };
                            if outputs.send(Ok(mapped)).is_err() {
                                return;
                            }
                            sent_any = true;
                        }
                        if sent_any {
                            reader_notify.notify_one();
                        }
                    }
                    Ok(None) => {
                        let _ = outputs.send(Ok(TerminalOutput::StreamClosed));
                        reader_notify.notify_one();
                        break;
                    }
                    Err(err) => {
                        let _ = outputs.send(Err(std::io::Error::other(err.to_string())));
                        reader_notify.notify_one();
                        break;
                    }
                }
            }
        });

        Ok(Self {
            title,
            terminal,
            renderer: TerminalRenderer::new()?,
            encoder: TerminalInputEncoder::new()?,
            transport: TerminalTransport::Rex {
                control,
                session_id,
                block_id,
                stream_closer,
            },
            input,
            output,
            output_notify,
            error,
            program_status,
            status_changed,
            focused_flag,
            render_held,
            render_hold_started,
            render_hold_released,
            size: (actual_cols, actual_rows),
            focused: true,
            visible: true,
            fullscreen: false,
            prefix_pending: false,
            prefix_show_at: None,
            area: Rect::default(),
        })
    }

    pub(super) fn poll(&mut self) -> Result<(bool, bool)> {
        if let Some(error) = self.error.borrow_mut().take() {
            bail!(error);
        }
        let mut changed = false;
        let mut closed = false;
        let mut read_error = None;
        let mut chunks = 0usize;
        let mut total_bytes = 0usize;
        while chunks < MAX_POLL_CHUNKS && total_bytes < MAX_POLL_BYTES {
            match self.output.try_recv() {
                Ok(Ok(TerminalOutput::Vt(bytes))) => {
                    total_bytes += bytes.len();
                    chunks += 1;
                    self.terminal.vt_write(&bytes);
                    changed = true;
                }
                Ok(Ok(TerminalOutput::Resize { cols, rows })) => {
                    chunks += 1;
                    let size = (cols.max(1), rows.max(1));
                    if self.size != size {
                        let _ = self.terminal.resize(size.0, size.1, 0, 0);
                        self.size = size;
                        changed = true;
                    }
                }
                Ok(Ok(TerminalOutput::ChildExited)) => {
                    chunks += 1;
                    changed = true;
                }
                Ok(Ok(TerminalOutput::StreamClosed)) => {
                    closed = true;
                    changed = true;
                    break;
                }
                Ok(Err(error)) => {
                    read_error = Some(error);
                    break;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        if chunks >= MAX_POLL_CHUNKS || total_bytes >= MAX_POLL_BYTES {
            self.output_notify.notify_one();
        }
        if self.status_changed.replace(false) {
            changed = true;
        }
        if closed {
            return Ok((true, true));
        }
        if let TerminalTransport::Pty {
            child: Some(child), ..
        } = &mut self.transport
            && let Some(status) = child.try_wait()?
        {
            if !status.success() {
                bail!("Agent attach exited with {status}");
            }
            return Ok((true, true));
        }
        if let Some(error) = read_error {
            return Err(error.into());
        }
        Ok((changed, false))
    }

    fn render_hold_deadline(&mut self, now: Instant) -> Option<Instant> {
        if !self.render_held.get() {
            self.render_hold_released.set(false);
            return None;
        }
        let started = self.render_hold_started.get().unwrap_or(now);
        let deadline = started + SYNC_OUTPUT_HOLD_TIMEOUT;
        if now >= deadline {
            let _ = self.terminal.set_mode(Mode::SYNC_OUTPUT, false);
            self.render_held.set(false);
            self.render_hold_started.set(None);
            self.render_hold_released.set(false);
            return None;
        }
        if self.render_hold_released.replace(false) {
            return None;
        }
        Some(deadline)
    }

    fn write(&mut self, bytes: Vec<u8>) -> Result<bool> {
        let scrolled = !self.terminal.viewport_active().unwrap_or(true);
        if scrolled {
            self.terminal
                .scroll_viewport(libghostty_vt::terminal::ScrollViewport::Bottom);
        }
        if !bytes.is_empty() {
            self.input
                .try_send(bytes)
                .context("Could not send input to agent terminal")?;
        }
        Ok(scrolled)
    }

    fn key(&mut self, key: KeyEvent) -> Result<bool> {
        if key.modifiers == KeyModifiers::SHIFT {
            let page = self.size.1.saturating_sub(1).max(1) as isize;
            let scroll = match key.code {
                KeyCode::PageUp => Some(libghostty_vt::terminal::ScrollViewport::Delta(-page)),
                KeyCode::PageDown => Some(libghostty_vt::terminal::ScrollViewport::Delta(page)),
                KeyCode::Home => Some(libghostty_vt::terminal::ScrollViewport::Top),
                KeyCode::End => Some(libghostty_vt::terminal::ScrollViewport::Bottom),
                _ => None,
            };
            if let Some(scroll) = scroll {
                self.terminal.scroll_viewport(scroll);
                return Ok(true);
            }
        }
        let encoded = self.encoder.encode_key(&self.terminal, key)?;
        self.write(encoded)
    }

    fn scroll(&mut self, mouse: crossterm::event::MouseEvent, delta: isize) -> Result<bool> {
        if !mouse.modifiers.contains(KeyModifiers::SHIFT) && self.terminal.is_mouse_tracking()? {
            let inner = inner_area(self.area);
            if inner.contains(ratatui::layout::Position::new(mouse.column, mouse.row)) {
                let encoded = self
                    .encoder
                    .encode_mouse_scroll(&self.terminal, mouse, inner)?;
                return self.write(encoded);
            }
            Ok(false)
        } else {
            self.terminal
                .scroll_viewport(libghostty_vt::terminal::ScrollViewport::Delta(delta));
            Ok(true)
        }
    }

    fn paste(&mut self, text: &str) -> Result<bool> {
        self.write(encode_paste(&self.terminal, text)?)
    }

    pub(super) fn send_prompt(&mut self, prompt: &str) -> Result<()> {
        let prompt = prompt.trim_end_matches(['\r', '\n']);
        if prompt.trim().is_empty() {
            bail!("Prompt cannot be empty");
        }
        let paste_bytes = encode_paste(&self.terminal, prompt)?;
        let enter_bytes = self.encoder.encode_key(
            &self.terminal,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        )?;
        self.write(paste_bytes)?;
        self.write(enter_bytes)?;
        Ok(())
    }

    fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        let size = (cols.max(1), rows.max(1));
        if self.size != size {
            match &self.transport {
                TerminalTransport::Pty { master, .. } => {
                    master.resize(pty_size(size.0, size.1))?;
                }
                TerminalTransport::Rex {
                    control,
                    session_id,
                    block_id,
                    ..
                } => {
                    let control = std::sync::Arc::clone(control);
                    let session_id = session_id.clone();
                    let block_id = block_id.clone();
                    std::thread::spawn(move || {
                        let _ = control.block_method(
                            &session_id,
                            &block_id,
                            "com.superlogical.terminal.resize",
                            Some(serde_json::json!({
                                "columns": size.0,
                                "rows": size.1,
                            })),
                        );
                    });
                }
            }
            self.terminal.resize(size.0, size.1, 0, 0)?;
            self.size = size;
        }
        Ok(())
    }

    fn draw(&mut self, area: Rect, buffer: &mut Buffer) -> Result<Option<(u16, u16)>> {
        self.resize(area.width, area.height)?;
        self.renderer.render(&self.terminal, area, buffer)
    }

    /// Resolve a clickable web URL at screen coordinate `(column, row)` inside
    /// the embedded terminal: checks explicit OSC 8 hyperlinks first, then
    /// extracts plain URL-like tokens across soft-wrapped logical lines.
    pub(super) fn url_at_position(&self, column: u16, row: u16) -> Option<String> {
        let inner = inner_area(self.area);
        if !inner.contains(ratatui::layout::Position::new(column, row)) {
            return None;
        }
        let vx = column - inner.x;
        let vy = u32::from(row - inner.y);
        terminal_url_at_viewport(&self.terminal, vx, vy)
    }
}

fn terminal_url_at_viewport(terminal: &Terminal<'_, '_>, vx: u16, vy: u32) -> Option<String> {
    use libghostty_vt::{
        screen::CellWide,
        terminal::{Point, PointCoordinate, PointSpace},
    };

    let grid_ref = terminal
        .grid_ref(Point::Viewport(PointCoordinate { x: vx, y: vy }))
        .ok()?;

    // 1. Explicit OSC 8 hyperlink on the clicked cell (or the head cell if the
    //    click landed on the trailing half of a wide character).
    if let Some(url) = read_grid_ref_hyperlink(&grid_ref) {
        return Some(url);
    }
    if vx > 0
        && grid_ref
            .cell()
            .ok()
            .and_then(|c| c.wide().ok())
            .is_some_and(|w| w == CellWide::SpacerTail)
        && let Ok(prev_ref) =
            terminal.grid_ref(Point::Viewport(PointCoordinate { x: vx - 1, y: vy }))
        && let Some(url) = read_grid_ref_hyperlink(&prev_ref)
    {
        return Some(url);
    }

    // 2. Reconstruct the full soft-wrapped logical line containing the click
    //    in Screen coordinates (works both on the live screen and in scrollback).
    let screen_pos = terminal
        .point_from_grid_ref(&grid_ref, PointSpace::Screen)
        .ok()??;
    let cols = terminal.cols().ok()?;
    let rows = terminal.rows().ok()?;
    if cols == 0 {
        return None;
    }

    let grid_ref_at = |x: u16, y: u32| {
        let row_vy = i64::from(vy) + (i64::from(y) - i64::from(screen_pos.y));
        if (0..i64::from(rows)).contains(&row_vy) {
            terminal.grid_ref(Point::Viewport(PointCoordinate {
                x,
                y: row_vy as u32,
            }))
        } else {
            terminal.grid_ref(Point::Screen(PointCoordinate { x, y }))
        }
    };

    const MAX_WRAP_SPAN: u32 = 16;
    let mut start_y = screen_pos.y;
    while start_y > 0 && screen_pos.y.saturating_sub(start_y) < MAX_WRAP_SPAN {
        let Ok(row_ref) = grid_ref_at(0, start_y) else {
            break;
        };
        if row_ref
            .row()
            .ok()
            .and_then(|r| r.is_wrap_continuation().ok())
            .unwrap_or(false)
        {
            start_y -= 1;
        } else {
            break;
        }
    }

    let mut end_y = screen_pos.y;
    while end_y.saturating_sub(screen_pos.y) < MAX_WRAP_SPAN {
        let Ok(row_ref) = grid_ref_at(0, end_y) else {
            break;
        };
        if row_ref
            .row()
            .ok()
            .and_then(|r| r.is_wrapped().ok())
            .unwrap_or(false)
            && grid_ref_at(0, end_y + 1).is_ok()
        {
            end_y += 1;
        } else {
            break;
        }
    }

    let mut logical_line = String::new();
    let mut clicked_offset = None;
    let mut grapheme_buf = [char::default(); 16];

    for y in start_y..=end_y {
        let row_start_len = logical_line.len();
        let mut last_non_empty_len = row_start_len;

        for x in 0..cols {
            let Ok(cell_ref) = grid_ref_at(x, y) else {
                break;
            };
            let Ok(cell) = cell_ref.cell() else {
                break;
            };
            let wide = cell.wide().unwrap_or(CellWide::Narrow);
            if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                continue;
            }

            let char_start = logical_line.len();
            if y == screen_pos.y
                && (x == screen_pos.x || (wide == CellWide::Wide && x + 1 == screen_pos.x))
            {
                clicked_offset = Some(char_start);
            }

            match cell_ref.graphemes(&mut grapheme_buf) {
                Ok(0) => logical_line.push(' '),
                Ok(len) => {
                    for ch in &grapheme_buf[..len] {
                        logical_line.push(*ch);
                    }
                    last_non_empty_len = logical_line.len();
                }
                Err(libghostty_vt::Error::OutOfSpace { required }) => {
                    let mut big = vec![char::default(); required];
                    if let Ok(len) = cell_ref.graphemes(&mut big) {
                        for ch in &big[..len] {
                            logical_line.push(*ch);
                        }
                        if len > 0 {
                            last_non_empty_len = logical_line.len();
                        } else {
                            logical_line.push(' ');
                        }
                    } else {
                        logical_line.push(' ');
                    }
                }
                Err(_) => logical_line.push(' '),
            }
        }

        if y == end_y {
            logical_line.truncate(last_non_empty_len);
        }
    }

    super::screen_links::extract_url_at_offset(&logical_line, clicked_offset?)
}

fn read_grid_ref_hyperlink(grid_ref: &libghostty_vt::screen::GridRef<'_>) -> Option<String> {
    if !grid_ref
        .cell()
        .ok()
        .and_then(|c| c.has_hyperlink().ok())
        .unwrap_or(false)
    {
        return None;
    }
    let mut buf = vec![0u8; 256];
    let len = match grid_ref.hyperlink_uri(&mut buf) {
        Ok(0) => return None,
        Ok(len) => len,
        Err(libghostty_vt::Error::OutOfSpace { required }) => {
            buf.resize(required, 0);
            grid_ref.hyperlink_uri(&mut buf).ok()?
        }
        Err(_) => return None,
    };
    let uri = std::str::from_utf8(&buf[..len]).ok()?.trim();
    super::app_support::is_web_url(uri).then(|| uri.to_string())
}

fn current_color_scheme() -> ColorScheme {
    if crate::ui::theme::is_light() {
        ColorScheme::Light
    } else {
        ColorScheme::Dark
    }
}

fn notify_color_scheme_if_subscribed(terminal: &Terminal<'_, '_>, input: &SyncSender<Vec<u8>>) {
    if !terminal.mode(Mode::COLOR_SCHEME_REPORT).unwrap_or(false) {
        return;
    }
    let mut buf = [0u8; 32];
    if let Ok(len) = current_color_scheme().encode_report(&mut buf) {
        let _ = input.try_send(buf[..len].to_vec());
    }
}

#[allow(clippy::too_many_arguments)]
fn configure_embedded_terminal(
    terminal: &mut Terminal<'static, 'static>,
    input: SyncSender<Vec<u8>>,
    error: Rc<RefCell<Option<String>>>,
    program_status: Rc<RefCell<ProgramStatusStore>>,
    status_changed: Rc<Cell<bool>>,
    focused_flag: Rc<Cell<bool>>,
    render_held: Rc<Cell<bool>>,
    render_hold_started: Rc<Cell<Option<Instant>>>,
    render_hold_released: Rc<Cell<bool>>,
) -> Result<()> {
    super::agent_terminal_theme::load(terminal);
    terminal.set_scrollback_max_bytes(Some(8 * 1024 * 1024))?;
    terminal.set_scrollback_max_lines(Some(10_000))?;
    let color_scheme_input = input.clone();
    terminal.on_pty_write(move |_, bytes| {
        if let Err(e) = input.try_send(bytes.to_vec()) {
            *error.borrow_mut() = Some(format!("Could not reply to agent terminal: {e}"));
        }
    })?;
    terminal.on_color_scheme(|_| Some(current_color_scheme()))?;
    terminal.on_render_hold(move |_, held| {
        render_held.set(held);
        if held {
            render_hold_started.set(Some(Instant::now()));
        } else {
            render_hold_started.set(None);
            render_hold_released.set(true);
        }
    })?;
    forward_clipboard_writes(terminal, super::copy_to_clipboard)?;
    attach_program_status_callbacks(terminal, program_status, status_changed, focused_flag)?;
    notify_color_scheme_if_subscribed(terminal, &color_scheme_input);
    Ok(())
}

fn seed_program_status_from_rex(store: &mut ProgramStatusStore, reply: &serde_json::Value) {
    let Some(records) = reply.get("records").and_then(serde_json::Value::as_array) else {
        return;
    };
    for record in records {
        let Some(state_str) = record.get("state").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let state = match state_str {
            "idle" => ProgramState::Idle,
            "working" => ProgramState::Working,
            "done" => ProgramState::Done,
            "blocked" => ProgramState::Blocked,
            "error" => ProgramState::Error,
            _ => continue,
        };
        let kind = match record.get("kind").and_then(serde_json::Value::as_str) {
            Some("permission") => Some(BlockedKind::Permission),
            Some("question") => Some(BlockedKind::Question),
            Some("auth") => Some(BlockedKind::Auth),
            _ => None,
        };
        let id = record
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let progress = record
            .get("progress")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u8::try_from(v).ok());
        let app = record
            .get("app")
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                record
                    .get("effective_app")
                    .and_then(serde_json::Value::as_str)
            });
        let title = record.get("title").and_then(serde_json::Value::as_str);
        let msg = record.get("msg").and_then(serde_json::Value::as_str);
        store.apply_report(id, state, kind, progress, app, title, msg);
    }
}

/// Connects OSC 7501 program status reports and OSC 133 semantic prompts so
/// the embedded terminal answers `OSC 7501 ; ?` queries and tracks child status.
fn attach_program_status_callbacks(
    terminal: &mut Terminal<'static, 'static>,
    store: Rc<RefCell<ProgramStatusStore>>,
    changed: Rc<Cell<bool>>,
    focused: Rc<Cell<bool>>,
) -> Result<()> {
    terminal.on_program_status({
        let store = store.clone();
        let changed = changed.clone();
        move |_, report| {
            let Ok(raw_state) = report.state() else {
                return;
            };
            let id = String::from_utf8_lossy(report.id());
            let mut store = store.borrow_mut();
            let updated = if raw_state == ProgramStatusState::Clear {
                store.apply_clear(&id)
            } else {
                let state = match raw_state {
                    ProgramStatusState::Idle => ProgramState::Idle,
                    ProgramStatusState::Working => ProgramState::Working,
                    ProgramStatusState::Done => ProgramState::Done,
                    ProgramStatusState::Blocked => ProgramState::Blocked,
                    ProgramStatusState::Error => ProgramState::Error,
                    _ => return,
                };
                let kind = match report.kind() {
                    Ok(ProgramStatusKind::Permission) => Some(BlockedKind::Permission),
                    Ok(ProgramStatusKind::Question) => Some(BlockedKind::Question),
                    Ok(ProgramStatusKind::Auth) => Some(BlockedKind::Auth),
                    _ => None,
                };
                let app = std::str::from_utf8(report.app())
                    .ok()
                    .filter(|s| !s.is_empty());
                let title = std::str::from_utf8(report.title())
                    .ok()
                    .filter(|s| !s.is_empty());
                let msg = std::str::from_utf8(report.message())
                    .ok()
                    .filter(|s| !s.is_empty());
                store.apply_report(&id, state, kind, report.progress(), app, title, msg)
            };
            if updated {
                changed.set(true);
            }
        }
    })?;
    terminal.on_semantic_prompt(move |_, event| {
        if let Ok(SemanticPromptKind::PromptStart) = event.kind()
            && store.borrow_mut().on_prompt_start(focused.get())
        {
            changed.set(true);
        }
    })?;
    Ok(())
}

fn truncate_display_width(text: &str, max_width: usize) -> String {
    if UnicodeWidthStr::width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut width = 0usize;
    for ch in text.chars() {
        let ch_width = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + ch_width + 1 > max_width {
            break;
        }
        out.push(ch);
        width += ch_width;
    }
    out.push('…');
    out
}

fn status_badge_label(status: &ReceivedProgramStatus) -> (String, ratatui::style::Style) {
    use crate::ui::theme;
    match status.state {
        ProgramState::Blocked => {
            let label = match status.kind {
                Some(BlockedKind::Permission) => "blocked: permission",
                Some(BlockedKind::Question) => "blocked: question",
                Some(BlockedKind::Auth) => "blocked: auth",
                None => "blocked",
            };
            (label.to_string(), theme::emphasis(theme::red()))
        }
        ProgramState::Error => ("error".to_string(), theme::emphasis(theme::red())),
        ProgramState::Working => {
            let label = match status.progress {
                Some(pct) => format!("working {pct}%"),
                None => "working".to_string(),
            };
            (label, theme::emphasis(theme::yellow()))
        }
        ProgramState::Done => ("done".to_string(), theme::emphasis(theme::green())),
        ProgramState::Idle => ("idle".to_string(), theme::muted()),
    }
}

fn agent_terminal_title_line(
    title: &str,
    status: Option<&ReceivedProgramStatus>,
    panel_width: u16,
) -> Line<'static> {
    use crate::ui::theme;
    let Some(status) = status else {
        return Line::from(format!(" {title} "));
    };
    let detail = status.msg.as_deref().or(status.title.as_deref());
    if status.state == ProgramState::Idle && detail.is_none() {
        return Line::from(format!(" {title} "));
    }

    let (badge, badge_style) = status_badge_label(status);
    // Reserve 2 cells for block corners.
    let budget = usize::from(panel_width.saturating_sub(2));
    let prefix = format!(" {title}");
    let sep = theme::VERTICAL_SEPARATOR;
    let base_with_badge_width = UnicodeWidthStr::width(prefix.as_str())
        + UnicodeWidthStr::width(sep)
        + UnicodeWidthStr::width(badge.as_str())
        + 1;

    if budget < base_with_badge_width {
        return Line::from(format!(" {title} "));
    }

    let mut spans = vec![
        Span::raw(prefix),
        Span::styled(sep, theme::separator()),
        Span::styled(badge, badge_style),
    ];

    if let Some(detail) = detail {
        let detail_prefix = " · ";
        let remaining =
            budget.saturating_sub(base_with_badge_width + UnicodeWidthStr::width(detail_prefix));
        if remaining >= 4 {
            spans.push(Span::styled(detail_prefix, theme::muted()));
            spans.push(Span::styled(
                truncate_display_width(detail, remaining),
                theme::body(),
            ));
        }
    }
    spans.push(Span::raw(" "));
    Line::from(spans)
}

/// The embedded terminal swallows OSC 52, so re-send the agent's copies to the outer clipboard.
fn forward_clipboard_writes(
    terminal: &mut Terminal<'static, 'static>,
    copy: impl Fn(&str) -> bool + 'static,
) -> Result<()> {
    terminal.on_clipboard_write(move |_, write| {
        if write.location() != ClipboardLocation::Standard {
            write.reply(Err(ClipboardWriteError::Unsupported), false);
            return;
        }
        let text = write
            .contents()
            .find_map(|content| std::str::from_utf8(content.data).ok());
        let result = match text {
            Some(text) if copy(text) => Ok(()),
            Some(_) => Err(ClipboardWriteError::IoError),
            None => Err(ClipboardWriteError::InvalidData),
        };
        write.reply(result, false);
    })?;
    Ok(())
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols,
        rows,
        pixel_width: 0,
        pixel_height: 0,
    }
}

impl Drop for AgentTerminal {
    fn drop(&mut self) {
        match &mut self.transport {
            TerminalTransport::Pty { child, .. } => {
                if let Some(mut child) = child.take() {
                    let _ = child.kill();
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
            }
            TerminalTransport::Rex {
                control,
                session_id,
                block_id,
                stream_closer,
            } => {
                stream_closer.close();
                let control = std::sync::Arc::clone(control);
                let session_id = session_id.clone();
                let block_id = block_id.clone();
                std::thread::spawn(move || {
                    let _ = control.call(
                        "session.disown_block",
                        Some(serde_json::json!({
                            "session_id": session_id,
                            "block_ids": [block_id],
                        })),
                    );
                    control.close();
                });
            }
        }
    }
}

impl super::App {
    pub(crate) fn agent_terminal_open(&self) -> bool {
        self.agent_terminal
            .borrow()
            .as_ref()
            .is_some_and(|agent| agent.visible)
    }

    pub(super) fn visible_agent_identity(&self) -> Option<String> {
        self.agent_terminal
            .borrow()
            .as_ref()
            .filter(|agent| agent.visible)
            .map(|agent| agent.title.clone())
    }

    pub(super) fn attached_agent_identity(&self) -> Option<String> {
        self.agent_terminal
            .borrow()
            .as_ref()
            .map(|agent| agent.title.clone())
    }

    pub(super) fn try_send_prompt_to_attached_pty(
        &mut self,
        identity: &str,
        prompt: &str,
    ) -> Option<Result<()>> {
        let mut terminal = self.agent_terminal.borrow_mut();
        let agent = terminal.as_mut()?;
        if agent.title != identity || !matches!(agent.transport, TerminalTransport::Pty { .. }) {
            return None;
        }
        Some(agent.send_prompt(prompt))
    }

    pub(super) fn agent_terminal_which_key_deadline(&self) -> Option<Instant> {
        self.agent_terminal
            .borrow()
            .as_ref()
            .filter(|agent| agent.visible && agent.prefix_pending)
            .and_then(|agent| agent.prefix_show_at)
    }

    pub(super) fn reveal_agent_terminal_prefix_now(&mut self) {
        if let Some(agent) = self.agent_terminal.borrow_mut().as_mut() {
            agent.prefix_show_at = None;
        }
    }

    pub(super) fn reveal_agent_terminal_prefix_if_due(&mut self, now: Instant) -> bool {
        let mut terminal = self.agent_terminal.borrow_mut();
        let Some(agent) = terminal.as_mut() else {
            return false;
        };
        let Some(show_at) = agent.prefix_show_at else {
            return false;
        };
        if !agent.visible || !agent.prefix_pending {
            agent.prefix_show_at = None;
            return false;
        }
        if now >= show_at {
            agent.prefix_show_at = None;
            true
        } else {
            false
        }
    }

    pub(super) fn hide_agent_terminal_showing(&mut self, identity: &str) -> bool {
        let mut terminal = self.agent_terminal.borrow_mut();
        let Some(agent) = terminal
            .as_mut()
            .filter(|agent| agent.visible && agent.title == identity)
        else {
            return false;
        };
        agent.visible = false;
        agent.clear_prefix();
        agent.set_focused(false);
        true
    }

    pub(crate) fn content_area(&self, area: Rect) -> Rect {
        if !is_narrow_agent_area(area)
            && self.agent_terminal_open()
            && !self.agent_terminal_fullscreen()
        {
            Rect::new(area.x, area.y, panel_area(area).x - area.x, area.height)
        } else {
            area
        }
    }

    pub(crate) fn agent_terminal_fullscreen(&self) -> bool {
        self.agent_terminal
            .borrow()
            .as_ref()
            .is_some_and(|agent| agent.visible && agent.fullscreen)
    }

    pub(crate) fn agent_terminal_covers_frame(&self, width: u16) -> bool {
        self.agent_terminal.borrow().as_ref().is_some_and(|agent| {
            agent.visible
                && (agent.fullscreen || (width < NARROW_AGENT_PANEL_WIDTH && agent.focused))
        })
    }

    pub(crate) fn agent_terminal_focused(&self) -> bool {
        self.agent_terminal
            .borrow()
            .as_ref()
            .is_some_and(|agent| agent.visible && agent.focused)
    }

    #[cfg(test)]
    pub(super) fn handle_agent_terminal_key(&mut self, key: KeyEvent) -> bool {
        self.handle_agent_terminal_key_outcome(key) != AgentInputOutcome::Ignored
    }

    pub(super) fn handle_agent_terminal_key_outcome(&mut self, key: KeyEvent) -> AgentInputOutcome {
        if self.agent_terminal.borrow().is_none() {
            return AgentInputOutcome::Ignored;
        }
        let was_prefix = self
            .agent_terminal
            .borrow()
            .as_ref()
            .is_some_and(|agent| agent.visible && agent.prefix_pending);
        if was_prefix {
            if let Some(agent) = self.agent_terminal.borrow_mut().as_mut() {
                agent.clear_prefix();
            }
            return if self.handle_agent_panel_prefix_command(key) {
                AgentInputOutcome::Redraw
            } else {
                AgentInputOutcome::Ignored
            };
        }
        if prefix_key(key) {
            let show_at = self.which_key_show_at(Instant::now());
            let mut armed_prefix = false;
            if let Some(agent) = self.agent_terminal.borrow_mut().as_mut() {
                if !agent.visible {
                    agent.visible = true;
                    agent.clear_prefix();
                    agent.set_focused(true);
                } else {
                    agent.prefix_pending = true;
                    agent.prefix_show_at = show_at;
                    armed_prefix = true;
                }
            }
            if armed_prefix {
                self.clear_pending_prefix();
            }
            return AgentInputOutcome::Redraw;
        }
        if !self.agent_terminal_open() {
            return AgentInputOutcome::Ignored;
        }
        if matches!(key.code, KeyCode::Char('6' | '^')) && key.modifiers == KeyModifiers::CONTROL {
            self.toggle_agent_terminal_fullscreen();
            return AgentInputOutcome::Redraw;
        }
        if focus_toggle_key(key) {
            self.toggle_agent_terminal_focus();
            return AgentInputOutcome::Redraw;
        }
        if self.agent_terminal_focused() && focus_rui_key(key) {
            self.focus_rui_from_agent_terminal();
            return AgentInputOutcome::Redraw;
        }
        if !self.agent_terminal_focused() && focus_agent_key(key) {
            if let Some(agent) = self.agent_terminal.borrow_mut().as_mut() {
                agent.set_focused(true);
            }
            return AgentInputOutcome::Redraw;
        }
        if !self.agent_terminal_focused() {
            return AgentInputOutcome::Ignored;
        }
        let result = self
            .agent_terminal
            .borrow_mut()
            .as_mut()
            .map(|agent| agent.key(key));
        match result {
            Some(Ok(true)) => AgentInputOutcome::Redraw,
            Some(Ok(false)) => AgentInputOutcome::Forwarded,
            Some(Err(error)) => {
                self.close_agent_terminal_with_error(error);
                AgentInputOutcome::Redraw
            }
            None => AgentInputOutcome::Ignored,
        }
    }

    fn toggle_agent_terminal_focus(&mut self) {
        if let Some(agent) = self.agent_terminal.borrow_mut().as_mut() {
            let next_focused = !agent.focused;
            agent.set_focused(next_focused);
            if !next_focused {
                agent.fullscreen = false;
            }
        }
    }

    fn focus_rui_from_agent_terminal(&mut self) {
        if let Some(agent) = self.agent_terminal.borrow_mut().as_mut() {
            agent.set_focused(false);
            agent.fullscreen = false;
        }
    }

    fn hide_agent_terminal(&mut self) {
        if let Some(agent) = self.agent_terminal.borrow_mut().as_mut() {
            agent.visible = false;
            agent.clear_prefix();
            agent.set_focused(false);
        }
    }

    fn toggle_agent_terminal_fullscreen(&mut self) {
        if let Some(agent) = self.agent_terminal.borrow_mut().as_mut() {
            agent.fullscreen = !agent.fullscreen;
            if agent.fullscreen {
                agent.set_focused(true);
            }
        }
    }

    fn handle_agent_panel_prefix_command(&mut self, key: KeyEvent) -> bool {
        if prefix_key(key) {
            self.hide_agent_terminal();
            return true;
        }
        if focus_toggle_key(key) {
            self.toggle_agent_terminal_focus();
            return true;
        }
        match key.code {
            KeyCode::Char('f' | 'F') if key.modifiers.is_empty() => {
                self.toggle_agent_terminal_focus();
            }
            KeyCode::Char('h' | 'H' | 'q' | 'Q') if key.modifiers.is_empty() => {
                self.hide_agent_terminal();
            }
            KeyCode::Char('z' | 'Z') if key.modifiers.is_empty() => {
                self.toggle_agent_terminal_fullscreen();
            }
            KeyCode::Char('a' | 'A' | 's' | 'S') if key.modifiers.is_empty() => {
                self.open_agent_switcher();
            }
            KeyCode::Char('r' | 'R') if key.modifiers.is_empty() => {
                if self.blocking_operation().is_none() {
                    self.toggle_repo_agent();
                }
            }
            KeyCode::Char('l' | 'L') if key.modifiers.is_empty() => {
                self.focus_rui_from_agent_terminal();
                self.open_agent_list();
            }
            KeyCode::Char(']') if key.modifiers.is_empty() => {
                let result = self.agent_terminal.borrow_mut().as_mut().map(|agent| {
                    agent.key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL))
                });
                if let Some(Err(error)) = result {
                    self.close_agent_terminal_with_error(error);
                }
            }
            _ => {}
        }
        true
    }

    #[cfg(test)]
    pub(super) fn paste_agent_terminal(&mut self, text: &str) -> bool {
        self.paste_agent_terminal_outcome(text) != AgentInputOutcome::Ignored
    }

    pub(super) fn paste_agent_terminal_outcome(&mut self, text: &str) -> AgentInputOutcome {
        if self.agent_list.switcher.open {
            return AgentInputOutcome::Ignored;
        }
        if !self.agent_terminal_focused() {
            return AgentInputOutcome::Ignored;
        }
        let result = self
            .agent_terminal
            .borrow_mut()
            .as_mut()
            .map(|agent| agent.paste(text));
        match result {
            Some(Ok(true)) => AgentInputOutcome::Redraw,
            Some(Ok(false)) => AgentInputOutcome::Forwarded,
            Some(Err(error)) => {
                let message = format!("Could not paste into agent: {error:#}");
                self.agent_terminal.borrow_mut().take();
                self.agent_list.switcher.open = false;
                self.set_error_flash_message(message);
                AgentInputOutcome::Redraw
            }
            None => AgentInputOutcome::Ignored,
        }
    }

    pub(super) fn agent_terminal_render_hold_deadline(&self, now: Instant) -> Option<Instant> {
        self.agent_terminal
            .borrow_mut()
            .as_mut()
            .and_then(|agent| agent.render_hold_deadline(now))
    }

    pub(super) fn poll_agent_terminal(&mut self) -> bool {
        let result = self
            .agent_terminal
            .borrow_mut()
            .as_mut()
            .map(AgentTerminal::poll);
        match result {
            Some(Ok((changed, ended))) => {
                if ended {
                    self.agent_terminal.borrow_mut().take();
                    self.agent_list.switcher.open = false;
                }
                changed
            }
            Some(Err(error)) => {
                self.close_agent_terminal_with_error(error);
                true
            }
            None => false,
        }
    }

    fn close_agent_terminal_with_error(&mut self, error: anyhow::Error) {
        self.agent_terminal.borrow_mut().take();
        self.agent_list.switcher.open = false;
        self.set_error_flash_message(format!("Agent terminal error: {error:#}"));
    }

    fn draw_agent_terminal_footer(
        &self,
        frame: &mut ratatui::Frame,
        footer_area: Rect,
        focused: bool,
        fullscreen: bool,
        prefix_pending: bool,
        visible_prefix_pending: bool,
    ) {
        use crate::ui::theme;
        use ratatui::{
            layout::{Alignment, Constraint, Layout},
            style::{Modifier, Style},
            widgets::{Clear, Paragraph},
        };

        if footer_area.is_empty() {
            return;
        }
        frame.render_widget(Clear, footer_area);
        let content_area = if footer_area.x > 0 && footer_area.width > 1 {
            Rect::new(footer_area.x + 1, footer_area.y, footer_area.width - 1, 1)
        } else {
            footer_area
        };
        let left_line = agent_terminal_footer_line(
            content_area.width,
            focused,
            fullscreen,
            visible_prefix_pending,
        );
        let right_spans = if prefix_pending {
            vec![
                Span::styled(
                    "Ctrl-]",
                    Style::default()
                        .fg(theme::cyan())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
            ]
        } else {
            Vec::new()
        };
        let right_line = Line::from(right_spans);
        let right_width = (right_line.width() as u16).min(content_area.width);
        let cols = Layout::horizontal([Constraint::Fill(1), Constraint::Length(right_width)])
            .split(content_area);

        frame.render_widget(Paragraph::new(left_line), cols[0]);
        if visible_prefix_pending {
            let mut x = "Ctrl-] Panel  ".width();
            for hint in agent_terminal_prefix_hints(fullscreen) {
                let item_w = hint.keys.width() + 1 + hint.desc.width();
                let offset_x = x as u16;
                if offset_x >= cols[0].width {
                    break;
                }
                let clamped_w = (item_w as u16).min(cols[0].width.saturating_sub(offset_x));
                if clamped_w > 0
                    && let Some(code) = crate::ui::hint_click_key(hint.keys)
                {
                    self.register_click_region(
                        Rect::new(cols[0].x + offset_x, cols[0].y, clamped_w, 1),
                        super::screen_links::ClickTarget::Key(code),
                    );
                }
                x += item_w + 2;
            }
        } else if !prefix_pending {
            let mut x = 0usize;
            for (index, hint) in agent_terminal_root_hints(content_area.width, focused)
                .into_iter()
                .enumerate()
            {
                let item_w = hint.keys.width() + 1 + hint.desc.width();
                let offset_x = x as u16;
                if offset_x >= cols[0].width {
                    break;
                }
                let clamped_w = (item_w as u16).min(cols[0].width.saturating_sub(offset_x));
                if clamped_w > 0 {
                    let target = if index == 0 {
                        super::screen_links::ClickTarget::AgentPanelFocus
                    } else {
                        super::screen_links::ClickTarget::AgentPanelMenu
                    };
                    self.register_click_region(
                        Rect::new(cols[0].x + offset_x, cols[0].y, clamped_w, 1),
                        target,
                    );
                }
                x += item_w + 2;
            }
        }
        if right_width > 0 {
            frame.render_widget(
                Paragraph::new(right_line).alignment(Alignment::Right),
                cols[1],
            );
        }
    }

    pub(super) fn draw_agent_terminal(&self, frame: &mut ratatui::Frame) {
        use crate::ui::theme;
        use ratatui::widgets::{Block, Borders, Clear};
        let mut terminal = self.agent_terminal.borrow_mut();
        let Some(agent) = terminal.as_mut() else {
            return;
        };
        let narrow = is_narrow_agent_area(frame.area());
        if !agent.visible || (narrow && !agent.focused) {
            agent.area = Rect::default();
            return;
        }
        let effective_fullscreen = agent.fullscreen || narrow;
        let area = effective_panel_area(frame.area(), agent.fullscreen);
        agent.area = area;
        let (block_area, footer_area) = panel_layout(area);
        let focused = agent.focused;
        let prefix_pending = agent.prefix_pending;
        let visible_prefix_pending = agent.visible_prefix_pending();
        let title_line = {
            let store = agent.program_status.borrow();
            agent_terminal_title_line(&agent.title, store.primary_record(), block_area.width)
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .title(title_line)
            .border_style(theme::panel_border(focused));
        let inner = block.inner(block_area);
        clear_border_cells(frame.buffer_mut(), block_area, inner);
        frame.render_widget(block, block_area);
        let cursor = match agent.draw(inner, frame.buffer_mut()) {
            Ok(cursor) => cursor,
            Err(error) => {
                frame.render_widget(Clear, inner);
                *agent.error.borrow_mut() = Some(format!("Could not render agent: {error:#}"));
                None
            }
        };
        drop(terminal);

        self.draw_agent_terminal_footer(
            frame,
            footer_area,
            focused,
            effective_fullscreen,
            prefix_pending,
            visible_prefix_pending,
        );
        let overlay_open = visible_prefix_pending
            && !self.agent_list.switcher.open
            && crate::ui::which_key::draw_agent_panel(
                frame,
                self,
                area,
                focused,
                effective_fullscreen,
            );
        if let Some(cursor) = cursor
            && focused
            && !overlay_open
            && !self.agent_list.switcher.open
        {
            frame.set_cursor_position(cursor);
        }
    }

    #[cfg(test)]
    pub(super) fn handle_agent_terminal_mouse(
        &mut self,
        mouse: crossterm::event::MouseEvent,
    ) -> bool {
        self.handle_agent_terminal_mouse_outcome(mouse) != AgentInputOutcome::Ignored
    }

    pub(super) fn handle_agent_terminal_mouse_outcome(
        &mut self,
        mouse: crossterm::event::MouseEvent,
    ) -> AgentInputOutcome {
        use super::screen_links::ClickTarget;
        use crossterm::event::MouseEventKind;
        if self.agent_list.switcher.open {
            return AgentInputOutcome::Redraw;
        }
        let mut terminal = self.agent_terminal.borrow_mut();
        let Some(agent) = terminal.as_mut() else {
            return AgentInputOutcome::Ignored;
        };
        if !agent.visible || agent.area.is_empty() {
            return AgentInputOutcome::Ignored;
        }
        let inside = agent
            .area
            .contains(ratatui::layout::Position::new(mouse.column, mouse.row));
        if matches!(mouse.kind, MouseEventKind::Down(_)) {
            let is_left_click = matches!(
                mouse.kind,
                MouseEventKind::Down(crossterm::event::MouseButton::Left)
            );
            let (_, footer_area) = panel_layout(agent.area);
            if inside && is_left_click && agent.prefix_pending {
                let clicked = self
                    .screen_links
                    .borrow()
                    .click_target_at(mouse.column, mouse.row);
                agent.clear_prefix();
                drop(terminal);
                if let Some(ClickTarget::Key(code)) = clicked {
                    self.handle_agent_panel_prefix_command(KeyEvent::new(code, KeyModifiers::NONE));
                }
                return AgentInputOutcome::Redraw;
            }
            if inside && is_left_click && !footer_area.is_empty() && mouse.row == footer_area.y {
                let clicked = self
                    .screen_links
                    .borrow()
                    .click_target_at(mouse.column, mouse.row);
                match clicked {
                    Some(ClickTarget::AgentPanelFocus) => {
                        drop(terminal);
                        self.toggle_agent_terminal_focus();
                        return AgentInputOutcome::Redraw;
                    }
                    Some(ClickTarget::AgentPanelMenu) => {
                        agent.set_focused(true);
                        agent.prefix_pending = true;
                        agent.prefix_show_at = None;
                        drop(terminal);
                        self.clear_pending_prefix();
                        return AgentInputOutcome::Redraw;
                    }
                    _ => {}
                }
            }
            agent.clear_prefix();
            agent.set_focused(inside);
            if inside {
                let inner = inner_area(agent.area);
                let agent_url = is_left_click
                    .then(|| agent.url_at_position(mouse.column, mouse.row))
                    .flatten();
                drop(terminal);
                if let Some(url) = agent_url {
                    self.open_clicked_url(&url);
                } else if is_left_click
                    && inner.contains(ratatui::layout::Position::new(mouse.column, mouse.row))
                {
                    let fallback_url =
                        self.screen_links
                            .borrow()
                            .url_at(mouse.column, mouse.row, None);
                    if let Some(url) = fallback_url {
                        self.open_clicked_url(&url);
                    }
                }
            } else {
                drop(terminal);
                if is_left_click {
                    self.handle_screen_link_click(mouse.column, mouse.row);
                }
            }
            return AgentInputOutcome::Redraw;
        }
        if !inside {
            return AgentInputOutcome::Ignored;
        }
        let delta = match mouse.kind {
            MouseEventKind::ScrollUp => -3,
            MouseEventKind::ScrollDown => 3,
            _ => return AgentInputOutcome::Forwarded,
        };
        let result = agent.scroll(mouse, delta);
        drop(terminal);
        match result {
            Ok(true) => AgentInputOutcome::Redraw,
            Ok(false) => AgentInputOutcome::Forwarded,
            Err(error) => {
                self.close_agent_terminal_with_error(error);
                AgentInputOutcome::Redraw
            }
        }
    }
}

fn clear_border_cells(buffer: &mut Buffer, area: Rect, inner: Rect) {
    if inner.is_empty() {
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                buffer[(x, y)].reset();
            }
        }
        return;
    }
    for y in area.top()..inner.top() {
        for x in area.left()..area.right() {
            buffer[(x, y)].reset();
        }
    }
    for y in inner.bottom()..area.bottom() {
        for x in area.left()..area.right() {
            buffer[(x, y)].reset();
        }
    }
    for y in inner.top()..inner.bottom() {
        for x in area.left()..inner.left() {
            buffer[(x, y)].reset();
        }
        for x in inner.right()..area.right() {
            buffer[(x, y)].reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    fn terminal() -> Terminal<'static, 'static> {
        Terminal::new(12, 4).unwrap()
    }

    #[test]
    fn embedded_agent_renders_japanese_combining_text_color_and_cursor() {
        let mut term = terminal();
        term.vt_write("\x1b[31m日e\u{301}\x1b[0m".as_bytes());
        let area = Rect::new(3, 2, 12, 4);
        let mut buffer = Buffer::empty(area);
        let mut renderer = TerminalRenderer::new().unwrap();
        let cursor = renderer.render(&term, area, &mut buffer).unwrap();
        assert_eq!(buffer[(3, 2)].symbol(), "日");
        assert_eq!(buffer[(5, 2)].symbol(), "e\u{301}");
        assert_ne!(buffer[(3, 2)].fg, Color::Reset);
        assert_eq!(cursor, Some((6, 2)));
        term.vt_write(b"\r\x1b[2Kx");
        renderer.render(&term, area, &mut buffer).unwrap();
        assert_eq!(buffer[(3, 2)].symbol(), "x");
        assert_eq!(buffer[(5, 2)].symbol(), " ");
    }

    #[test]
    fn embedded_agent_encodes_control_unicode_and_application_cursor_keys() {
        let mut term = terminal();
        assert_eq!(
            encode_key(
                &term,
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
            )
            .unwrap(),
            b"\x03"
        );
        assert_eq!(
            encode_key(
                &term,
                KeyEvent::new(KeyCode::Char('日'), KeyModifiers::NONE)
            )
            .unwrap(),
            "日".as_bytes()
        );
        assert_eq!(
            encode_key(&term, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)).unwrap(),
            b"\x1b[A"
        );
        term.vt_write(b"\x1b[?1h");
        assert_eq!(
            encode_key(&term, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)).unwrap(),
            b"\x1bOA"
        );
    }

    #[test]
    fn embedded_agent_paste_respects_bracketed_mode() {
        let mut term = terminal();
        assert_eq!(
            encode_paste(&term, "日本語\n続き").unwrap(),
            "日本語\r続き".as_bytes()
        );
        term.vt_write(b"\x1b[?2004h");
        assert_eq!(
            encode_paste(&term, "日本語\n続き").unwrap(),
            "\x1b[200~日本語\n続き\x1b[201~".as_bytes()
        );
    }

    #[test]
    fn embedded_agent_toggles_from_legacy_control_bracket_event() {
        assert!(prefix_key(KeyEvent::new(
            KeyCode::Char('5'),
            KeyModifiers::CONTROL
        )));
        assert!(!prefix_key(KeyEvent::new(
            KeyCode::Char('5'),
            KeyModifiers::NONE
        )));
    }

    #[test]
    fn embedded_agent_toggle_does_not_consume_escape_or_control_c() {
        assert!(prefix_key(KeyEvent::new(
            KeyCode::Char(']'),
            KeyModifiers::CONTROL
        )));
        assert!(!prefix_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(!prefix_key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        )));
    }
    #[test]
    fn agent_switcher_opens_over_fullscreen_and_cancels_without_detaching() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut agent = shell_agent("read line");
        agent.fullscreen = true;
        let pid = agent.child_pid();
        *app.agent_terminal.borrow_mut() = Some(agent);
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
        assert!(app.agent_list.switcher.open);
        assert!(app.agent_terminal_fullscreen());
        assert!(!app.paste_agent_terminal("should not reach Claude"));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.agent_list.switcher.open);
        assert!(app.agent_terminal_focused());
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().child_pid(),
            pid
        );
    }

    #[test]
    fn agent_switcher_filters_and_requests_selected_session_without_changing_screen() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.screen = super::super::Screen::Review(0);
        *app.agent_terminal.borrow_mut() = Some(shell_agent("read line"));
        app.agent_list.sessions = ["test agent", "auth", "billing"]
            .into_iter()
            .map(|identity| super::super::background_agent::AgentSession {
                identity: identity.into(),
                cwd: "/tmp".into(),
                state: "working".into(),
                started_at: 0,
                in_window: false,
            })
            .collect();
        for (code, modifiers) in [
            (KeyCode::Char('a'), KeyModifiers::ALT),
            (KeyCode::Char('/'), KeyModifiers::NONE),
            (KeyCode::Char('b'), KeyModifiers::NONE),
            (KeyCode::Enter, KeyModifiers::NONE),
        ] {
            app.handle_key(KeyEvent::new(code, modifiers));
        }
        assert_eq!(app.attach_background_agent.as_deref(), Some("billing"));
        assert!(!app.agent_list.switcher.open);
        assert!(matches!(app.screen, super::super::Screen::Review(0)));
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().title,
            "test agent"
        );
        app.finish_agent_switch(Some("attach failed".into()));
        assert!(app.agent_list.switcher.open);
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().title,
            "test agent"
        );
    }

    #[test]
    fn agent_switcher_reuses_current_connection_and_preserves_layout_on_replacement() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        for fullscreen in [false, true] {
            let mut current = shell_agent("read line");
            current.fullscreen = fullscreen;
            current.focused = false;
            let pid = current.child_pid();
            *app.agent_terminal.borrow_mut() = Some(current);
            assert!(app.reuse_agent_terminal("test agent"));
            assert!(app.agent_terminal_focused());
            assert_eq!(
                app.agent_terminal.borrow().as_ref().unwrap().child_pid(),
                pid
            );
            let mut target = shell_agent("read line");
            target.title = "billing".into();
            app.install_agent_terminal(target);
            assert_eq!(app.agent_terminal_fullscreen(), fullscreen);
            assert!(app.agent_terminal_focused());
            assert_eq!(
                app.agent_terminal.borrow().as_ref().unwrap().title,
                "billing"
            );
        }
    }

    #[test]
    fn agent_switcher_renders_over_fullscreen_and_handles_tiny_sizes() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut current = shell_agent("read line");
        current.fullscreen = true;
        *app.agent_terminal.borrow_mut() = Some(current);
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
        for (width, height) in [(100, 24), (8, 4), (1, 1)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            if width == 100 {
                let text = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>();
                assert!(text.contains("Switch Agent"));
                assert!(text.contains("No matching agents"));
            }
        }
    }

    fn shell_agent(script: &str) -> AgentTerminal {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", script]);
        command.env("TERM", "xterm-256color");
        AgentTerminal::start(command, "test agent".into(), 40, 8).unwrap()
    }

    fn wait_for_text(agent: &mut AgentTerminal, expected: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            agent.poll().unwrap();
            let area = Rect::new(0, 0, 40, 8);
            let mut buffer = Buffer::empty(area);
            agent
                .renderer
                .render(&agent.terminal, area, &mut buffer)
                .unwrap();
            let text: String = buffer
                .content
                .iter()
                .filter(|cell| cell.diff_option != ratatui::buffer::CellDiffOption::Skip)
                .map(|cell| cell.symbol())
                .collect();
            let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.contains(expected) || normalized.contains(expected) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "missing {expected:?}, screen: {text:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn embedded_agent_shift_page_keys_scroll_history_without_sending_input() {
        let mut agent = shell_agent("read line");
        let (input, received) = mpsc::sync_channel(16);
        agent.input = input;
        agent.terminal.vt_write(b"first\r\nsecond\r\nthird\r\nfourth\r\nfifth\r\nsixth\r\nseventh\r\neighth\r\nninth\r\ntenth");
        let area = Rect::new(0, 0, 40, 8);
        let mut buffer = Buffer::empty(area);
        agent
            .renderer
            .render(&agent.terminal, area, &mut buffer)
            .unwrap();
        assert_ne!(buffer[(0, 0)].symbol(), "f");
        agent
            .key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::SHIFT))
            .unwrap();
        agent
            .renderer
            .render(&agent.terminal, area, &mut buffer)
            .unwrap();
        assert_eq!(buffer[(0, 0)].symbol(), "f");
        assert!(received.try_recv().is_err());
        agent
            .key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT))
            .unwrap();
        agent
            .renderer
            .render(&agent.terminal, area, &mut buffer)
            .unwrap();
        assert_eq!(buffer[(0, 0)].symbol(), "t");
        assert!(received.try_recv().is_err());
        agent
            .key(KeyEvent::new(KeyCode::Home, KeyModifiers::SHIFT))
            .unwrap();
        agent
            .renderer
            .render(&agent.terminal, area, &mut buffer)
            .unwrap();
        assert_eq!(buffer[(0, 0)].symbol(), "f");
        agent
            .key(KeyEvent::new(KeyCode::End, KeyModifiers::SHIFT))
            .unwrap();
        agent
            .renderer
            .render(&agent.terminal, area, &mut buffer)
            .unwrap();
        assert_eq!(buffer[(0, 0)].symbol(), "t");
        assert!(received.try_recv().is_err());
        agent
            .key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(received.try_recv().unwrap(), b"\x1b[5~");
    }

    #[test]
    fn embedded_agent_mouse_wheel_reaches_tracking_application_with_relative_coordinates() {
        use crossterm::event::{MouseEvent, MouseEventKind};
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut agent = shell_agent("read line");
        let (input, received) = mpsc::sync_channel(16);
        agent.input = input;
        agent.area = Rect::new(48, 0, 32, 24);
        agent
            .terminal
            .vt_write(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h");
        *app.agent_terminal.borrow_mut() = Some(agent);
        for (kind, expected) in [
            (MouseEventKind::ScrollUp, b"\x1b[<64;12;5M".as_slice()),
            (MouseEventKind::ScrollDown, b"\x1b[<65;12;5M".as_slice()),
        ] {
            assert!(app.handle_mouse(MouseEvent {
                kind,
                column: 60,
                row: 5,
                modifiers: KeyModifiers::NONE
            }));
            assert_eq!(received.try_recv().unwrap(), expected);
        }
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 60,
            row: 5,
            modifiers: KeyModifiers::SHIFT
        }));
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn embedded_agent_pty_routes_unicode_input_and_resizes_real_terminal() {
        let mut agent = shell_agent(
            "stty -echo; printf READY; read first; stty size; read second; printf '%s' \"$second\"; read third",
        );
        wait_for_text(&mut agent, "READY");
        agent.resize(32, 6).unwrap();
        agent.paste("\n").unwrap();
        wait_for_text(&mut agent, "6 32");
        agent.paste("日本語\n").unwrap();
        wait_for_text(&mut agent, "日本語");
        assert_eq!(
            (
                agent.terminal.cols().unwrap(),
                agent.terminal.rows().unwrap()
            ),
            (32, 6)
        );
    }

    #[test]
    fn embedded_agent_panel_routes_keys_paste_and_mouse_until_detach() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut agent =
            shell_agent("stty -echo; printf READY; read line; printf '%s' \"$line\"; read more");
        wait_for_text(&mut agent, "READY");
        *app.agent_terminal.borrow_mut() = Some(agent);
        let mut display =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        display.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.content_area(Rect::new(0, 0, 80, 24)),
            Rect::new(0, 0, 48, 24)
        );
        assert_eq!(app.agent_terminal.borrow().as_ref().unwrap().size, (30, 21));
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let click = |column| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        assert!(app.handle_mouse(click(10)));
        assert!(!app.agent_terminal_focused());
        assert!(!app.handle_agent_terminal_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 10,
            row: 5,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(app.handle_mouse(click(60)));
        assert!(app.agent_terminal_focused());
        let text: String = display
            .backend()
            .buffer()
            .content
            .iter()
            .filter(|cell| cell.diff_option != ratatui::buffer::CellDiffOption::Skip)
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("test agent"));
        assert!(text.contains("Ctrl-] menu"));
        assert!(text.contains("READY"));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::NONE)));
        assert!(app.running);
        app.handle_paste("日本語\n");
        wait_for_text(app.agent_terminal.borrow_mut().as_mut().unwrap(), "Q日本語");
        let mut resized =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        resized.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.content_area(Rect::new(0, 0, 120, 30)),
            Rect::new(0, 0, 72, 30)
        );
        assert_eq!(app.agent_terminal.borrow().as_ref().unwrap().size, (46, 27));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.agent_terminal.borrow().is_some());
        app.handle_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        assert!(!app.agent_terminal_open());
        assert!(app.running);
        assert_eq!(
            app.content_area(Rect::new(0, 0, 80, 24)),
            Rect::new(0, 0, 80, 24)
        );
    }

    #[test]
    fn alt_r_hides_only_the_repo_agent() {
        let identity = rui_core::background_agent::repo_agent_identity("owner", "repo");
        let alt_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT);
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.available_background_agents.insert(identity.clone());
        let mut repo_agent = shell_agent("read line");
        repo_agent.title = identity.clone();
        *app.agent_terminal.borrow_mut() = Some(repo_agent);
        assert!(app.handle_key(alt_r));
        assert!(!app.agent_terminal_open());
        assert!(app.agent_terminal.borrow().is_some());
        assert!(app.attach_background_agent.is_none());

        *app.agent_terminal.borrow_mut() = Some(shell_agent("read line"));
        assert!(app.handle_key(alt_r));
        assert!(app.agent_terminal_open());
        assert_eq!(app.attach_background_agent, Some(identity));
    }

    #[test]
    fn embedded_agent_focus_switch_keeps_connection_and_routes_input() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        *app.agent_terminal.borrow_mut() = Some(shell_agent("read line"));
        let switch = KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::CONTROL);
        assert!(app.handle_agent_terminal_key(switch));
        assert!(
            !app.handle_agent_terminal_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        );
        assert!(!app.paste_agent_terminal("review text"));
        assert!(app.agent_terminal_open());
        assert!(app.handle_agent_terminal_key(switch));
        assert!(
            app.handle_agent_terminal_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        );
        assert!(app.agent_terminal_open());
    }

    #[test]
    fn embedded_agent_toggles_fullscreen_and_returns_to_review_without_detaching() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut agent = shell_agent("printf READY; read line");
        wait_for_text(&mut agent, "READY");
        *app.agent_terminal.borrow_mut() = Some(agent);
        let mut display =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        let toggle = KeyEvent::new(KeyCode::Char('6'), KeyModifiers::CONTROL);
        app.handle_key(toggle);
        display.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().area,
            Rect::new(0, 0, 100, 24)
        );
        assert_eq!(app.agent_terminal.borrow().as_ref().unwrap().size, (98, 21));
        assert!(app.agent_terminal_focused());
        app.handle_key(toggle);
        display.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().area,
            Rect::new(60, 0, 40, 24)
        );
        assert_eq!(app.agent_terminal.borrow().as_ref().unwrap().size, (38, 21));
        app.handle_key(KeyEvent::new(KeyCode::Char('^'), KeyModifiers::CONTROL));
        display.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().area.width,
            100
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::CONTROL));
        display.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(app.agent_terminal.borrow().as_ref().unwrap().area.width, 40);
        assert!(!app.agent_terminal_focused());
        assert!(!app.paste_agent_terminal("review text"));
        assert!(app.agent_terminal_open());
    }

    #[test]
    fn narrow_terminal_renders_agent_fullscreen_and_hides_it_when_rui_is_focused() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.loading = false;
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.title = "Mobile test PR".into();
        app.pull_requests = vec![pr];

        let mut agent = shell_agent("printf READY; read line");
        wait_for_text(&mut agent, "READY");
        *app.agent_terminal.borrow_mut() = Some(agent);

        let mut narrow =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 24)).unwrap();
        narrow.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().area,
            Rect::new(0, 0, 50, 24)
        );
        assert_eq!(app.agent_terminal.borrow().as_ref().unwrap().size, (48, 21));
        assert_eq!(
            app.content_area(Rect::new(0, 0, 50, 24)),
            Rect::new(0, 0, 50, 24)
        );

        // Returning focus to rui hides the agent on narrow terminals so rui gets full width.
        assert!(app.handle_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE)));
        assert!(!app.agent_terminal_focused());
        assert!(app.agent_terminal_open());
        narrow.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().area,
            Rect::default()
        );
        let text: String = narrow
            .backend()
            .buffer()
            .content
            .iter()
            .filter(|cell| cell.diff_option != ratatui::buffer::CellDiffOption::Skip)
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Mobile test PR"), "{text}");
        assert!(!text.contains("READY"), "{text}");
        assert!(!app.handle_agent_terminal_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 10,
            row: 5,
            modifiers: KeyModifiers::NONE,
        }));

        // F6 focuses the agent again and brings it back fullscreen.
        assert!(app.handle_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE)));
        assert!(app.agent_terminal_focused());
        narrow.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().area,
            Rect::new(0, 0, 50, 24)
        );

        // Widening the terminal restores the normal split layout.
        let mut wide = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        wide.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().area,
            Rect::new(60, 0, 40, 24)
        );
    }

    #[test]
    fn left_click_on_agent_terminal_footer_focuses_rui_and_opens_menu() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut agent = shell_agent("printf READY; read line");
        wait_for_text(&mut agent, "READY");
        *app.agent_terminal.borrow_mut() = Some(agent);

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let footer_row = 23;
        let footer_text: String = (0..50)
            .map(|x| terminal.backend().buffer()[(x, footer_row)].symbol())
            .collect();
        let rui_col = footer_text.find("F6").expect("F6 hint in footer") as u16;
        let menu_col = footer_text.find("Ctrl-]").expect("Ctrl-] hint in footer") as u16;

        // Clicking the menu hint opens the panel prefix menu without needing Ctrl-].
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: menu_col + 1,
            row: footer_row,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(app.agent_terminal.borrow().as_ref().unwrap().prefix_pending);

        // Clicking `h hide` in the prefix footer hides the agent terminal.
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let prefix_footer: String = (0..50)
            .map(|x| terminal.backend().buffer()[(x, footer_row)].symbol())
            .collect();
        let hide_col = prefix_footer.find("h hide").expect("h hide hint") as u16;
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hide_col + 1,
            row: footer_row,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(!app.agent_terminal_open());

        // Reopen and click the F6 hint to return focus to rui.
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL)));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rui_col + 1,
            row: footer_row,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(!app.agent_terminal_focused());
    }

    #[test]
    fn embedded_agent_colors_the_active_input_pane_without_changing_labels() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.loading = false;
        *app.agent_terminal.borrow_mut() = Some(shell_agent("read line"));
        let mut display =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        let top = |buffer: &ratatui::buffer::Buffer, start, end| {
            (start..end)
                .map(|x| buffer[(x, 0)].symbol())
                .collect::<String>()
        };
        display.draw(|frame| app.draw(frame)).unwrap();
        let buffer = display.backend().buffer();
        assert!(!top(buffer, 0, 100).contains("[INPUT]"));
        assert_eq!(buffer[(60, 1)].symbol(), "│");
        assert_eq!(buffer[(62, 0)].bg, Color::Reset);
        assert_eq!(buffer[(0, 0)].bg, Color::Reset);
        assert_eq!(buffer[(60, 1)].fg, crate::ui::theme::border_focused());
        assert_eq!(buffer[(0, 1)].fg, crate::ui::theme::border());
        let labels = top(buffer, 0, 100);
        app.handle_key(KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::CONTROL));
        display.draw(|frame| app.draw(frame)).unwrap();
        let buffer = display.backend().buffer();
        assert_eq!(top(buffer, 0, 100), labels);
        assert_eq!(buffer[(0, 0)].bg, Color::Reset);
        assert_eq!(buffer[(62, 0)].bg, Color::Reset);
        assert_eq!(buffer[(60, 1)].fg, crate::ui::theme::border());
        assert_eq!(buffer[(0, 1)].fg, crate::ui::theme::border_focused());
        assert_eq!(buffer[(60, 1)].symbol(), "│");
    }

    #[test]
    fn embedded_agent_control_bracket_reopens_the_same_terminal_and_layout() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let close = KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL);
        assert!(!app.handle_agent_terminal_key(close));
        let mut agent =
            shell_agent(r#"stty -echo; printf READY; read line; printf '%s' "$line"; read more"#);
        wait_for_text(&mut agent, "READY");
        let pid = agent.child_pid();
        *app.agent_terminal.borrow_mut() = Some(agent);
        app.handle_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::CONTROL));
        assert!(app.agent_terminal_fullscreen());
        app.handle_key(close);
        app.handle_key(close);
        assert!(!app.agent_terminal_open());
        assert!(!app.agent_terminal_fullscreen());
        let mut display =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        display.draw(|frame| app.draw(frame)).unwrap();
        assert_eq!(
            app.content_area(Rect::new(0, 0, 100, 24)),
            Rect::new(0, 0, 100, 24)
        );
        assert!(
            !display
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains("test agent")
        );
        assert!(!app.paste_agent_terminal("hidden paste"));
        assert!(
            !app.handle_agent_terminal_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('5'), KeyModifiers::CONTROL));
        assert!(app.agent_terminal_open());
        assert!(app.agent_terminal_fullscreen());
        assert!(app.agent_terminal_focused());
        assert_eq!(
            app.agent_terminal.borrow().as_ref().unwrap().child_pid(),
            pid
        );
        assert!(app.paste_agent_terminal("REOPENED\n"));
        wait_for_text(
            app.agent_terminal.borrow_mut().as_mut().unwrap(),
            "REOPENED",
        );
    }

    #[test]
    fn embedded_agent_forwards_osc52_clipboard_writes() {
        let copied = Rc::new(RefCell::new(Vec::new()));
        let mut term = terminal();
        forward_clipboard_writes(&mut term, {
            let copied = copied.clone();
            move |text| {
                copied.borrow_mut().push(text.to_string());
                true
            }
        })
        .unwrap();
        // "コピー" in base64; Claude Code emits BEL-terminated OSC 52 for the "c" selection.
        term.vt_write(b"\x1b]52;c;44Kz44OU44O8\x07");
        term.vt_write(b"\x1b]52;p;cHJpbWFyeQ==\x07");
        assert_eq!(*copied.borrow(), ["コピー"]);
    }

    #[test]
    fn embedded_agent_acknowledges_kitty_clipboard_writes() {
        for (succeeds, status) in [(true, "DONE"), (false, "EIO")] {
            let copied = Rc::new(RefCell::new(Vec::new()));
            let replies = Rc::new(RefCell::new(Vec::new()));
            let mut term = terminal();
            forward_clipboard_writes(&mut term, {
                let copied = copied.clone();
                move |text| {
                    copied.borrow_mut().push(text.to_string());
                    succeeds
                }
            })
            .unwrap();
            term.on_pty_write({
                let replies = replies.clone();
                move |_, bytes| replies.borrow_mut().extend_from_slice(bytes)
            })
            .unwrap();
            term.vt_write(
                concat!(
                    "\x1b]5522;type=write:id=c1\x1b\\",
                    "\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==;SGVsbG8=\x1b\\",
                    "\x1b]5522;type=wdata\x1b\\",
                )
                .as_bytes(),
            );
            assert_eq!(*copied.borrow(), ["Hello"]);
            assert_eq!(
                *replies.borrow(),
                format!("\x1b]5522;type=write:status={status}:id=c1\x1b\\").as_bytes()
            );
        }
    }

    #[test]
    fn embedded_agent_replies_to_device_queries() {
        let mut agent = shell_agent(
            r"stty -echo -icanon; printf '\033[c'; dd bs=1 count=9 2>/dev/null | od -An -tx1; read more",
        );
        wait_for_text(&mut agent, "1b 5b 3f 36 32 3b 32 32 63");
    }

    #[test]
    fn embedded_agent_receives_osc7501_and_answers_support_query() {
        let store = Rc::new(RefCell::new(ProgramStatusStore::default()));
        let changed = Rc::new(Cell::new(false));
        let focused = Rc::new(Cell::new(false));
        let replies = Rc::new(RefCell::new(Vec::new()));
        let mut term = terminal();
        term.on_pty_write({
            let replies = replies.clone();
            move |_, bytes| replies.borrow_mut().extend_from_slice(bytes)
        })
        .unwrap();
        attach_program_status_callbacks(&mut term, store.clone(), changed.clone(), focused.clone())
            .unwrap();

        // Program queries OSC 7501 support -> libghostty-vt answers via pty_write.
        term.vt_write(b"\x1b]7501;?\x1b\\");
        assert!(
            replies
                .borrow()
                .starts_with(b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=")
        );

        // Receives blocked report with base64 message.
        term.vt_write(
            b"\x1b]7501;state=blocked:kind=permission:progress=40:app=claude-code:msg=QXBwbHk/\x1b\\",
        );
        assert!(changed.replace(false));
        {
            let borrowed = store.borrow();
            let primary = borrowed.primary_record().unwrap();
            assert_eq!(primary.state, ProgramState::Blocked);
            assert_eq!(primary.kind, Some(BlockedKind::Permission));
            assert_eq!(primary.progress, Some(40));
            assert_eq!(primary.app.as_deref(), Some("claude-code"));
            assert_eq!(primary.msg.as_deref(), Some("Apply?"));
        }

        // Semantic prompt clears working/blocked, keeps done until acknowledged.
        term.vt_write(b"\x1b]7501;state=done:id=job:msg=RG9uZQ==\x1b\\");
        term.vt_write(b"\x1b]133;A\x07");
        {
            let borrowed = store.borrow();
            let primary = borrowed.primary_record().unwrap();
            assert_eq!(primary.id, "job");
            assert_eq!(primary.state, ProgramState::Done);
            assert!(primary.pending_ack);
        }
        assert!(store.borrow_mut().acknowledge_seen());
        assert!(store.borrow().is_empty());
    }

    #[test]
    fn agent_terminal_title_line_formats_status_and_fits_narrow_panels() {
        let blocked = ReceivedProgramStatus {
            id: String::new(),
            state: ProgramState::Blocked,
            kind: Some(BlockedKind::Permission),
            progress: None,
            app: Some("claude-code".into()),
            title: None,
            msg: Some("Apply these changes?".into()),
            updated_seq: 1,
            pending_ack: false,
        };
        let wide = agent_terminal_title_line("agent", Some(&blocked), 80);
        let wide_text: String = wide.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(wide_text.contains("agent"));
        assert!(wide_text.contains("blocked: permission"));
        assert!(wide_text.contains("Apply these changes?"));

        let narrow = agent_terminal_title_line("agent", Some(&blocked), 18);
        let narrow_text: String = narrow.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(narrow_text, " agent ");

        let idle_empty = ReceivedProgramStatus {
            id: String::new(),
            state: ProgramState::Idle,
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
            updated_seq: 2,
            pending_ack: false,
        };
        let idle_line = agent_terminal_title_line("agent", Some(&idle_empty), 80);
        let idle_text: String = idle_line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(idle_text, " agent ");
    }
    #[test]
    fn embedded_agent_reports_failed_child_and_reaps_on_close() {
        let mut agent = shell_agent("exit 7");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            if let Err(error) = agent.poll() {
                assert!(error.to_string().contains("7"));
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut agent = shell_agent("stty -echo; printf READY; read line");
        wait_for_text(&mut agent, "READY");
        let pid = agent.child_pid().unwrap();
        drop(agent);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::process::Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "attach child survived popup close"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore = "requires RUI_TEST_CLAUDE_SESSION naming an available Claude background session"]
    fn embedded_agent_live_claude_attach_reconnects_without_stopping_session() {
        let id = std::env::var("RUI_TEST_CLAUDE_SESSION").unwrap();
        let sessions = || -> Vec<serde_json::Value> {
            let output = std::process::Command::new("claude")
                .args(["agents", "--json", "--all"])
                .output()
                .unwrap();
            assert!(output.status.success());
            serde_json::from_slice(&output.stdout).unwrap()
        };
        let before = sessions()
            .into_iter()
            .find(|session| session["id"] == id)
            .unwrap();
        for _ in 0..2 {
            let mut command = CommandBuilder::new("claude");
            command.args(["attach", &id]);
            command.cwd(before["cwd"].as_str().unwrap());
            command.env("TERM", "xterm-256color");
            command.env_remove("TMUX");
            command.env_remove("TMUX_PANE");
            command.env_remove("REX_SESSION");
            command.env_remove("REX_BLOCK");
            command.env_remove("REX_SERVER");
            command.env_remove("REX_CLIENT");
            let mut agent = AgentTerminal::start(command, "Claude smoke".into(), 100, 30).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                let (changed, ended) = agent.poll().unwrap();
                assert!(!ended, "Claude attach exited before rendering");
                if changed {
                    let area = Rect::new(0, 0, 100, 30);
                    let mut buffer = Buffer::empty(area);
                    agent
                        .renderer
                        .render(&agent.terminal, area, &mut buffer)
                        .unwrap();
                    let text: String = buffer
                        .content
                        .iter()
                        .filter(|cell| cell.diff_option != ratatui::buffer::CellDiffOption::Skip)
                        .map(|cell| cell.symbol())
                        .collect();
                    if text.chars().filter(|c| !c.is_whitespace()).count() > 30 {
                        break;
                    }
                }
                assert!(std::time::Instant::now() < deadline, "no Claude screen");
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            agent.resize(80, 24).unwrap();
            drop(agent);
            std::thread::sleep(std::time::Duration::from_millis(300));
            let after = sessions()
                .into_iter()
                .find(|session| session["id"] == id)
                .unwrap();
            assert_eq!(after["state"], before["state"]);
        }
    }

    #[test]
    fn f6_shift_esc_and_alt_h_l_move_focus_between_agent_panel_and_rui() {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "sleep 5"]);
        let agent = AgentTerminal::start(command, "Agent".into(), 40, 10).unwrap();
        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.install_agent_terminal(agent);
        assert!(app.agent_terminal_focused());

        // Plain Esc stays inside the agent terminal (Claude Code uses Esc / double-Esc).
        assert!(app.handle_agent_terminal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(app.agent_terminal_focused());

        // F6 switches focus to rui and exits fullscreen.
        assert!(
            app.handle_agent_terminal_key(
                KeyEvent::new(KeyCode::Char('6'), KeyModifiers::CONTROL,)
            )
        );
        assert!(app.agent_terminal_fullscreen());
        assert!(app.handle_agent_terminal_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE)));
        assert!(!app.agent_terminal_focused());
        assert!(!app.agent_terminal_fullscreen());

        // F6 focuses the agent again.
        assert!(app.handle_agent_terminal_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE)));
        assert!(app.agent_terminal_focused());

        // Shift+Esc returns focus to rui (and leaves fullscreen).
        assert!(
            app.handle_agent_terminal_key(
                KeyEvent::new(KeyCode::Char('6'), KeyModifiers::CONTROL,)
            )
        );
        assert!(app.handle_agent_terminal_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::SHIFT)));
        assert!(!app.agent_terminal_focused());
        assert!(!app.agent_terminal_fullscreen());

        // Alt+l focuses the agent panel, and Alt+h returns focus to rui.
        assert!(
            app.handle_agent_terminal_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::ALT,))
        );
        assert!(app.agent_terminal_focused());
        assert!(
            app.handle_agent_terminal_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::ALT,))
        );
        assert!(!app.agent_terminal_focused());
    }

    #[test]
    fn agent_terminal_footer_adapts_hints_to_focus_fullscreen_and_width() {
        let text =
            |line: Line<'_>| -> String { line.spans.iter().map(|s| s.content.as_ref()).collect() };
        let focused_split = text(agent_terminal_footer_line(80, true, false, false));
        assert!(focused_split.contains("F6 back to rui"));
        assert!(focused_split.contains("Ctrl-] panel menu"));

        let unfocused = text(agent_terminal_footer_line(80, false, false, false));
        assert!(unfocused.contains("F6 focus agent"));
        assert!(unfocused.contains("Ctrl-] panel menu"));

        let narrow_focused = text(agent_terminal_footer_line(36, true, false, false));
        assert!(narrow_focused.contains("F6 rui"));
        assert!(narrow_focused.contains("Ctrl-] menu"));

        let prefix_split = text(agent_terminal_footer_line(80, true, false, true));
        assert!(prefix_split.contains("Ctrl-] Panel"));
        assert!(prefix_split.contains("f focus"));
        assert!(prefix_split.contains("h hide"));
        assert!(prefix_split.contains("z full"));
        assert!(prefix_split.contains("a switch"));

        let prefix_full = text(agent_terminal_footer_line(80, true, true, true));
        assert!(prefix_full.contains("z split"));
    }

    #[test]
    fn agent_terminal_footer_matches_main_footer_bar_layout_and_style() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.loading = false;
        *app.agent_terminal.borrow_mut() = Some(shell_agent("read line"));

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buf = terminal.backend().buffer();

        // Bottom border of the agent panel aligns with the left rui panel at row 22.
        assert_eq!(buf[(0, 22)].symbol(), "╰");
        assert_eq!(buf[(60, 22)].symbol(), "╰");
        assert_eq!(buf[(99, 22)].symbol(), "╯");
        let border_row: String = (60..100).map(|x| buf[(x, 22)].symbol()).collect();
        assert!(
            !border_row.contains("F6") && !border_row.contains("Ctrl-]"),
            "key hints should live on the footer row, not the border: {border_row:?}"
        );

        // Key hints sit on row 23 with bold white keys, muted descriptions, and no `·`.
        let footer_row: String = (60..100).map(|x| buf[(x, 23)].symbol()).collect();
        assert!(footer_row.contains("F6"), "expected F6 in {footer_row:?}");
        assert!(
            footer_row.contains("Ctrl-]"),
            "expected Ctrl-] in {footer_row:?}"
        );
        assert!(
            !footer_row.contains('·'),
            "footer should match main footer bar spacing without middle dots: {footer_row:?}"
        );
        let f6_x = 60 + footer_row.find("F6").unwrap() as u16;
        assert_eq!(buf[(f6_x, 23)].fg, crate::ui::theme::white());
        assert!(
            buf[(f6_x, 23)]
                .modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
        let desc_x = f6_x + 3;
        assert_eq!(buf[(desc_x, 23)].fg, crate::ui::theme::dark_gray());
    }

    #[test]
    fn agent_terminal_prefix_uses_shared_which_key_overlay_and_delay() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.config.ui.which_key_delay_ms = 400;
        *app.agent_terminal.borrow_mut() = Some(shell_agent("read line"));

        assert!(app.handle_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL)));
        assert!(app.which_key_deadline().is_some());

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let before: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(
            !before.contains("Ctrl-] · Panel"),
            "which-key overlay should wait for delay"
        );
        let footer_before: String = (60..100)
            .map(|x| terminal.backend().buffer()[(x, 23)].symbol())
            .collect();
        assert!(
            footer_before.contains("Ctrl-]"),
            "armed prefix badge should show on footer: {footer_before:?}"
        );

        app.reveal_pending_prefix_now();
        assert_eq!(app.which_key_deadline(), None);
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buf = terminal.backend().buffer();
        let rendered: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(
            rendered.contains("Ctrl-] · Panel"),
            "expected shared which-key overlay title: {rendered}"
        );
        assert!(rendered.contains("h → hide"));
        assert!(rendered.contains("z → full"));
        assert!(rendered.contains("Esc cancel"));

        let footer_after: String = (60..100).map(|x| buf[(x, 23)].symbol()).collect();
        assert!(
            !footer_after.contains("[Ctrl-]]"),
            "prefix footer should match main footer prefix style: {footer_after:?}"
        );
        let ctrl_x = 60 + footer_after.find("Ctrl-]").unwrap() as u16;
        assert_eq!(buf[(ctrl_x, 23)].fg, crate::ui::theme::cyan());
        assert!(
            buf[(ctrl_x, 23)]
                .modifier
                .contains(ratatui::style::Modifier::BOLD)
        );

        // Clicking `z → full` in the which-key overlay toggles fullscreen.
        let mut z_pos = None;
        for y in 0..23u16 {
            let row: String = (60..100).map(|x| buf[(x, y)].symbol()).collect();
            if let Some(idx) = row.find("z → full") {
                z_pos = Some((60 + idx as u16 + 1, y));
                break;
            }
        }
        let (col, row) = z_pos.expect("z → full entry in which-key overlay");
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(app.agent_terminal_fullscreen());
        assert!(!app.agent_terminal.borrow().as_ref().unwrap().prefix_pending);
    }

    #[test]
    fn ctrl_bracket_prefix_runs_panel_commands_and_cancels_on_esc() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        *app.agent_terminal.borrow_mut() = Some(shell_agent("read line"));
        let prefix = KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL);

        // Esc cancels pending prefix without changing focus or visibility.
        assert!(app.handle_key(prefix));
        assert!(app.agent_terminal.borrow().as_ref().unwrap().prefix_pending);
        assert!(app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(!app.agent_terminal.borrow().as_ref().unwrap().prefix_pending);
        assert!(app.agent_terminal_open());
        assert!(app.agent_terminal_focused());

        // Ctrl-] z toggles fullscreen on and off.
        assert!(app.handle_key(prefix));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)));
        assert!(app.agent_terminal_fullscreen());
        assert!(app.handle_key(prefix));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)));
        assert!(!app.agent_terminal_fullscreen());

        // Ctrl-] f switches focus to rui and back.
        assert!(app.handle_key(prefix));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)));
        assert!(!app.agent_terminal_focused());
        assert!(app.handle_key(prefix));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)));
        assert!(app.agent_terminal_focused());

        // Ctrl-] a opens the Agent switcher.
        assert!(app.handle_key(prefix));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)));
        assert!(app.agent_list.switcher.open);
        assert!(app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(!app.agent_list.switcher.open);

        // Ctrl-] l unfocuses panel and opens the Agent list.
        assert!(app.handle_key(prefix));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)));
        assert!(!app.agent_terminal_focused());
        assert!(app.agent_list.open);
        assert!(app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));

        // Ctrl-] h hides the panel, and a single Ctrl-] reopens it.
        assert!(app.handle_key(prefix));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)));
        assert!(!app.agent_terminal_open());
        assert!(app.handle_key(prefix));
        assert!(app.agent_terminal_open());
        assert!(app.agent_terminal_focused());
        assert!(!app.agent_terminal.borrow().as_ref().unwrap().prefix_pending);
    }

    #[test]
    fn embedded_agent_url_at_viewport_reads_osc8_hyperlinks_including_wide_chars() {
        let mut term = Terminal::new(40, 6).unwrap();
        term.vt_write(
            "Open \x1b]8;;https://example.com/pr/42\x1b\\詳細リンク\x1b]8;;\x1b\\ ok\r\n\
             Bad \x1b]8;;file:///etc/passwd\x1b\\secret\x1b]8;;\x1b\\"
                .as_bytes(),
        );

        // "Open " occupies cols 0..5; "詳" occupies cols 5..7 (head=5, tail=6).
        assert_eq!(
            terminal_url_at_viewport(&term, 5, 0).as_deref(),
            Some("https://example.com/pr/42")
        );
        assert_eq!(
            terminal_url_at_viewport(&term, 6, 0).as_deref(),
            Some("https://example.com/pr/42")
        );
        // Outside hyperlink text returns None.
        assert_eq!(terminal_url_at_viewport(&term, 0, 0), None);
        // Non-http(s) OSC 8 hyperlinks are ignored for safety.
        assert_eq!(terminal_url_at_viewport(&term, 5, 1), None);
    }

    #[test]
    fn embedded_agent_url_at_viewport_joins_soft_wrapped_urls_and_scrollback() {
        let mut term = Terminal::new(20, 4).unwrap();
        let url = "https://github.com/acme/rocket/pull/12345/files";
        term.vt_write(format!("See {url} now\r\nline1\r\nline2\r\nline3\r\nline4").as_bytes());

        // Scroll back to the top where the soft-wrapped URL spans rows 0, 1, 2.
        term.scroll_viewport(libghostty_vt::terminal::ScrollViewport::Top);

        assert_eq!(terminal_url_at_viewport(&term, 6, 0).as_deref(), Some(url));
        assert_eq!(terminal_url_at_viewport(&term, 3, 1).as_deref(), Some(url));
        assert_eq!(terminal_url_at_viewport(&term, 2, 2).as_deref(), Some(url));
        // Clicking before the URL ("See ") or after (" now") does not trigger.
        assert_eq!(terminal_url_at_viewport(&term, 1, 0), None);
        assert_eq!(terminal_url_at_viewport(&term, 15, 2), None);
    }

    #[test]
    fn clicking_url_inside_agent_terminal_or_rui_pane_opens_it_and_updates_focus() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_diff_files_for_test(vec![crate::types::DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,2 @@\n fn a() {}\n+// https://example.com/from-rui\n",
            "modified",
        )]);
        app.screen = crate::types::Screen::Review(0);
        app.diff_focus = crate::types::DiffFocus::DiffContent;
        app.review_sidebar_open = false;

        let mut agent = shell_agent("read line");
        agent.inject_vt_for_test(
            b"\x1b[2J\x1b[H\x1b]8;;https://example.com/from-agent\x1b\\Click me\x1b]8;;\x1b\\",
        );
        agent.set_focused(false);
        *app.agent_terminal.borrow_mut() = Some(agent);

        let mut display =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        display.draw(|frame| app.draw(frame)).unwrap();

        let agent_area = app.agent_terminal.borrow().as_ref().unwrap().area;
        // 1. Click OSC 8 link inside agent terminal: focuses agent and opens URL.
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: agent_area.x + 2,
            row: agent_area.y + 1,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(app.agent_terminal_focused());
        assert_eq!(
            app.last_opened_url().as_deref(),
            Some("https://example.com/from-agent")
        );

        // 2. Click plain URL in rui diff pane on the left: unfocuses agent and opens URL.
        let buf = display.backend().buffer();
        let mut rui_pos = None;
        for y in 0..20u16 {
            let row_text: String = (0..agent_area.x).map(|x| buf[(x, y)].symbol()).collect();
            if let Some(idx) = row_text.find("https://example.com/from-rui") {
                rui_pos = Some((idx as u16 + 4, y));
                break;
            }
        }
        let (rui_col, rui_row) = rui_pos.expect("rui URL should be visible in left pane");
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rui_col,
            row: rui_row,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(!app.agent_terminal_focused());
        assert_eq!(
            app.last_opened_url().as_deref(),
            Some("https://example.com/from-rui")
        );
    }

    #[test]
    fn hiding_agent_terminal_keeps_focused_and_focused_flag_synchronized() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let agent = shell_agent("read line");
        let title = agent.title.clone();
        *app.agent_terminal.borrow_mut() = Some(agent);

        app.hide_agent_terminal();
        {
            let term = app.agent_terminal.borrow();
            let agent = term.as_ref().unwrap();
            assert!(!agent.visible);
            assert!(!agent.focused);
            assert!(!agent.focused_flag.get());
        }

        app.agent_terminal
            .borrow_mut()
            .as_mut()
            .unwrap()
            .show_and_focus();
        assert!(app.hide_agent_terminal_showing(&title));
        {
            let term = app.agent_terminal.borrow();
            let agent = term.as_ref().unwrap();
            assert!(!agent.visible);
            assert!(!agent.focused);
            assert!(!agent.focused_flag.get());
        }
    }

    #[test]
    fn closing_agent_terminal_closes_open_agent_switcher() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        *app.agent_terminal.borrow_mut() = Some(shell_agent("read line"));
        app.agent_list.switcher.open = true;

        app.close_agent_terminal_with_error(anyhow::anyhow!("terminated"));

        assert!(app.agent_terminal.borrow().is_none());
        assert!(
            !app.agent_list.switcher.open,
            "agent switcher must close when its terminal exits"
        );
    }

    #[test]
    fn agent_terminal_forwarded_keys_skip_redundant_redraw_unless_viewport_scrolls() {
        let mut app = super::super::App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut agent = shell_agent("read line");
        agent
            .terminal
            .vt_write(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n10");
        *app.agent_terminal.borrow_mut() = Some(agent);

        // At bottom of viewport: normal key forwards without requesting an immediate stale redraw.
        assert_eq!(
            app.handle_agent_terminal_key_outcome(KeyEvent::new(
                KeyCode::Char('a'),
                KeyModifiers::NONE
            )),
            AgentInputOutcome::Forwarded
        );

        // Scroll up into history: Shift+PageUp requests immediate redraw.
        assert_eq!(
            app.handle_agent_terminal_key_outcome(KeyEvent::new(
                KeyCode::PageUp,
                KeyModifiers::SHIFT
            )),
            AgentInputOutcome::Redraw
        );

        // Typing while scrolled up snaps viewport to bottom and requests immediate redraw.
        assert_eq!(
            app.handle_agent_terminal_key_outcome(KeyEvent::new(
                KeyCode::Char('b'),
                KeyModifiers::NONE
            )),
            AgentInputOutcome::Redraw
        );
    }

    #[test]
    fn agent_terminal_render_hold_defers_mid_sync_frame_and_releases_on_end_or_timeout() {
        let mut agent = shell_agent("read line");
        let now = Instant::now();
        assert_eq!(agent.render_hold_deadline(now), None);

        // Begin synchronized update without ending it yet -> defers up to SYNC_OUTPUT_HOLD_TIMEOUT.
        agent.terminal.vt_write(b"\x1b[?2026hpartial");
        let deadline = agent
            .render_hold_deadline(Instant::now())
            .expect("sync output hold should return a deadline");
        assert!(deadline > now);

        // Ending synchronized update immediately clears the hold.
        agent.terminal.vt_write(b" frame\x1b[?2026l");
        assert_eq!(agent.render_hold_deadline(Instant::now()), None);

        // A stuck synchronized update times out and resets Mode::SYNC_OUTPUT.
        agent.terminal.vt_write(b"\x1b[?2026hstuck");
        let after_timeout = Instant::now() + SYNC_OUTPUT_HOLD_TIMEOUT + Duration::from_millis(1);
        assert_eq!(agent.render_hold_deadline(after_timeout), None);
        assert!(!agent.terminal.mode(Mode::SYNC_OUTPUT).unwrap());
    }

    #[tokio::test]
    async fn agent_terminal_reader_notifies_immediately_on_pty_output() {
        let notify = Arc::new(Notify::new());
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "printf PING; read line"]);
        let mut agent =
            AgentTerminal::start_with_notify(command, "notify".into(), 40, 8, Arc::clone(&notify))
                .unwrap();

        tokio::time::timeout(Duration::from_secs(3), notify.notified())
            .await
            .expect("PTY output should wake output_notify promptly");
        wait_for_text(&mut agent, "PING");
    }

    #[cfg(unix)]
    #[test]
    fn rex_embedded_terminal_decodes_snapshot_seeds_osc7501_streams_vt_and_writes_keys() {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use rui_core::rex_client::{
            CONTROL_SUBPROTOCOL, RexEndpoint, TERMINAL_DATA_SUBPROTOCOL, websocket_accept_key,
        };
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::sync::{Arc, Mutex};

        // Produce a real Ghostty snapshot containing initial text.
        let mut source_term = Terminal::new(40, 8).unwrap();
        source_term.vt_write(b"snapshot-line\r\n");
        let mut snapshot_bytes = Vec::new();
        source_term.encode_snapshot(&mut snapshot_bytes).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("rex-term.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let ticket_bytes = [0x42u8; 16];
        let ticket = URL_SAFE_NO_PAD.encode(ticket_bytes);
        let written_inputs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let set_themes: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
        let disowned: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
        let srv_inputs = Arc::clone(&written_inputs);
        let srv_themes = Arc::clone(&set_themes);
        let srv_disowned = Arc::clone(&disowned);

        fn accept_ws(stream: &mut UnixStream) -> (String, String) {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            reader.read_line(&mut req_line).unwrap();
            let path = req_line.split_whitespace().nth(1).unwrap().to_string();
            let mut key = String::new();
            let mut proto = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line == "\n" || line.is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("sec-websocket-key") {
                        key = v.trim().to_string();
                    } else if k.eq_ignore_ascii_case("sec-websocket-protocol") {
                        proto = v.trim().to_string();
                    }
                }
            }
            let accept = websocket_accept_key(&key);
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {accept}\r\n\
                 Sec-WebSocket-Protocol: {proto}\r\n\
                 \r\n"
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
            (path, proto)
        }

        fn read_ws_frame(stream: &mut UnixStream) -> Option<(u8, Vec<u8>)> {
            let mut head = [0u8; 2];
            stream.read_exact(&mut head).ok()?;
            let opcode = head[0] & 0x0f;
            let len = match head[1] & 0x7f {
                n @ 0..=125 => usize::from(n),
                126 => {
                    let mut ext = [0u8; 2];
                    stream.read_exact(&mut ext).ok()?;
                    usize::from(u16::from_be_bytes(ext))
                }
                _ => return None,
            };
            let mut mask = [0u8; 4];
            stream.read_exact(&mut mask).ok()?;
            let mut payload = vec![0u8; len];
            if len > 0 {
                stream.read_exact(&mut payload).ok()?;
            }
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
            Some((opcode, payload))
        }

        fn send_ws_frame(stream: &mut UnixStream, opcode: u8, payload: &[u8]) {
            let mut header = vec![0x80 | opcode];
            if payload.len() < 126 {
                header.push(payload.len() as u8);
            } else {
                header.push(126);
                header.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            }
            let _ = stream.write_all(&header);
            let _ = stream.write_all(payload);
            let _ = stream.flush();
        }

        let server_ticket = ticket.clone();
        std::thread::spawn(move || {
            for incoming in listener.incoming().take(2) {
                let mut stream = incoming.unwrap();
                let (path, proto) = accept_ws(&mut stream);
                if path == "/api/control" {
                    assert_eq!(proto, CONTROL_SUBPROTOCOL);
                    let ticket = server_ticket.clone();
                    let inputs = Arc::clone(&srv_inputs);
                    let themes = Arc::clone(&srv_themes);
                    let disowned = Arc::clone(&srv_disowned);
                    std::thread::spawn(move || {
                        while let Some((op, payload)) = read_ws_frame(&mut stream) {
                            if op == 0x8 {
                                break;
                            }
                            if op != 0x1 {
                                continue;
                            }
                            let msg: serde_json::Value = serde_json::from_slice(&payload).unwrap();
                            match msg["type"].as_str() {
                                Some("hello") => send_ws_frame(
                                    &mut stream,
                                    0x1,
                                    serde_json::json!({
                                        "type": "welcome",
                                        "protocol": CONTROL_SUBPROTOCOL,
                                        "limits": {"max_message_bytes": 1_048_576}
                                    })
                                    .to_string()
                                    .as_bytes(),
                                ),
                                Some("request") => {
                                    let id = msg["id"].as_str().unwrap();
                                    let method = msg["method"].as_str().unwrap();
                                    let resp_payload = match method {
                                        "session.attach" => {
                                            serde_json::json!({"client_id": "c1", "view": {"revision": 1, "session_id": "s1", "label": "w"}})
                                        }
                                        "session.own_block" => serde_json::json!({"blocks": []}),
                                        "session.disown_block" => {
                                            *disowned.lock().unwrap() = true;
                                            serde_json::json!({"blocks": []})
                                        }
                                        "com.superlogical.terminal.resize" => serde_json::json!({}),
                                        "com.superlogical.terminal.set_theme" => {
                                            themes
                                                .lock()
                                                .unwrap()
                                                .push(msg["payload"]["args"].clone());
                                            serde_json::json!({})
                                        }
                                        "data.connect" => {
                                            serde_json::json!({"ticket": ticket, "expires_in_ms": 60000})
                                        }
                                        "com.superlogical.terminal.program_status" => {
                                            serde_json::json!({
                                                "records": [{
                                                    "state": "blocked",
                                                    "kind": "permission",
                                                    "app": "claude-code",
                                                    "msg": "Allow bash?",
                                                    "updated_at": "2026-11-28T00:00:00Z"
                                                }]
                                            })
                                        }
                                        "com.superlogical.terminal.write" => {
                                            let data = msg["payload"]["args"]["data"]
                                                .as_str()
                                                .unwrap()
                                                .to_string();
                                            inputs.lock().unwrap().push(data);
                                            serde_json::json!({"bytes_written": 1})
                                        }
                                        _ => serde_json::json!({}),
                                    };
                                    let env = serde_json::json!({
                                        "type": "response",
                                        "id": id,
                                        "seq": 0,
                                        "payload": resp_payload,
                                    });
                                    send_ws_frame(&mut stream, 0x1, env.to_string().as_bytes());
                                }
                                _ => {}
                            }
                        }
                    });
                } else {
                    assert_eq!(path, "/api/data");
                    assert_eq!(proto, TERMINAL_DATA_SUBPROTOCOL);
                    let snap = snapshot_bytes.clone();
                    std::thread::spawn(move || {
                        let (op, hello) = read_ws_frame(&mut stream).unwrap();
                        assert_eq!(op, 0x2);
                        assert_eq!(hello[0], 0x01);
                        assert_eq!(&hello[1..17], &ticket_bytes);
                        let mut welcome = [0u8; 32];
                        welcome[0] = 0x81;
                        welcome[1..17].copy_from_slice(&[1u8; 16]);
                        welcome[20..24].copy_from_slice(&60_000u32.to_le_bytes());
                        welcome[24..32].copy_from_slice(&999u64.to_le_bytes());
                        send_ws_frame(&mut stream, 0x2, &welcome);

                        // Send Ghostty snapshot followed by authenticated resize APC and live VT text.
                        send_ws_frame(&mut stream, 0x2, &snap);
                        send_ws_frame(
                            &mut stream,
                            0x2,
                            b"\x1b_rex1;999;{\"type\":\"resize\",\"cols\":40,\"rows\":8}\x1b\\live-output",
                        );
                        // Keep stream open until client closes.
                        let _ = read_ws_frame(&mut stream);
                    });
                }
            }
        });

        let mut agent = AgentTerminal::start_rex(
            RexEndpoint::Unix(sock),
            "s1".into(),
            "b1".into(),
            "rui-agent-owner/repo-1".into(),
            40,
            8,
        )
        .unwrap();

        // Attaching pushes rui's active terminal theme and scheme to Rex.
        let themes = set_themes.lock().unwrap();
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0]["scheme"], "dark");
        assert!(themes[0]["background"].is_string());
        drop(themes);

        // Seeded OSC 7501 status is immediately available on the panel.
        let (records, _) = agent.program_status_snapshot();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].state, ProgramState::Blocked);
        assert_eq!(records[0].kind, Some(BlockedKind::Permission));
        assert_eq!(records[0].msg.as_deref(), Some("Allow bash?"));

        // Snapshot + live VT both render cleanly in libghostty-vt.
        wait_for_text(&mut agent, "snapshot-line");
        wait_for_text(&mut agent, "live-output");

        // Typing sends com.superlogical.terminal.write over the Rex control channel.
        agent
            .key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while written_inputs.lock().unwrap().is_empty() {
            assert!(std::time::Instant::now() < deadline, "write not received");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(*written_inputs.lock().unwrap(), vec!["y".to_string()]);

        // Dropping the terminal disowns the block in Rex (leaving it running in background).
        drop(agent);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !*disowned.lock().unwrap() {
            assert!(std::time::Instant::now() < deadline, "disown not received");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires a running local Rex server"]
    fn live_rex_server_snapshot_stream_osc7501_and_input_roundtrip() {
        use rui_core::rex_client::{RexControlClient, RexEndpoint};
        use serde_json::json;

        let endpoint = RexEndpoint::discover().expect("local Rex server not running");
        let mut control = RexControlClient::connect(&endpoint).unwrap();
        let session_label = format!("rui-live-test-{}", std::process::id());
        let created = control
            .call("session.create", Some(json!({"label": session_label})))
            .unwrap();
        let session_id = created["session_id"].as_str().unwrap().to_string();

        struct SessionCleanup {
            endpoint: RexEndpoint,
            session_id: String,
        }
        impl Drop for SessionCleanup {
            fn drop(&mut self) {
                if let Ok(mut client) = RexControlClient::connect(&self.endpoint) {
                    let _ = client.call(
                        "session.attach_all",
                        Some(json!({"event_scope": "session"})),
                    );
                    let _ = client.call(
                        "session.destroy",
                        Some(json!({"session_id": self.session_id})),
                    );
                }
            }
        }
        let _cleanup = SessionCleanup {
            endpoint: endpoint.clone(),
            session_id: session_id.clone(),
        };

        control
            .call(
                "session.attach_all",
                Some(json!({"event_scope": "session"})),
            )
            .unwrap();
        let block = control
            .call(
                "session.new_block",
                Some(json!({
                    "session_id": session_id,
                    "flavor": "com.superlogical.terminal.shell",
                    "label": "rui-agent-live-test",
                    "options": {
                        "shell": "none",
                        "command": [
                            "/bin/sh",
                            "-c",
                            "printf '\\033]7501;state=blocked:kind=permission:app=test:msg=QWxsb3c/\\033\\\\'; printf 'LIVE_READY\\n'; read line; printf 'GOT:%s\\n' \"$line\"; sleep 30"
                        ],
                        "exit": {"on_completion": false}
                    }
                })),
            )
            .unwrap();
        let block_id = block["block_id"].as_str().unwrap().to_string();

        // Wait briefly for the shell to emit its initial output & OSC 7501.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let status = control
                .block_method(
                    &session_id,
                    &block_id,
                    "com.superlogical.terminal.program_status",
                    None,
                )
                .unwrap();
            if status["records"]
                .as_array()
                .is_some_and(|records| !records.is_empty())
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "OSC 7501 status never arrived on Rex server"
            );
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        let mut agent = AgentTerminal::start_rex(
            endpoint,
            session_id,
            block_id,
            "rui-agent-live-test".into(),
            40,
            8,
        )
        .unwrap();

        let (records, _) = agent.program_status_snapshot();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].state, ProgramState::Blocked);
        assert_eq!(records[0].kind, Some(BlockedKind::Permission));
        assert_eq!(records[0].msg.as_deref(), Some("Allow?"));

        wait_for_text(&mut agent, "LIVE_READY");
        agent.paste("PING\n").unwrap();
        wait_for_text(&mut agent, "GOT:PING");
    }

    #[test]
    fn embedded_terminal_reports_active_color_scheme_for_csi_996_and_mode_2031() {
        for (mode, expected_reply) in [
            (
                crate::ui::theme::ThemeMode::Dark,
                b"\x1b[?997;1n".as_slice(),
            ),
            (
                crate::ui::theme::ThemeMode::Light,
                b"\x1b[?997;2n".as_slice(),
            ),
        ] {
            crate::ui::theme::with_mode(mode, || {
                let mut terminal = Terminal::new(20, 4).unwrap();
                let (input, writes) = mpsc::sync_channel::<Vec<u8>>(8);
                configure_embedded_terminal(
                    &mut terminal,
                    input,
                    Rc::new(RefCell::new(None)),
                    Rc::new(RefCell::new(ProgramStatusStore::default())),
                    Rc::new(Cell::new(false)),
                    Rc::new(Cell::new(true)),
                    Rc::new(Cell::new(false)),
                    Rc::new(Cell::new(None)),
                    Rc::new(Cell::new(false)),
                )
                .unwrap();

                // Mode 2031 is off initially, so no unsolicited report should be queued.
                assert!(writes.try_recv().is_err());

                // CSI ?996n query must receive the active light/dark scheme reply.
                terminal.vt_write(b"\x1b[?996n");
                assert_eq!(writes.try_recv().unwrap(), expected_reply);

                // OSC 11 query must receive the active light/dark background color.
                terminal.vt_write(b"\x1b]11;?\x07");
                let osc11_reply = writes.try_recv().unwrap();
                assert_eq!(
                    crate::ui::theme::parse_terminal_theme_reply(&osc11_reply),
                    Some(mode),
                    "osc11_reply={:?}",
                    String::from_utf8_lossy(&osc11_reply)
                );

                // When mode 2031 is enabled before attach (e.g. Rex snapshot), attach notifies.
                let mut subscribed = Terminal::new(20, 4).unwrap();
                subscribed.vt_write(b"\x1b[?2031h");
                let (input2, writes2) = mpsc::sync_channel::<Vec<u8>>(8);
                configure_embedded_terminal(
                    &mut subscribed,
                    input2,
                    Rc::new(RefCell::new(None)),
                    Rc::new(RefCell::new(ProgramStatusStore::default())),
                    Rc::new(Cell::new(false)),
                    Rc::new(Cell::new(true)),
                    Rc::new(Cell::new(false)),
                    Rc::new(Cell::new(None)),
                    Rc::new(Cell::new(false)),
                )
                .unwrap();
                assert_eq!(writes2.try_recv().unwrap(), expected_reply);
            });
        }
    }

    #[test]
    fn embedded_terminal_send_prompt_pastes_text_and_submits_enter() {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args([
            "-c",
            "printf 'READY\\n'; IFS= read -r line; printf 'RECV:%s\\n' \"$line\"; sleep 5",
        ]);
        let mut agent =
            AgentTerminal::start(command, "rui-agent-owner/repo-1".into(), 60, 8).unwrap();
        wait_for_text(&mut agent, "READY");

        agent.send_prompt("hello from rui\n").unwrap();
        wait_for_text(&mut agent, "RECV:hello from rui");
        assert!(agent.send_prompt("   \n").is_err());
    }
}
