use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub(crate) fn textarea_text(ta: &TextArea) -> String {
    ta.lines().join("\n")
}

pub(crate) fn textarea_is_empty(ta: &TextArea) -> bool {
    ta.lines().iter().all(|l| l.is_empty())
}

pub(crate) fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

pub(crate) fn textarea_set(ta: &mut TextArea<'static>, text: &str) {
    let text = normalize_newlines(text);
    *ta = TextArea::new(text.split('\n').map(String::from).collect());
}

/// Returns true if the key event requests a newline (any modified `Enter`, or `Ctrl+J` / `Ctrl+M`).
///
/// Whether `Shift+Enter` arrives with modifiers depends on the terminal; where it does not,
/// it is indistinguishable from a plain `Enter` submit. `Ctrl+J` / `Ctrl+M` send raw control
/// bytes and work reliably everywhere as a fallback.
pub(crate) fn is_newline_key(key: KeyEvent) -> bool {
    match key.code {
        KeyCode::Enter => !key.modifiers.is_empty(),
        KeyCode::Char(c) if matches!(c.to_ascii_lowercase(), 'j' | 'm') => {
            key.modifiers == KeyModifiers::CONTROL
                || key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
        }
        _ => false,
    }
}

pub(crate) fn comment_draft_key(target: &CommentTarget) -> Option<String> {
    match target {
        CommentTarget::None => None,
        CommentTarget::PrLevel => Some("pr".to_string()),
        CommentTarget::File { path } => Some(format!("file:{path}")),
        CommentTarget::Line {
            path, line, side, ..
        } => Some(format!("line:{path}:{line}:{side}")),
        CommentTarget::Reply { comment_id } => Some(format!("reply:{comment_id}")),
    }
}

pub(crate) fn thread_matches_line(
    thread: &CommentThread,
    dl: &DiffLine,
    old_line: u64,
    new_line: u64,
) -> bool {
    let target = if thread.side == "LEFT" {
        thread.original_line
    } else {
        thread.line
    };
    let current = match dl {
        DiffLine::Added(_) | DiffLine::Context(_) => Some(new_line),
        DiffLine::Removed(_) => Some(old_line),
        _ => return false,
    };
    target == current
}

const LGTM_EMOJIS: &[&str] = &[
    "👍", "🎉", "🚀", "✨", "🙌", "👏", "💯", "🔥", "🥳", "🎊", "🌟", "💪", "🤝", "👌", "🫡", "🫶",
    "💚", "✅", "🏆", "🎯", "⚡", "🌈", "☀️", "🍀", "💎", "🚢", "🛸", "🎸", "🥂", "😎",
];

pub(crate) fn lgtm_message() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos() as usize;
    let idx = nanos % LGTM_EMOJIS.len();
    format!("LGTM {}", LGTM_EMOJIS[idx])
}

pub(crate) fn pending_matches_line(
    pc: &PendingReviewComment,
    dl: &DiffLine,
    old_line: u64,
    new_line: u64,
) -> bool {
    match dl {
        DiffLine::Added(_) | DiffLine::Context(_) => {
            pc.side == "RIGHT" && pc.line == Some(new_line)
        }
        DiffLine::Removed(_) => pc.side == "LEFT" && pc.line == Some(old_line),
        _ => false,
    }
}

#[cfg(not(test))]
pub(crate) fn command_exists(command: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| is_executable_file(&dir.join(command)))
    })
}

