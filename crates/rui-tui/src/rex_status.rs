use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::config::ProgramStatusMode;

pub(crate) const APP_ID: &str = "rui";
pub(crate) const MSG_MAX_CHARS: usize = 120;
pub(crate) const MSG_MAX_BYTES: usize = 2048;
pub(crate) const TITLE_MAX_CHARS: usize = 96;
pub(crate) const TITLE_MAX_BYTES: usize = 192;
pub(crate) const APP_MAX_BYTES: usize = 32;
pub(crate) const ID_MAX_BYTES: usize = 128;
pub(crate) const ID_SEGMENT_MAX_BYTES: usize = 32;
pub(crate) const ID_MAX_SEGMENTS: usize = 8;
pub(crate) const MAX_STORED_RECORDS: usize = 256;
const MAX_SEQUENCE_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgramState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

impl ProgramState {
    pub(crate) fn priority(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Done => 1,
            Self::Working => 2,
            Self::Error => 3,
            Self::Blocked => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockedKind {
    Permission,
    Question,
    Auth,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProgramStatusReport {
    pub id: Option<String>,
    pub app: Option<String>,
    pub state: ProgramState,
    pub kind: Option<BlockedKind>,
    pub progress: Option<u8>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

impl ProgramStatusReport {
    pub(crate) fn root(
        state: ProgramState,
        kind: Option<BlockedKind>,
        title: Option<String>,
        msg: Option<String>,
    ) -> Self {
        Self {
            id: None,
            app: Some(APP_ID.to_string()),
            state,
            kind: (state == ProgramState::Blocked).then_some(kind).flatten(),
            progress: None,
            title: title
                .map(|value| sanitize_title(&value))
                .filter(|value| !value.is_empty()),
            msg: msg
                .map(|value| sanitize_msg(&value))
                .filter(|value| !value.is_empty()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlockedPrompt {
    pub kind: BlockedKind,
    pub msg: &'static str,
}

/// Inputs for one frame. `blocking` is the please-wait label, which is painted
/// over confirm dialogs and therefore outranks `blocked`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RexSnapshot {
    pub title: Option<String>,
    pub error_line: Option<String>,
    pub blocking: Option<&'static str>,
    pub blocked: Option<BlockedPrompt>,
    pub activity: Option<&'static str>,
}

/// One record received from an embedded terminal via OSC 7501.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReceivedProgramStatus {
    pub id: String,
    pub state: ProgramState,
    pub kind: Option<BlockedKind>,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
    pub updated_seq: u64,
    /// True when the command already returned to a shell prompt while unfocused;
    /// cleared once the user focuses the terminal.
    pub pending_ack: bool,
}

/// Spec-compliant store for OSC 7501 records received from a child terminal.
#[derive(Debug, Default, Clone)]
pub(crate) struct ProgramStatusStore {
    records: BTreeMap<String, ReceivedProgramStatus>,
    next_seq: u64,
}

impl ProgramStatusStore {
    pub(crate) fn apply_clear(&mut self, id: &str) -> bool {
        let before = self.records.len();
        if id.is_empty() {
            self.records.clear();
        } else {
            self.records
                .retain(|key, _| !is_same_or_descendant(key, id));
        }
        self.records.len() != before
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_report(
        &mut self,
        id: &str,
        state: ProgramState,
        kind: Option<BlockedKind>,
        progress: Option<u8>,
        app: Option<&str>,
        title: Option<&str>,
        msg: Option<&str>,
    ) -> bool {
        let normalized_id = if id.is_empty() {
            String::new()
        } else {
            let Some(valid) = sanitize_id_path(id) else {
                return false;
            };
            valid
        };

        if !self.records.contains_key(&normalized_id)
            && self.records.len() >= MAX_STORED_RECORDS
            && let Some(oldest_key) = self
                .records
                .iter()
                .min_by_key(|(_, record)| record.updated_seq)
                .map(|(key, _)| key.clone())
        {
            self.records.remove(&oldest_key);
        }

        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);

        let record = ReceivedProgramStatus {
            id: normalized_id.clone(),
            state,
            kind: (state == ProgramState::Blocked).then_some(kind).flatten(),
            progress: matches!(state, ProgramState::Working | ProgramState::Blocked)
                .then_some(progress.filter(|value| *value <= 100))
                .flatten(),
            app: app.and_then(sanitize_app),
            title: title.map(sanitize_title).filter(|value| !value.is_empty()),
            msg: msg.map(sanitize_msg).filter(|value| !value.is_empty()),
            updated_seq: seq,
            pending_ack: false,
        };

        let changed = self.records.get(&normalized_id).is_none_or(|prev| {
            prev.state != record.state
                || prev.kind != record.kind
                || prev.progress != record.progress
                || prev.app != record.app
                || prev.title != record.title
                || prev.msg != record.msg
                || prev.pending_ack != record.pending_ack
        });
        self.records.insert(normalized_id, record);
        changed
    }

    /// Implements the OSC 7501 shell prompt lifecycle rule: remove transient
    /// states on `PromptStart`, and keep `done` / `error` until seen.
    pub(crate) fn on_prompt_start(&mut self, focused: bool) -> bool {
        let mut changed = false;
        self.records.retain(|_, record| {
            let keep = match record.state {
                ProgramState::Working | ProgramState::Blocked | ProgramState::Idle => false,
                ProgramState::Done | ProgramState::Error => {
                    if focused {
                        false
                    } else {
                        if !record.pending_ack {
                            record.pending_ack = true;
                            changed = true;
                        }
                        true
                    }
                }
            };
            if !keep {
                changed = true;
            }
            keep
        });
        changed
    }

    pub(crate) fn acknowledge_seen(&mut self) -> bool {
        let before = self.records.len();
        self.records.retain(|_, record| !record.pending_ack);
        self.records.len() != before
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub(crate) fn records(&self) -> impl Iterator<Item = &ReceivedProgramStatus> {
        self.records.values()
    }

    /// Resolves `app` from the record itself or its nearest ancestor with one.
    pub(crate) fn effective_app(&self, id: &str) -> Option<&str> {
        let mut cursor = Some(id);
        while let Some(current) = cursor {
            if let Some(app) = self
                .records
                .get(current)
                .and_then(|record| record.app.as_deref())
            {
                return Some(app);
            }
            if current.is_empty() {
                break;
            }
            cursor = match current.rsplit_once('/') {
                Some((parent, _)) => Some(parent),
                None => Some(""),
            };
        }
        None
    }

    /// Picks the single highest-priority record for compact display.
    pub(crate) fn primary_record(&self) -> Option<&ReceivedProgramStatus> {
        self.records
            .values()
            .max_by_key(|record| (record.state.priority(), record.updated_seq))
    }
}

static REX_EPOCH: AtomicU64 = AtomicU64::new(0);
static EMIT_ENABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn enabled_with_env(
    mode: ProgramStatusMode,
    env: impl Fn(&str) -> Option<String>,
) -> bool {
    match mode {
        ProgramStatusMode::Always => true,
        ProgramStatusMode::Never => false,
        ProgramStatusMode::Auto => ["REX_BLOCK", "REX_SESSION"]
            .into_iter()
            .any(|name| env(name).is_some_and(|value| !value.is_empty())),
    }
}

pub(crate) fn is_enabled(mode: ProgramStatusMode) -> bool {
    enabled_with_env(mode, |name| std::env::var(name).ok())
}

pub(crate) fn set_enabled(enabled: bool) {
    EMIT_ENABLED.store(enabled, Ordering::SeqCst);
}

pub(crate) fn is_active() -> bool {
    EMIT_ENABLED.load(Ordering::SeqCst)
}

#[cfg(test)]
pub(crate) static EPOCH_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn report_from(snapshot: &RexSnapshot) -> ProgramStatusReport {
    if let Some(raw) = &snapshot.error_line {
        return ProgramStatusReport::root(
            ProgramState::Error,
            None,
            snapshot.title.clone(),
            Some(error_text(raw)),
        );
    }
    if let Some(label) = snapshot.blocking {
        return working(snapshot.title.clone(), label);
    }
    if let Some(prompt) = snapshot.blocked {
        return ProgramStatusReport::root(
            ProgramState::Blocked,
            Some(prompt.kind),
            snapshot.title.clone(),
            Some(prompt.msg.to_string()),
        );
    }
    if let Some(label) = snapshot.activity {
        return working(snapshot.title.clone(), label);
    }
    ProgramStatusReport::root(ProgramState::Idle, None, snapshot.title.clone(), None)
}

fn working(title: Option<String>, label: &str) -> ProgramStatusReport {
    ProgramStatusReport::root(ProgramState::Working, None, title, Some(label.to_string()))
}

fn error_text(raw: &str) -> String {
    let first = raw.lines().next().unwrap_or("");
    let sanitized = sanitize_msg(first);
    if sanitized.is_empty() {
        "Error".to_string()
    } else {
        sanitized
    }
}

fn is_invisible_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

pub(crate) fn sanitize_text(raw: &str, max_chars: usize, max_bytes: usize) -> String {
    let flattened: String = raw
        .chars()
        .filter(|ch| !is_invisible_format_char(*ch))
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let collapsed = flattened.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (chars, ch) in collapsed.chars().enumerate() {
        if chars >= max_chars || out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    out
}

pub(crate) fn sanitize_msg(raw: &str) -> String {
    sanitize_text(raw, MSG_MAX_CHARS, MSG_MAX_BYTES)
}

pub(crate) fn sanitize_title(raw: &str) -> String {
    sanitize_text(raw, TITLE_MAX_CHARS, TITLE_MAX_BYTES)
}

fn is_valid_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'+' | b'-')
}

pub(crate) fn sanitize_app(raw: &str) -> Option<String> {
    let filtered: String = raw
        .bytes()
        .filter(|byte| is_valid_token_byte(*byte))
        .take(APP_MAX_BYTES)
        .map(char::from)
        .collect();
    (!filtered.is_empty()).then_some(filtered)
}

pub(crate) fn sanitize_id_segment(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for byte in raw.bytes() {
        if is_valid_token_byte(byte) {
            if out.len() >= ID_SEGMENT_MAX_BYTES {
                break;
            }
            out.push(char::from(byte));
            last_dash = byte == b'-';
        } else if !last_dash && !out.is_empty() && out.len() < ID_SEGMENT_MAX_BYTES {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "item".to_string()
    } else {
        out
    }
}

pub(crate) fn sanitize_id_path(raw: &str) -> Option<String> {
    let mut segments = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment.len() > ID_SEGMENT_MAX_BYTES {
            return None;
        }
        if !segment.bytes().all(is_valid_token_byte) {
            return None;
        }
        segments.push(segment);
        if segments.len() > ID_MAX_SEGMENTS {
            return None;
        }
    }
    if segments.is_empty() {
        return None;
    }
    let joined = segments.join("/");
    (joined.len() <= ID_MAX_BYTES).then_some(joined)
}

/// Joins a valid parent id and optional child path, capping segments and length
/// to stay within the OSC 7501 id grammar.
pub(crate) fn join_id(parent: &str, child: &str) -> Option<String> {
    let mut segments: Vec<String> = parent
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(sanitize_id_segment)
        .collect();
    for segment in child.split('/').filter(|segment| !segment.is_empty()) {
        segments.push(sanitize_id_segment(segment));
    }
    if segments.is_empty() {
        return None;
    }
    if segments.len() > ID_MAX_SEGMENTS {
        let tail = segments.split_off(ID_MAX_SEGMENTS - 1).join("/");
        segments.push(format!("h{:08x}", fnv1a_hash(tail.as_bytes())));
    }
    let mut joined = segments.join("/");
    if joined.len() > ID_MAX_BYTES {
        let hash = format!("h{:08x}", fnv1a_hash(joined.as_bytes()));
        while segments.len() > 1 && segments.join("/").len() + 1 + hash.len() > ID_MAX_BYTES {
            segments.pop();
        }
        if segments.join("/").len() + 1 + hash.len() <= ID_MAX_BYTES {
            segments.push(hash);
            joined = segments.join("/");
        } else {
            joined = hash;
        }
    }
    sanitize_id_path(&joined)
}

pub(crate) fn fnv1a_hash(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &byte in bytes {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn is_same_or_descendant(key: &str, ancestor: &str) -> bool {
    key.strip_prefix(ancestor)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub(crate) fn encode(report: &ProgramStatusReport) -> Vec<u8> {
    let mut body = String::new();
    if let Some(app) = report.app.as_deref().and_then(sanitize_app) {
        body.push_str("app=");
        body.push_str(&app);
        body.push(':');
    }
    body.push_str("state=");
    body.push_str(state_token(report.state));
    if let Some(id) = report.id.as_deref().and_then(sanitize_id_path) {
        body.push_str(":id=");
        body.push_str(&id);
    }
    if report.state == ProgramState::Blocked
        && let Some(kind) = report.kind
    {
        body.push_str(":kind=");
        body.push_str(kind_token(kind));
    }
    if matches!(report.state, ProgramState::Working | ProgramState::Blocked)
        && let Some(progress) = report.progress.filter(|value| *value <= 100)
    {
        body.push_str(":progress=");
        body.push_str(&progress.to_string());
    }
    if let Some(title) = report.title.as_deref() {
        let sanitized = sanitize_title(title);
        if !sanitized.is_empty() {
            body.push_str(":title=");
            body.push_str(&STANDARD.encode(sanitized.as_bytes()));
        }
    }
    if let Some(msg) = report.msg.as_deref() {
        let sanitized = sanitize_msg(msg);
        if !sanitized.is_empty() {
            let encoded_msg = STANDARD.encode(sanitized.as_bytes());
            // Keep the full OSC sequence within the 4096-byte protocol ceiling.
            let overhead = 9 + body.len() + ":msg=".len();
            if overhead + encoded_msg.len() <= MAX_SEQUENCE_BYTES {
                body.push_str(":msg=");
                body.push_str(&encoded_msg);
            }
        }
    }
    osc(&body)
}

pub(crate) fn encode_clear() -> Vec<u8> {
    osc(&format!("app={APP_ID}:state=clear"))
}

pub(crate) fn encode_clear_id(id: &str) -> Option<Vec<u8>> {
    let id = sanitize_id_path(id)?;
    Some(osc(&format!("state=clear:id={id}")))
}

pub(crate) fn wrap_for_tmux(bytes: Vec<u8>, in_tmux: bool) -> Vec<u8> {
    if !in_tmux {
        return bytes;
    }
    let mut wrapped = Vec::with_capacity(bytes.len() + 16);
    wrapped.extend_from_slice(b"\x1bPtmux;");
    for byte in bytes {
        if byte == 0x1b {
            wrapped.push(0x1b);
        }
        wrapped.push(byte);
    }
    wrapped.extend_from_slice(b"\x1b\\");
    wrapped
}

pub(crate) fn encode_wire(report: &ProgramStatusReport, in_tmux: bool) -> Vec<u8> {
    wrap_for_tmux(encode(report), in_tmux)
}

pub(crate) fn encode_clear_wire(id: Option<&str>, in_tmux: bool) -> Vec<u8> {
    let raw = match id {
        Some(id) => match encode_clear_id(id) {
            Some(bytes) => bytes,
            None => return Vec::new(),
        },
        None => encode_clear(),
    };
    wrap_for_tmux(raw, in_tmux)
}

/// Computes the minimal OSC 7501 byte batch to transition from `sent` to `next`.
pub(crate) fn diff_wire_bytes(
    sent_epoch: u64,
    sent: Option<&BTreeMap<Option<String>, ProgramStatusReport>>,
    epoch: u64,
    next: &BTreeMap<Option<String>, ProgramStatusReport>,
    in_tmux: bool,
) -> Vec<u8> {
    let mut out = Vec::new();
    let previous = if sent_epoch == epoch { sent } else { None };

    if let Some(previous) = previous {
        let mut cleared: Vec<&str> = Vec::new();
        for key in previous.keys() {
            let Some(id) = key.as_deref() else {
                continue;
            };
            if next.contains_key(key) {
                continue;
            }
            if cleared
                .iter()
                .any(|ancestor| is_same_or_descendant(id, ancestor))
            {
                continue;
            }
            out.extend_from_slice(&encode_clear_wire(Some(id), in_tmux));
            cleared.push(id);
        }

        for (key, report) in next {
            if previous.get(key) != Some(report) {
                out.extend_from_slice(&encode_wire(report, in_tmux));
            }
        }
    } else {
        for report in next.values() {
            out.extend_from_slice(&encode_wire(report, in_tmux));
        }
    }

    out
}

pub(crate) fn write_batch(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    out.write_all(bytes)?;
    out.flush()
}

pub(crate) fn write_clear(out: &mut impl Write) -> io::Result<()> {
    write_clear_with_tmux(out, std::env::var_os("TMUX").is_some())
}

pub(crate) fn write_clear_with_tmux(out: &mut impl Write, in_tmux: bool) -> io::Result<()> {
    write_batch(out, &encode_clear_wire(None, in_tmux))
}

pub(crate) fn current_epoch() -> u64 {
    REX_EPOCH.load(Ordering::SeqCst)
}

pub(crate) fn notify_terminal_left(out: &mut impl Write) {
    REX_EPOCH.fetch_add(1, Ordering::SeqCst);
    if is_active() {
        let _ = write_clear(out);
    }
}

#[cfg(test)]
pub(crate) fn notify_terminal_left_with_tmux(out: &mut impl Write, in_tmux: bool) {
    REX_EPOCH.fetch_add(1, Ordering::SeqCst);
    let _ = write_clear_with_tmux(out, in_tmux);
}

fn osc(body: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(body.len() + 9);
    bytes.extend_from_slice(b"\x1b]7501;");
    bytes.extend_from_slice(body.as_bytes());
    bytes.extend_from_slice(b"\x1b\\");
    bytes
}

fn state_token(state: ProgramState) -> &'static str {
    match state {
        ProgramState::Idle => "idle",
        ProgramState::Working => "working",
        ProgramState::Done => "done",
        ProgramState::Blocked => "blocked",
        ProgramState::Error => "error",
    }
}

fn kind_token(kind: BlockedKind) -> &'static str {
    match kind {
        BlockedKind::Permission => "permission",
        BlockedKind::Question => "question",
        BlockedKind::Auth => "auth",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg_value(bytes: &[u8]) -> &str {
        std::str::from_utf8(bytes)
            .unwrap()
            .split_once("msg=")
            .unwrap()
            .1
            .strip_suffix("\u{1b}\\")
            .unwrap()
    }

    fn idle() -> ProgramStatusReport {
        ProgramStatusReport::root(ProgramState::Idle, None, None, None)
    }

    fn snapshot(
        error_line: Option<&str>,
        blocking: Option<&'static str>,
        blocked: Option<BlockedPrompt>,
        activity: Option<&'static str>,
    ) -> RexSnapshot {
        RexSnapshot {
            title: None,
            error_line: error_line.map(str::to_string),
            blocking,
            blocked,
            activity,
        }
    }

    #[test]
    fn idle_record_is_exact() {
        assert_eq!(encode(&idle()), b"\x1b]7501;app=rui:state=idle\x1b\\");
    }

    #[test]
    fn clear_record_is_exact() {
        assert_eq!(encode_clear(), b"\x1b]7501;app=rui:state=clear\x1b\\");
        assert_eq!(
            encode_clear_id("agents/pr-42").unwrap(),
            b"\x1b]7501;state=clear:id=agents/pr-42\x1b\\"
        );
    }

    #[test]
    fn working_msg_is_standard_base64() {
        let report = ProgramStatusReport {
            id: None,
            app: Some(APP_ID.to_string()),
            state: ProgramState::Working,
            kind: Some(BlockedKind::Permission),
            progress: None,
            title: None,
            msg: Some("Loading diff".to_string()),
        };
        let bytes = encode(&report);
        assert_eq!(
            bytes,
            b"\x1b]7501;app=rui:state=working:msg=TG9hZGluZyBkaWZm\x1b\\"
        );
        let value = msg_value(&bytes);
        assert!(!value.contains(':') && !value.contains(';'));
        assert_eq!(STANDARD.decode(value).unwrap(), b"Loading diff");
    }

    #[test]
    fn blocked_permission_question_and_auth_carry_kind() {
        let report = ProgramStatusReport {
            id: None,
            app: Some(APP_ID.to_string()),
            state: ProgramState::Blocked,
            kind: Some(BlockedKind::Permission),
            progress: None,
            title: None,
            msg: Some("Close PR?".to_string()),
        };
        let bytes = encode(&report);
        assert_eq!(
            bytes,
            b"\x1b]7501;app=rui:state=blocked:kind=permission:msg=Q2xvc2UgUFI/\x1b\\"
        );
        let text = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(text.matches("state=").count(), 1);

        let question = ProgramStatusReport {
            id: None,
            app: Some(APP_ID.to_string()),
            state: ProgramState::Blocked,
            kind: Some(BlockedKind::Question),
            progress: None,
            title: None,
            msg: Some("Leave review?".to_string()),
        };
        assert_eq!(
            encode(&question),
            b"\x1b]7501;app=rui:state=blocked:kind=question:msg=TGVhdmUgcmV2aWV3Pw==\x1b\\"
        );

        let auth = ProgramStatusReport {
            id: Some("agents/pr-1".to_string()),
            app: Some("claude-code".to_string()),
            state: ProgramState::Blocked,
            kind: Some(BlockedKind::Auth),
            progress: Some(50),
            title: Some("PR #1".to_string()),
            msg: Some("Sign in".to_string()),
        };
        let auth_bytes = encode(&auth);
        let auth_text = std::str::from_utf8(&auth_bytes).unwrap();
        assert!(auth_text.contains("state=blocked:id=agents/pr-1:kind=auth:progress=50"));
        assert!(auth_text.contains(&format!("title={}", STANDARD.encode("PR #1"))));
    }

    #[test]
    fn encode_roundtrips_through_libghostty_parser() {
        use libghostty_vt::Terminal;
        use libghostty_vt::terminal::{ProgramStatusKind, ProgramStatusState};
        use std::cell::RefCell;

        let report = ProgramStatusReport {
            id: Some("agents/pr-42/build".to_string()),
            app: Some("claude-code".to_string()),
            state: ProgramState::Blocked,
            kind: Some(BlockedKind::Permission),
            progress: Some(75),
            title: Some("Sixeight/rui #42".to_string()),
            msg: Some("Apply 3 changes?".to_string()),
        };
        let encoded = encode(&report);
        let seen = RefCell::new(Vec::new());
        let mut terminal = Terminal::new(20, 4).unwrap();
        terminal
            .on_program_status(|_, parsed| {
                seen.borrow_mut().push((
                    parsed.state().ok(),
                    parsed.kind().ok(),
                    parsed.progress(),
                    String::from_utf8_lossy(parsed.id()).into_owned(),
                    String::from_utf8_lossy(parsed.app()).into_owned(),
                    String::from_utf8_lossy(parsed.title()).into_owned(),
                    String::from_utf8_lossy(parsed.message()).into_owned(),
                ));
            })
            .unwrap();
        terminal.vt_write(&encoded);
        terminal.vt_write(&encode_clear_id("agents/pr-42").unwrap());
        drop(terminal);

        let seen = seen.into_inner();
        assert_eq!(seen.len(), 2);
        assert_eq!(
            seen[0],
            (
                Some(ProgramStatusState::Blocked),
                Some(ProgramStatusKind::Permission),
                Some(75),
                "agents/pr-42/build".to_string(),
                "claude-code".to_string(),
                "Sixeight/rui #42".to_string(),
                "Apply 3 changes?".to_string(),
            )
        );
        assert_eq!(seen[1].0, Some(ProgramStatusState::Clear));
        assert_eq!(seen[1].3, "agents/pr-42");
    }

    #[test]
    fn wrap_for_tmux_doubles_escapes() {
        let raw = b"\x1b]7501;app=rui:state=idle\x1b\\".to_vec();
        assert_eq!(wrap_for_tmux(raw.clone(), false), raw);
        assert_eq!(
            wrap_for_tmux(raw, true),
            b"\x1bPtmux;\x1b\x1b]7501;app=rui:state=idle\x1b\x1b\\\x1b\\"
        );
    }

    #[test]
    fn sanitize_msg_strips_control_and_invisible_bidi_chars() {
        assert_eq!(
            sanitize_msg("disk full\r\n\tretry\nnow"),
            "disk full retry now"
        );
        assert_eq!(sanitize_msg("  spaced \n\n out  "), "spaced out");
        assert_eq!(sanitize_msg("bell\u{0007}here"), "bell here");
        assert_eq!(
            sanitize_msg("safe\u{202E}rtl\u{200B}text\u{FEFF}"),
            "safertltext"
        );
        assert_eq!(MSG_MAX_CHARS, 120);

        let kept = format!("{}😀", "a".repeat(119));
        assert_eq!(sanitize_msg(&kept), kept);

        let dropped = format!("{}😀", "a".repeat(120));
        assert_eq!(sanitize_msg(&dropped), "a".repeat(120));
        assert_eq!(sanitize_msg(&dropped).chars().count(), 120);
    }

    #[test]
    fn join_id_enforces_segment_depth_and_byte_limits() {
        let deep = join_id("agents/pr-1", "a/b/c/d/e/f/g/h/i").unwrap();
        assert!(deep.split('/').count() <= ID_MAX_SEGMENTS);
        assert!(deep.len() <= ID_MAX_BYTES);
        assert!(sanitize_id_path(&deep).is_some());

        let long_seg = "x".repeat(64);
        let combined = join_id("agents", &long_seg).unwrap();
        assert!(
            combined
                .split('/')
                .all(|seg| seg.len() <= ID_SEGMENT_MAX_BYTES)
        );
        assert!(sanitize_id_path(&combined).is_some());
    }

    #[test]
    fn diff_wire_bytes_emits_only_changes_and_clears_removed_children() {
        let mut prev = BTreeMap::new();
        prev.insert(None, idle());
        prev.insert(
            Some("agents/pr-1".to_string()),
            ProgramStatusReport {
                id: Some("agents/pr-1".to_string()),
                app: Some("claude-code".to_string()),
                state: ProgramState::Working,
                kind: None,
                progress: None,
                title: Some("PR #1".to_string()),
                msg: None,
            },
        );
        prev.insert(
            Some("agents/pr-1/sub".to_string()),
            ProgramStatusReport {
                id: Some("agents/pr-1/sub".to_string()),
                app: None,
                state: ProgramState::Working,
                kind: None,
                progress: None,
                title: None,
                msg: None,
            },
        );

        let mut next = BTreeMap::new();
        next.insert(None, idle());

        let bytes = diff_wire_bytes(1, Some(&prev), 1, &next, false);
        // Clearing parent `agents/pr-1` covers `agents/pr-1/sub` without duplicate clear.
        assert_eq!(bytes, b"\x1b]7501;state=clear:id=agents/pr-1\x1b\\");

        // Identical state emits nothing.
        assert!(diff_wire_bytes(1, Some(&next), 1, &next, false).is_empty());

        // Advancing epoch re-emits current records.
        assert_eq!(
            diff_wire_bytes(1, Some(&next), 2, &next, false),
            b"\x1b]7501;app=rui:state=idle\x1b\\"
        );
    }

    #[test]
    fn store_follows_replace_clear_inherit_cap_and_prompt_rules() {
        let mut store = ProgramStatusStore::default();
        assert!(store.apply_report(
            "",
            ProgramState::Working,
            None,
            Some(20),
            Some("cargo"),
            Some("Workspace"),
            Some("Building"),
        ));
        assert!(store.apply_report(
            "build/test",
            ProgramState::Blocked,
            Some(BlockedKind::Question),
            None,
            None,
            None,
            Some("Retry?"),
        ));
        // App inherits from root record.
        assert_eq!(store.effective_app("build/test"), Some("cargo"));
        // Blocked outranks Working.
        assert_eq!(store.primary_record().unwrap().id, "build/test");

        // Replacing a record drops omitted fields.
        assert!(store.apply_report("", ProgramState::Done, None, None, None, None, None));
        assert_eq!(store.effective_app(""), None);
        assert_eq!(store.effective_app("build/test"), None);

        // Clearing "build" removes "build/test", leaves root.
        assert!(store.apply_clear("build"));
        assert_eq!(store.primary_record().unwrap().id, "");

        // PromptStart while unfocused keeps Done as pending_ack; focusing clears it.
        assert!(store.on_prompt_start(false));
        assert_eq!(store.primary_record().unwrap().state, ProgramState::Done);
        assert!(store.primary_record().unwrap().pending_ack);
        assert!(store.acknowledge_seen());
        assert!(store.is_empty());
    }

    #[test]
    fn store_evicts_least_recently_updated_over_256_records() {
        let mut store = ProgramStatusStore::default();
        for i in 0..260 {
            store.apply_report(
                &format!("task-{i}"),
                ProgramState::Working,
                None,
                None,
                None,
                None,
                None,
            );
        }
        assert_eq!(store.records().count(), MAX_STORED_RECORDS);
        let ids: Vec<&str> = store.records().map(|record| record.id.as_str()).collect();
        assert!(!ids.contains(&"task-0"));
        assert!(!ids.contains(&"task-3"));
        assert!(ids.contains(&"task-4"));
        assert!(ids.contains(&"task-259"));
    }

    #[test]
    fn report_from_priority_order() {
        let err = report_from(&snapshot(
            Some("disk full\nretry later"),
            Some("Loading local diff"),
            Some(BlockedPrompt {
                kind: BlockedKind::Permission,
                msg: "Close PR?",
            }),
            Some("Loading diff"),
        ));
        assert_eq!(err.state, ProgramState::Error);
        assert_eq!(err.msg.as_deref(), Some("disk full"));

        let blocking = report_from(&snapshot(
            None,
            Some("Loading local diff"),
            Some(BlockedPrompt {
                kind: BlockedKind::Permission,
                msg: "Merge PR?",
            }),
            Some("Posting comment"),
        ));
        assert_eq!(blocking.state, ProgramState::Working);
        assert_eq!(blocking.msg.as_deref(), Some("Loading local diff"));

        let blocked = report_from(&snapshot(
            None,
            None,
            Some(BlockedPrompt {
                kind: BlockedKind::Question,
                msg: "Submit review?",
            }),
            Some("Loading diff"),
        ));
        assert_eq!(blocked.state, ProgramState::Blocked);
        assert_eq!(blocked.kind, Some(BlockedKind::Question));
        assert_eq!(blocked.msg.as_deref(), Some("Submit review?"));
    }

    #[derive(Default)]
    struct Record {
        bytes: Vec<u8>,
        flushed: bool,
    }

    impl Write for Record {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushed = true;
            Ok(())
        }
    }

    #[test]
    fn write_clear_with_tmux_uses_passthrough_only_in_tmux() {
        let mut plain = Record::default();
        write_clear_with_tmux(&mut plain, false).unwrap();
        assert!(plain.flushed);
        assert_eq!(plain.bytes, b"\x1b]7501;app=rui:state=clear\x1b\\");

        let mut tmux = Record::default();
        write_clear_with_tmux(&mut tmux, true).unwrap();
        assert!(tmux.flushed);
        assert_eq!(
            tmux.bytes,
            b"\x1bPtmux;\x1b\x1b]7501;app=rui:state=clear\x1b\x1b\\\x1b\\"
        );
    }

    #[test]
    fn program_status_auto_enables_with_a_rex_block_or_session() {
        let env_none = |_: &str| None;
        let env_empty = |name: &str| matches!(name, "REX_SESSION" | "REX_BLOCK").then(String::new);
        let env_session = |name: &str| (name == "REX_SESSION").then_some("session:1".to_string());
        let env_block = |name: &str| (name == "REX_BLOCK").then_some("block:1".to_string());

        assert!(!enabled_with_env(ProgramStatusMode::Auto, env_none));
        assert!(!enabled_with_env(ProgramStatusMode::Auto, env_empty));
        assert!(enabled_with_env(ProgramStatusMode::Auto, env_session));
        assert!(enabled_with_env(ProgramStatusMode::Auto, env_block));

        assert!(enabled_with_env(ProgramStatusMode::Always, env_none));
        assert!(!enabled_with_env(ProgramStatusMode::Never, env_block));
    }

    #[test]
    fn notify_terminal_left_skips_osc_clear_when_disabled() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let prev = is_active();
        set_enabled(false);

        let before_epoch = current_epoch();
        let mut out = Record::default();
        notify_terminal_left(&mut out);

        assert_eq!(current_epoch(), before_epoch + 1);
        assert!(out.bytes.is_empty());

        set_enabled(prev);
    }
}