#[cfg(not(test))]
fn is_executable_file(path: &std::path::Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        std::fs::metadata(path)
            .map(|meta| meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// `pbcopy` first so a `pbcopy` wrapper on Linux keeps working.
fn clipboard_program(
    on_path: impl Fn(&str) -> bool,
    wayland: bool,
) -> Option<(&'static str, &'static [&'static str])> {
    if on_path("pbcopy") {
        Some(("pbcopy", &[]))
    } else if wayland && on_path("wl-copy") {
        Some(("wl-copy", &[]))
    } else if on_path("xclip") {
        Some(("xclip", &["-selection", "clipboard"]))
    } else if on_path("xsel") {
        Some(("xsel", &["--clipboard", "--input"]))
    } else {
        None
    }
}

/// `open` first so an `open` wrapper on Linux keeps working.
fn browser_opener(on_path: impl Fn(&str) -> bool) -> Option<&'static str> {
    ["open", "xdg-open"]
        .into_iter()
        .find(|command| on_path(command))
}

fn clipboard_command() -> Option<std::process::Command> {
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
        let (program, args) = clipboard_program(command_exists, wayland)?;
        let mut command = std::process::Command::new(program);
        command.args(args);
        Some(command)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipboardStrategy {
    Osc52Only,
    LocalAndOsc52,
    LocalWithOsc52Fallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UrlOpenStrategy {
    Browser,
    Clipboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenUrlOutcome {
    Opened,
    #[cfg_attr(test, allow(dead_code))]
    CopiedToClipboard,
    Unavailable,
}

fn is_remote_ssh_env(env: impl Fn(&str) -> Option<String>) -> bool {
    ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .into_iter()
        .any(|name| env(name).is_some_and(|value| !value.is_empty()))
}

fn is_rex_session_env(env: impl Fn(&str) -> Option<String>) -> bool {
    ["REX_BLOCK", "REX_SESSION"]
        .into_iter()
        .any(|name| env(name).is_some_and(|value| !value.is_empty()))
}

fn select_clipboard_strategy(is_ssh: bool, is_rex: bool) -> ClipboardStrategy {
    if is_ssh {
        ClipboardStrategy::Osc52Only
    } else if is_rex {
        ClipboardStrategy::LocalAndOsc52
    } else {
        ClipboardStrategy::LocalWithOsc52Fallback
    }
}

fn select_url_open_strategy(is_ssh: bool, has_browser_opener: bool) -> UrlOpenStrategy {
    if !is_ssh && has_browser_opener {
        UrlOpenStrategy::Browser
    } else {
        UrlOpenStrategy::Clipboard
    }
}

pub(crate) fn encode_osc52_clipboard(text: &str, in_tmux: bool) -> Vec<u8> {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let seq = format!("\x1b]52;c;{encoded}\x07").into_bytes();
    crate::rex_status::wrap_for_tmux(seq, in_tmux)
}

#[cfg(not(test))]
fn write_osc52_clipboard(text: &str, in_tmux: bool) -> bool {
    use std::io::Write;
    let bytes = encode_osc52_clipboard(text, in_tmux);
    let mut out = std::io::stdout().lock();
    out.write_all(&bytes).and_then(|_| out.flush()).is_ok()
}

#[cfg(not(test))]
fn run_local_clipboard_command(text: &str) -> bool {
    use std::io::Write;
    let Some(mut command) = clipboard_command() else {
        return false;
    };
    // The child's output would be drawn over the TUI, so discard it.
    let Ok(mut child) = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let written = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
    let succeeded = child.wait().is_ok_and(|status| status.success());
    written && succeeded
}

/// No-ops under `cfg(test)` so unit tests never overwrite the clipboard.
pub(crate) fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(test)]
    {
        let _ = text;
        false
    }
    #[cfg(not(test))]
    {
        let env = |name: &str| std::env::var(name).ok();
        let in_tmux = std::env::var_os("TMUX").is_some_and(|value| !value.is_empty());
        match select_clipboard_strategy(is_remote_ssh_env(env), is_rex_session_env(env)) {
            ClipboardStrategy::Osc52Only => write_osc52_clipboard(text, in_tmux),
            ClipboardStrategy::LocalAndOsc52 => {
                let osc52 = write_osc52_clipboard(text, in_tmux);
                let local = run_local_clipboard_command(text);
                osc52 || local
            }
            ClipboardStrategy::LocalWithOsc52Fallback => {
                run_local_clipboard_command(text) || write_osc52_clipboard(text, in_tmux)
            }
        }
    }
}

/// Whether `url` is safe to pass to an external opener. URLs come from PR
/// comments, so anything else could be a local app or a command-line option.
pub(crate) fn is_web_url(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Open an http(s) URL with the OS default handler, or copy it via OSC 52
/// when running inside an SSH session or without a local browser opener.
/// No-ops under `cfg(test)` so unit tests never launch a browser.
pub(crate) fn open_in_browser(url: &str) -> OpenUrlOutcome {
    if !is_web_url(url) {
        return OpenUrlOutcome::Unavailable;
    }
    #[cfg(test)]
    {
        let _ = url;
        OpenUrlOutcome::Opened
    }
    #[cfg(not(test))]
    {
        let is_ssh = is_remote_ssh_env(|name| std::env::var(name).ok());
        let opener = browser_opener(command_exists);
        match select_url_open_strategy(is_ssh, opener.is_some()) {
            UrlOpenStrategy::Browser => {
                let Some(opener) = opener else {
                    return OpenUrlOutcome::Unavailable;
                };
                if let Ok(mut child) = std::process::Command::new(opener)
                    .arg(url)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    OpenUrlOutcome::Opened
                } else if copy_to_clipboard(url) {
                    OpenUrlOutcome::CopiedToClipboard
                } else {
                    OpenUrlOutcome::Unavailable
                }
            }
            UrlOpenStrategy::Clipboard => {
                if copy_to_clipboard(url) {
                    OpenUrlOutcome::CopiedToClipboard
                } else {
                    OpenUrlOutcome::Unavailable
                }
            }
        }
    }
}

/// Display label for a configured Markdown URL opener (the program basename).
pub(crate) fn markdown_opener_label(command: &[String]) -> Option<String> {
    let program = command.first().filter(|value| !value.is_empty())?;
    let name = std::path::Path::new(program)
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or(program.as_str());
    Some(name.to_string())
}

/// Build `(program, args)` for opening `url` with a configured Markdown opener.
/// Replaces `{url}` placeholders if present, otherwise appends `url`.
pub(crate) fn markdown_opener_command_args(
    command: &[String],
    url: &str,
) -> Option<(String, Vec<String>)> {
    let program = command.first().filter(|value| !value.is_empty())?.clone();
    let mut replaced = false;
    let mut args = Vec::with_capacity(command.len());
    for arg in &command[1..] {
        if arg.contains("{url}") {
            replaced = true;
            args.push(arg.replace("{url}", url));
        } else {
            args.push(arg.clone());
        }
    }
    if !replaced {
        args.push(url.to_string());
    }
    Some((program, args))
}

/// Open a Markdown URL with the configured `[tools].markdown_opener` command.
/// No-ops under `cfg(test)`.
pub(crate) fn open_with_markdown_opener(command: &[String], url: &str) {
    if !is_web_url(url) {
        return;
    }
    let Some((program, args)) = markdown_opener_command_args(command, url) else {
        return;
    };
    #[cfg(test)]
    {
        let _ = (program, args);
    }
    #[cfg(not(test))]
    {
        if let Ok(mut child) = std::process::Command::new(&program)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

fn editor_basename(program: &str) -> String {
    let name = std::path::Path::new(program)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(program)
        .to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

/// Resolve the editor command (`program`, `args`) in precedence order:
/// `[tools].editor` → explicit `waku.command.editor` → `$VISUAL` → `$EDITOR` → `vi`.
pub(crate) fn resolve_editor_command_with_env(
    configured: &[String],
    waku_override: Option<(String, Vec<String>)>,
    env: impl Fn(&str) -> Option<String>,
) -> anyhow::Result<(String, Vec<String>)> {
    if let Some((program, args)) = configured.split_first()
        && !program.is_empty()
    {
        return Ok((program.clone(), args.to_vec()));
    }
    if let Some(command) = waku_override {
        return Ok(command);
    }
    for var in ["VISUAL", "EDITOR"] {
        if let Some(raw) = env(var)
            && !raw.trim().is_empty()
        {
            let argv = crate::config::parse_command_line(&raw)
                .map_err(|error| anyhow::anyhow!("Invalid ${var}: {error}"))?;
            if let Some((program, args)) = argv.split_first()
                && !program.is_empty()
            {
                return Ok((program.clone(), args.to_vec()));
            }
        }
    }
    Ok(("vi".to_string(), Vec::new()))
}

pub(crate) fn resolve_editor_command(
    configured: &[String],
    waku_override: Option<(String, Vec<String>)>,
) -> anyhow::Result<(String, Vec<String>)> {
    resolve_editor_command_with_env(configured, waku_override, |name| std::env::var(name).ok())
}

/// Resolve the foreground agent command (`program`, `args`) in precedence order:
/// `[tools].agent` → explicit `waku.command.agent` → `claude`.
pub(crate) fn resolve_agent_command(
    configured: &[String],
    waku_override: Option<(String, Vec<String>)>,
) -> (String, Vec<String>) {
    if let Some((program, args)) = configured.split_first()
        && !program.is_empty()
    {
        return (program.clone(), args.to_vec());
    }
    if let Some(command) = waku_override {
        return command;
    }
    ("claude".to_string(), Vec::new())
}

/// Build argv (excluding program) to edit a temporary scratch file without a line number.
pub(crate) fn editor_scratch_args(
    base_args: &[String],
    file_path: &std::path::Path,
) -> Vec<std::ffi::OsString> {
    let mut replaced_file = false;
    let file_str = file_path.to_string_lossy();
    let mut args = Vec::with_capacity(base_args.len() + 1);
    for arg in base_args {
        if arg == "{file}" {
            replaced_file = true;
            args.push(file_path.as_os_str().to_os_string());
        } else if arg.contains("{file}") || arg.contains("{line}") {
            if arg.contains("{file}") {
                replaced_file = true;
            }
            args.push(std::ffi::OsString::from(
                arg.replace("{file}", &file_str).replace("{line}", "1"),
            ));
        } else {
            args.push(std::ffi::OsString::from(arg));
        }
    }
    if !replaced_file {
        args.push(file_path.as_os_str().to_os_string());
    }
    args
}

/// Build argv (excluding program) to open `file_path` at `line` in `program`.
pub(crate) fn editor_file_open_args(
    program: &str,
    base_args: &[String],
    file_path: &std::path::Path,
    line: u64,
) -> Vec<std::ffi::OsString> {
    let line_str = line.to_string();
    let file_str = file_path.to_string_lossy();
    let has_placeholder = base_args
        .iter()
        .any(|arg| arg.contains("{file}") || arg.contains("{line}"));
    if has_placeholder {
        let mut replaced_file = false;
        let mut args = Vec::with_capacity(base_args.len() + 1);
        for arg in base_args {
            if arg == "{file}" {
                replaced_file = true;
                args.push(file_path.as_os_str().to_os_string());
            } else if arg.contains("{file}") || arg.contains("{line}") {
                if arg.contains("{file}") {
                    replaced_file = true;
                }
                args.push(std::ffi::OsString::from(
                    arg.replace("{file}", &file_str)
                        .replace("{line}", &line_str),
                ));
            } else {
                args.push(std::ffi::OsString::from(arg));
            }
        }
        if !replaced_file {
            args.push(file_path.as_os_str().to_os_string());
        }
        return args;
    }

    let mut args: Vec<std::ffi::OsString> =
        base_args.iter().map(std::ffi::OsString::from).collect();
    match editor_basename(program).as_str() {
        "code" | "code-insiders" | "codium" | "cursor" | "windsurf" => {
            if !base_args.iter().any(|arg| arg == "--goto" || arg == "-g") {
                args.push(std::ffi::OsString::from("--goto"));
            }
            let mut target = file_path.as_os_str().to_os_string();
            target.push(format!(":{line}"));
            args.push(target);
        }
        "zed" | "hx" | "helix" | "subl" | "sublime_text" | "mate" | "fleet" | "goland" | "idea"
        | "rustrover" | "pycharm" | "webstorm" => {
            let mut target = file_path.as_os_str().to_os_string();
            target.push(format!(":{line}"));
            args.push(target);
        }
        _ => {
            args.push(std::ffi::OsString::from(format!("+{line}")));
            args.push(file_path.as_os_str().to_os_string());
        }
    }
    args
}

pub(crate) fn keyboard_enhancement_flags() -> crossterm::event::KeyboardEnhancementFlags {
    use crossterm::event::KeyboardEnhancementFlags;
    // Omit REPORT_ALL_KEYS_AS_ESCAPE_CODES. IME commits need associated text,
    // and crossterm 0.28 does not turn that field into KeyCode::Char.
    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
        | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
}

pub(crate) fn push_keyboard_enhancement() {
    use crossterm::event::{
        EnableBracketedPaste, EnableMouseCapture, PushKeyboardEnhancementFlags,
    };
    let _ = crossterm::execute!(
        std::io::stdout(),
        EnableMouseCapture,
        EnableBracketedPaste,
        PushKeyboardEnhancementFlags(keyboard_enhancement_flags())
    );
}

pub(crate) fn pop_keyboard_enhancement() {
    use crossterm::event::{
        DisableBracketedPaste, DisableMouseCapture, PopKeyboardEnhancementFlags,
    };
    let _ = crossterm::execute!(
        std::io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste,
        PopKeyboardEnhancementFlags
    );
}

static TERMINAL_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Buffers terminal output for an entire frame so synchronized updates
/// (`BeginSynchronizedUpdate` … `EndSynchronizedUpdate`) reach stdout in a
/// single write and flush, even when `terminal.clear()` flushes mid-frame.
pub(crate) struct FrameBufferWriter<W: std::io::Write> {
    inner: W,
    buffer: Vec<u8>,
    buffering: std::rc::Rc<std::cell::Cell<bool>>,
}

impl<W: std::io::Write> FrameBufferWriter<W> {
    fn new(inner: W, buffering: std::rc::Rc<std::cell::Cell<bool>>) -> Self {
        Self {
            inner,
            buffer: Vec::with_capacity(64 * 1024),
            buffering,
        }
    }

    fn drain_buffer(&mut self) -> std::io::Result<()> {
        if !self.buffer.is_empty() {
            let write_result = self.inner.write_all(&self.buffer);
            self.buffer.clear();
            write_result?;
        }
        Ok(())
    }
}

impl<W: std::io::Write> std::io::Write for FrameBufferWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.buffering.get() {
            self.buffer.extend_from_slice(buf);
            Ok(buf.len())
        } else {
            self.drain_buffer()?;
            self.inner.write(buf)
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.buffering.get() {
            Ok(())
        } else {
            self.drain_buffer()?;
            self.inner.flush()
        }
    }
}

pub(crate) struct BufferedTerminal<W: std::io::Write> {
    terminal: ratatui::Terminal<ratatui::backend::CrosstermBackend<FrameBufferWriter<W>>>,
    buffering: std::rc::Rc<std::cell::Cell<bool>>,
}

impl<W: std::io::Write> BufferedTerminal<W> {
    pub(crate) fn new(writer: W) -> std::io::Result<Self> {
        let buffering = std::rc::Rc::new(std::cell::Cell::new(false));
        let backend = ratatui::backend::CrosstermBackend::new(FrameBufferWriter::new(
            writer,
            std::rc::Rc::clone(&buffering),
        ));
        Ok(Self {
            terminal: ratatui::Terminal::new(backend)?,
            buffering,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_options(
        writer: W,
        options: ratatui::TerminalOptions,
    ) -> std::io::Result<Self> {
        let buffering = std::rc::Rc::new(std::cell::Cell::new(false));
        let backend = ratatui::backend::CrosstermBackend::new(FrameBufferWriter::new(
            writer,
            std::rc::Rc::clone(&buffering),
        ));
        Ok(Self {
            terminal: ratatui::Terminal::with_options(backend, options)?,
            buffering,
        })
    }

    pub(crate) fn begin_frame(&mut self) {
        self.buffering.set(true);
    }

    pub(crate) fn finish_frame(&mut self) -> std::io::Result<()> {
        use std::io::Write;
        self.buffering.set(false);
        self.terminal.backend_mut().flush()
    }
}

impl<W: std::io::Write> std::ops::Deref for BufferedTerminal<W> {
    type Target = ratatui::Terminal<ratatui::backend::CrosstermBackend<FrameBufferWriter<W>>>;

    fn deref(&self) -> &Self::Target {
        &self.terminal
    }
}

impl<W: std::io::Write> std::ops::DerefMut for BufferedTerminal<W> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.terminal
    }
}

pub(crate) type AppTerminal = BufferedTerminal<std::io::Stdout>;

/// Enters raw mode, the alternate screen, and rui's input modes.
///
/// Built by hand instead of `ratatui::init`, which installs a panic hook on
/// every call: resuming after `$EDITOR` would grow the hook chain, and its
/// restore would leave the alternate screen before the keyboard flags are
/// popped, popping the main screen's flags instead.
pub(crate) fn enter_terminal() -> std::io::Result<AppTerminal> {
    crossterm::terminal::enable_raw_mode()?;
    TERMINAL_ACTIVE.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Err(err) =
        crossterm::execute!(std::io::stdout(), crossterm::terminal::EnterAlternateScreen)
    {
        leave_terminal();
        return Err(err);
    }
    push_keyboard_enhancement();
    match BufferedTerminal::new(std::io::stdout()) {
        Ok(terminal) => Ok(terminal),
        Err(err) => {
            leave_terminal();
            Err(err)
        }
    }
}

/// Undoes `enter_terminal` in reverse order. A no-op when the terminal is not
/// entered, so the panic hook and the cleanup guard can both call it.
pub(crate) fn leave_terminal() {
    if !TERMINAL_ACTIVE.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    crate::rex_status::notify_terminal_left(&mut std::io::stdout().lock());
    crate::rex_resume::notify_terminal_left();
    pop_keyboard_enhancement();
    ratatui::restore();
}

/// `panic = "abort"` skips Drop, so the terminal is restored from the hook.
/// In unwind builds, only restore when the UI thread itself panics so a caught
/// panic inside a background worker cannot tear down the live TUI.
pub(crate) fn install_terminal_panic_hook() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    let ui_thread = std::thread::current().id();
    INSTALLED.call_once(|| {
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if cfg!(panic = "abort") || std::thread::current().id() == ui_thread {
                leave_terminal();
            }
            default_hook(info);
        }));
    });
}

pub(crate) fn drain_stale_events() {
    use std::time::Duration;
    while crossterm::event::poll(Duration::from_millis(10)).unwrap_or(false) {
        let _ = crossterm::event::read();
    }
}

pub(crate) use rui_core::review::pending_review_comment_from_target;

pub(crate) fn format_comment_prompt(target: &CommentTarget, body: &str) -> Option<String> {
    let pending = pending_review_comment_from_target(target, body.to_string())?;

    format_pending_comment_prompt(&pending)
}

fn format_pending_comment_prompt(comment: &PendingReviewComment) -> Option<String> {
    if comment.path.is_empty() || comment.in_reply_to.is_some() {
        return None;
    }

    let location = match (comment.start_line, comment.line) {
        (Some(start), Some(line)) => format!("@{}:{start}-{line}", comment.path),
        (None, Some(line)) => format!("@{}:{line}", comment.path),
        (_, None) => format!("@{}", comment.path),
    };
    Some(format!("{location}\n\n{}", comment.body))
}

pub(crate) fn format_pending_comment_prompts(comments: &[PendingReviewComment]) -> Option<String> {
    let prompts = comments
        .iter()
        .filter_map(format_pending_comment_prompt)
        .collect::<Vec<_>>();
    (!prompts.is_empty()).then(|| prompts.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn keyboard_enhancement_flags_leave_legacy_utf8_for_ime() {
        use crossterm::Command;
        use crossterm::event::{KeyboardEnhancementFlags, PushKeyboardEnhancementFlags};

        let flags = keyboard_enhancement_flags();
        assert_eq!(flags.bits(), 7);
        assert_eq!(
            flags.bits() & KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES.bits(),
            0
        );

        let mut ansi = String::new();
        PushKeyboardEnhancementFlags(flags)
            .write_ansi(&mut ansi)
            .expect("ansi write");
        assert_eq!(ansi, "\x1b[>7u");
    }

    #[test]
    fn only_web_urls_are_handed_to_external_openers() {
        assert!(is_web_url("https://github.com/o/r/pull/1"));
        assert!(is_web_url("HTTP://example.com/a"));
        // A leading `-` would be parsed as an option by `open` / `mo`.
        assert!(!is_web_url("-a Calculator"));
        assert!(!is_web_url("file:///etc/passwd"));
        assert!(!is_web_url("/Applications/Calculator.app"));
        assert!(!is_web_url(""));
    }

    #[test]
    fn unit_tests_do_not_use_the_system_clipboard() {
        assert!(clipboard_command().is_none());
    }

    fn on_path(available: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |command| available.contains(&command)
    }

    #[test]
    fn clipboard_prefers_pbcopy_then_falls_back_to_linux_tools() {
        let all = &["pbcopy", "wl-copy", "xclip", "xsel"];
        type ClipboardCase = (
            &'static [&'static str],
            bool,
            Option<(&'static str, &'static [&'static str])>,
        );
        let cases: [ClipboardCase; 7] = [
            (all, true, Some(("pbcopy", &[]))),
            (&["wl-copy", "xclip", "xsel"], true, Some(("wl-copy", &[]))),
            (
                &["wl-copy", "xclip", "xsel"],
                false,
                Some(("xclip", &["-selection", "clipboard"])),
            ),
            (
                &["xclip", "xsel"],
                true,
                Some(("xclip", &["-selection", "clipboard"])),
            ),
            (
                &["xsel"],
                false,
                Some(("xsel", &["--clipboard", "--input"])),
            ),
            (&["wl-copy"], false, None),
            (&[], true, None),
        ];
        for (available, wayland, expected) in cases {
            assert_eq!(
                clipboard_program(on_path(available), wayland),
                expected,
                "available={available:?} wayland={wayland}"
            );
        }
    }

    #[test]
    fn browser_opener_prefers_open_then_xdg_open() {
        assert_eq!(browser_opener(on_path(&["open", "xdg-open"])), Some("open"));
        assert_eq!(browser_opener(on_path(&["xdg-open"])), Some("xdg-open"));
        assert_eq!(browser_opener(on_path(&[])), None);
    }

    fn make_hunk(header: &str, lines: Vec<DiffLine>) -> DiffHunk {
        DiffHunk {
            header: header.to_string(),
            lines,
        }
    }

    #[test]
    fn format_comment_prompt_supports_line_and_file_targets() {
        let cases = [
            (
                CommentTarget::Line {
                    path: "src/app/mod.rs".to_string(),
                    line: 123,
                    side: "RIGHT".to_string(),
                    start_line: None,
                    start_side: None,
                },
                "この部分をリファクタリングしてほしい",
                Some("@src/app/mod.rs:123\n\nこの部分をリファクタリングしてほしい"),
            ),
            (
                CommentTarget::Line {
                    path: "src/app/mod.rs".to_string(),
                    line: 125,
                    side: "RIGHT".to_string(),
                    start_line: Some(120),
                    start_side: Some("RIGHT".to_string()),
                },
                "この部分をリファクタリングしてほしい",
                Some("@src/app/mod.rs:120-125\n\nこの部分をリファクタリングしてほしい"),
            ),
            (
                CommentTarget::File {
                    path: "src/app/mod.rs".to_string(),
                },
                "このファイルについてのコメント",
                Some("@src/app/mod.rs\n\nこのファイルについてのコメント"),
            ),
            (CommentTarget::None, "test", None),
            (CommentTarget::Reply { comment_id: 1 }, "test", None),
        ];

        for (target, body, expected) in cases {
            assert_eq!(format_comment_prompt(&target, body).as_deref(), expected);
        }
    }

    #[test]
    fn format_pending_comment_prompts_joins_file_and_line_comments() {
        let comments = vec![
            PendingReviewComment {
                id: 0,
                path: "src/app.rs".to_string(),
                line: Some(12),
                side: "RIGHT".to_string(),
                body: "Fix this branch".to_string(),
                start_line: None,
                start_side: None,
                in_reply_to: None,
            },
            PendingReviewComment {
                id: 0,
                path: "src/lib.rs".to_string(),
                line: None,
                side: String::new(),
                body: "Please keep this file small".to_string(),
                start_line: None,
                start_side: None,
                in_reply_to: None,
            },
        ];

        assert_eq!(
            format_pending_comment_prompts(&comments).as_deref(),
            Some("@src/app.rs:12\n\nFix this branch\n\n@src/lib.rs\n\nPlease keep this file small")
        );
    }

    #[test]
    fn expanded_context_range_uses_new_side_offsets_after_additions() {
        let hunks = vec![
            make_hunk(
                "@@ -1,1 +1,2 @@",
                vec![
                    DiffLine::Context("keep".to_string()),
                    DiffLine::Added("added".to_string()),
                ],
            ),
            make_hunk(
                "@@ -10,1 +11,1 @@",
                vec![DiffLine::Context("tail".to_string())],
            ),
        ];

        let range = expanded_context_range(&hunks, 1).unwrap();
        assert_eq!(range.old_start, 2);
        assert_eq!(range.new_start, 3);
        assert_eq!(range.count, 8);
    }

    #[test]
    fn expanded_context_window_starts_from_lines_closest_to_hunk() {
        let hunks = vec![
            make_hunk(
                "@@ -1,1 +1,1 @@",
                vec![DiffLine::Context("keep".to_string())],
            ),
            make_hunk(
                "@@ -20,1 +20,1 @@",
                vec![DiffLine::Context("tail".to_string())],
            ),
        ];

        let range = expanded_context_window(&hunks, 1, 10).unwrap();
        assert_eq!(range.old_start, 10);
        assert_eq!(range.new_start, 10);
        assert_eq!(range.count, 10);
    }

    #[test]
    fn is_newline_key_accepts_ctrl_shift_j_after_key_normalization() {
        assert!(is_newline_key(KeyEvent::new(
            KeyCode::Char('J'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        )));
        assert!(is_newline_key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::CONTROL,
        )));
        assert!(is_newline_key(KeyEvent::new(
            KeyCode::Char('j'),
            KeyModifiers::CONTROL,
        )));
        assert!(is_newline_key(KeyEvent::new(
            KeyCode::Char('m'),
            KeyModifiers::CONTROL,
        )));
        assert!(!is_newline_key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )));
    }

    #[test]
    fn lru_cache_updates_and_evicts_as_expected() {
        let mut cache: LruCache<u32, String> = LruCache::new(2);

        cache.insert(1, "a".into());
        cache.insert(2, "b".into());
        assert_eq!(cache.get(&1), Some(&"a".to_string()));

        cache.insert(1, "updated".into());
        assert_eq!(cache.get(&1), Some(&"updated".to_string()));

        cache.insert(3, "c".into());
        assert_eq!(cache.get(&1), Some(&"updated".to_string()));
        assert!(cache.get(&2).is_none());
        assert_eq!(cache.get(&3), Some(&"c".to_string()));
        assert!(cache.get(&4).is_none());
    }

    #[test]
    fn resolve_editor_command_follows_config_waku_visual_editor_vi_precedence() {
        let env_both = |name: &str| match name {
            "VISUAL" => Some("code --wait".to_string()),
            "EDITOR" => Some("nvim -u NONE".to_string()),
            _ => None,
        };
        let env_editor_only = |name: &str| match name {
            "EDITOR" => Some("nvim -u NONE".to_string()),
            _ => None,
        };
        let env_none = |_: &str| None;

        assert_eq!(
            resolve_editor_command_with_env(
                &["hx".into(), "--config".into(), "c.toml".into()],
                Some(("vim".into(), vec![])),
                env_both,
            )
            .unwrap(),
            ("hx".into(), vec!["--config".into(), "c.toml".into()])
        );
        assert_eq!(
            resolve_editor_command_with_env(&[], Some(("nvim".into(), vec![])), env_both).unwrap(),
            ("nvim".into(), vec![])
        );
        assert_eq!(
            resolve_editor_command_with_env(&[], None, env_both).unwrap(),
            ("code".into(), vec!["--wait".into()])
        );
        assert_eq!(
            resolve_editor_command_with_env(&[], None, env_editor_only).unwrap(),
            ("nvim".into(), vec!["-u".into(), "NONE".into()])
        );
        assert_eq!(
            resolve_editor_command_with_env(&[], None, env_none).unwrap(),
            ("vi".into(), vec![])
        );
    }

    #[test]
    fn resolve_agent_command_prefers_config_then_waku_then_claude() {
        assert_eq!(
            resolve_agent_command(
                &["codex".into(), "--full-auto".into()],
                Some(("claude".into(), vec![]))
            ),
            ("codex".into(), vec!["--full-auto".into()])
        );
        assert_eq!(
            resolve_agent_command(&[], Some(("opencode".into(), vec![]))),
            ("opencode".into(), vec![])
        );
        assert_eq!(resolve_agent_command(&[], None), ("claude".into(), vec![]));
    }

    #[test]
    fn editor_file_open_args_adapts_line_jump_syntax_per_editor() {
        let file = std::path::Path::new("/tmp/src/lib.rs");

        assert_eq!(
            editor_file_open_args("nvim", &[], file, 42),
            ["+42", "/tmp/src/lib.rs"]
                .map(std::ffi::OsString::from)
                .to_vec()
        );
        assert_eq!(
            editor_file_open_args("/usr/local/bin/code", &["--wait".into()], file, 42),
            ["--wait", "--goto", "/tmp/src/lib.rs:42"]
                .map(std::ffi::OsString::from)
                .to_vec()
        );
        assert_eq!(
            editor_file_open_args("cursor", &["-g".into()], file, 42),
            ["-g", "/tmp/src/lib.rs:42"]
                .map(std::ffi::OsString::from)
                .to_vec()
        );
        assert_eq!(
            editor_file_open_args("hx", &[], file, 42),
            ["/tmp/src/lib.rs:42"]
                .map(std::ffi::OsString::from)
                .to_vec()
        );
        assert_eq!(
            editor_file_open_args("zed", &[], file, 42),
            ["/tmp/src/lib.rs:42"]
                .map(std::ffi::OsString::from)
                .to_vec()
        );
        assert_eq!(
            editor_file_open_args(
                "my-editor",
                &["--line={line}".into(), "{file}".into()],
                file,
                42
            ),
            ["--line=42", "/tmp/src/lib.rs"]
                .map(std::ffi::OsString::from)
                .to_vec()
        );
    }

    #[test]
    fn editor_scratch_args_supports_extra_flags_and_placeholders() {
        let file = std::path::Path::new("/tmp/rui-comment.md");
        assert_eq!(
            editor_scratch_args(&["--wait".into()], file),
            ["--wait", "/tmp/rui-comment.md"]
                .map(std::ffi::OsString::from)
                .to_vec()
        );
        assert_eq!(
            editor_scratch_args(&["--file".into(), "{file}".into()], file),
            ["--file", "/tmp/rui-comment.md"]
                .map(std::ffi::OsString::from)
                .to_vec()
        );
    }

    #[test]
    fn markdown_opener_builds_label_and_args_with_optional_url_placeholder() {
        assert_eq!(markdown_opener_label(&[]), None);
        assert_eq!(
            markdown_opener_label(&["/usr/local/bin/mo".into(), "--open".into()]).as_deref(),
            Some("mo")
        );
        assert_eq!(
            markdown_opener_command_args(
                &[
                    "mo".into(),
                    "--target".into(),
                    "rui".into(),
                    "--open".into()
                ],
                "https://github.com/o/r/blob/main/README.md"
            ),
            Some((
                "mo".into(),
                vec![
                    "--target".into(),
                    "rui".into(),
                    "--open".into(),
                    "https://github.com/o/r/blob/main/README.md".into(),
                ]
            ))
        );
        assert_eq!(
            markdown_opener_command_args(
                &["viewer".into(), "--url={url}".into(), "--focus".into()],
                "https://github.com/o/r/blob/main/README.md"
            ),
            Some((
                "viewer".into(),
                vec![
                    "--url=https://github.com/o/r/blob/main/README.md".into(),
                    "--focus".into(),
                ]
            ))
        );
    }

    #[test]
    fn osc52_clipboard_encodes_utf8_and_wraps_in_tmux_passthrough() {
        let plain = encode_osc52_clipboard("コピー", false);
        assert_eq!(plain, b"\x1b]52;c;44Kz44OU44O8\x07");

        let tmux = encode_osc52_clipboard("コピー", true);
        assert_eq!(tmux, b"\x1bPtmux;\x1b\x1b]52;c;44Kz44OU44O8\x07\x1b\\");
    }

    #[test]
    fn clipboard_and_url_open_strategies_adapt_to_ssh_and_rex_sessions() {
        assert!(!is_remote_ssh_env(|_| None));
        assert!(is_remote_ssh_env(|name| {
            (name == "SSH_CONNECTION").then(|| "10.0.0.1 12345 10.0.0.2 22".to_string())
        }));
        assert!(is_rex_session_env(|name| {
            (name == "REX_BLOCK").then(|| "block:1".to_string())
        }));

        assert_eq!(
            select_clipboard_strategy(true, false),
            ClipboardStrategy::Osc52Only
        );
        assert_eq!(
            select_clipboard_strategy(true, true),
            ClipboardStrategy::Osc52Only
        );
        assert_eq!(
            select_clipboard_strategy(false, true),
            ClipboardStrategy::LocalAndOsc52
        );
        assert_eq!(
            select_clipboard_strategy(false, false),
            ClipboardStrategy::LocalWithOsc52Fallback
        );

        assert_eq!(
            select_url_open_strategy(false, true),
            UrlOpenStrategy::Browser
        );
        assert_eq!(
            select_url_open_strategy(true, true),
            UrlOpenStrategy::Clipboard
        );
        assert_eq!(
            select_url_open_strategy(false, false),
            UrlOpenStrategy::Clipboard
        );
    }

    #[test]
    fn lgtm_message_uses_builtin_emojis() {
        let msg = lgtm_message();
        let emoji = msg
            .strip_prefix("LGTM ")
            .expect("lgtm_message should start with 'LGTM '");
        assert!(LGTM_EMOJIS.contains(&emoji), "unexpected emoji: {emoji}");
    }
}
