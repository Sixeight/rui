use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::io::FromRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use rui_core::local::detect_local_repo_at;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
struct TerminalGeometry {
    cols: u32,
    rows: u32,
    cell_w: u32,
    cell_h: u32,
}

const CREATOR_NAME: &str = "com.sixeight.rui";
const FLAVOR_SHORT: &str = "review";
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct BlockConfig {
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    pr: Option<u64>,
}

struct RunningSession {
    stream_id: Value,
    canceled: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>>,
    #[cfg(unix)]
    socket: Option<UnixStream>,
}

impl RunningSession {
    fn stop(&self) {
        self.canceled.store(true, Ordering::SeqCst);
        self.running.store(false, Ordering::SeqCst);
        #[cfg(unix)]
        if let Some(sock) = &self.socket {
            let _ = sock.shutdown(std::net::Shutdown::Both);
        }
        if let Ok(mut guard) = self.child.lock()
            && let Some(child) = guard.as_mut()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct BlockRecord {
    config: BlockConfig,
    session: Option<Arc<RunningSession>>,
}

struct PluginHost {
    writer: Arc<Mutex<File>>,
    data_endpoint: Option<String>,
    state_dir: Option<PathBuf>,
    blocks: HashMap<String, BlockRecord>,
    binary_path: PathBuf,
}

impl PluginHost {
    fn new(writer: File, binary_path: PathBuf) -> Self {
        Self {
            writer: Arc::new(Mutex::new(writer)),
            data_endpoint: None,
            state_dir: None,
            blocks: HashMap::new(),
            binary_path,
        }
    }

    fn send_json(&self, msg: &Value) -> Result<()> {
        send_json_line(&self.writer, msg)
    }

    fn reply(&self, req: &Value, result: Value) -> Result<()> {
        if let Some(id) = req.get("id") {
            self.send_json(&json!({
                "type": "reply",
                "id": id,
                "result": result,
            }))?;
        }
        Ok(())
    }

    fn refuse(&self, req: &Value, code: &str, message: &str) -> Result<()> {
        if let Some(id) = req.get("id") {
            self.send_json(&json!({
                "type": "reply",
                "id": id,
                "error": {
                    "code": code,
                    "message": message,
                }
            }))?;
        }
        Ok(())
    }

    fn saved_state_path(&self, block_id: &str) -> Option<PathBuf> {
        let dir = self.state_dir.as_ref()?;
        let suffix = block_id.rsplit(':').next().unwrap_or(block_id);
        let safe: String = suffix
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .collect();
        if safe.is_empty() {
            return None;
        }
        Some(dir.join(format!("{safe}.json")))
    }

    fn persist_config(&self, block_id: &str, config: &BlockConfig) {
        if let Some(path) = self.saved_state_path(block_id)
            && let Ok(json_bytes) = serde_json::to_vec(config)
        {
            let _ = fs::write(path, json_bytes);
        }
    }

    fn load_persisted_config(&self, block_id: &str) -> Option<BlockConfig> {
        let path = self.saved_state_path(block_id)?;
        let bytes = fs::read(path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn remove_persisted_config(&self, block_id: &str) {
        if let Some(path) = self.saved_state_path(block_id) {
            let _ = fs::remove_file(path);
        }
    }

    fn handle_message(&mut self, msg: &Value) -> Result<bool> {
        let msg_type = msg.get("type").and_then(Value::as_str).unwrap_or("");
        let block_id = msg
            .get("block_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        match msg_type {
            "hello" => {
                self.data_endpoint = msg
                    .get("data_endpoint")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.state_dir = msg
                    .get("state_dir")
                    .and_then(Value::as_str)
                    .map(PathBuf::from);
                if let Some(dir) = &self.state_dir {
                    let _ = fs::create_dir_all(dir);
                }
                let api_revision = msg
                    .get("api_revision")
                    .cloned()
                    .unwrap_or_else(|| json!(77));
                self.send_json(&json!({
                    "type": "welcome",
                    "api_revision": api_revision,
                    "version": VERSION,
                    "creators": [creator_descriptor()],
                }))?;
            }
            "shutdown" => {
                self.stop_all();
                self.send_json(&json!({
                    "type": "bye",
                    "reason": "shutdown",
                }))?;
                return Ok(false);
            }
            "block.event" => {
                let seq = msg.get("seq").cloned().unwrap_or_else(|| json!(0));
                self.send_json(&json!({
                    "type": "ack",
                    "block_id": block_id,
                    "seq": seq,
                }))?;
            }
            "block.create" | "block.restore" => {
                let mut config = parse_options(msg.get("options"));
                if msg_type == "block.restore"
                    && let Some(saved) = self.load_persisted_config(&block_id)
                {
                    if config.dir.is_none() {
                        config.dir = saved.dir;
                    }
                    if config.mode.is_none() {
                        config.mode = saved.mode;
                    }
                    if config.pr.is_none() {
                        config.pr = saved.pr;
                    }
                }
                self.persist_config(&block_id, &config);
                self.blocks.insert(
                    block_id,
                    BlockRecord {
                        config,
                        session: None,
                    },
                );
                self.reply(msg, json!({}))?;
            }
            "terminal.open" => {
                #[cfg(unix)]
                {
                    if let Err(err) = self.handle_terminal_open(msg, &block_id) {
                        self.refuse(msg, "internal", &format!("{err:#}"))?;
                    } else {
                        self.reply(msg, json!({}))?;
                    }
                }
                #[cfg(not(unix))]
                {
                    self.refuse(msg, "unsupported", "Rui native Rex block requires Unix")?;
                }
            }
            "data.cancel" => {
                let stream_id = msg.get("stream_id");
                if let Some(record) = self.blocks.get_mut(&block_id)
                    && let Some(session) = &record.session
                    && (stream_id.is_none() || stream_id == Some(&session.stream_id))
                {
                    session.stop();
                    record.session = None;
                }
            }
            "block.call" => {
                self.handle_block_call(msg, &block_id)?;
            }
            "block.close" => {
                if let Some(record) = self.blocks.remove(&block_id)
                    && let Some(session) = record.session
                {
                    session.stop();
                }
                self.remove_persisted_config(&block_id);
                self.reply(msg, json!({}))?;
            }
            _ => {
                self.reply(msg, json!({}))?;
            }
        }
        Ok(true)
    }

    fn handle_block_call(&mut self, msg: &Value, block_id: &str) -> Result<()> {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let Some(record) = self.blocks.get(block_id) else {
            return self.refuse(msg, "not_found", "block not found");
        };
        match method {
            "state" => {
                let running = record
                    .session
                    .as_ref()
                    .is_some_and(|s| s.running.load(Ordering::SeqCst));
                self.reply(
                    msg,
                    json!({
                        "dir": record.config.dir,
                        "mode": record.config.mode,
                        "pr": record.config.pr,
                        "running": running,
                    }),
                )
            }
            _ => self.refuse(msg, "not_found", &format!("unknown method: {method}")),
        }
    }

    #[cfg(unix)]
    fn handle_terminal_open(&mut self, msg: &Value, block_id: &str) -> Result<()> {
        let endpoint = self
            .data_endpoint
            .clone()
            .ok_or_else(|| anyhow!("missing data_endpoint from hello"))?;
        let token_str = msg
            .get("token")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("missing token in terminal.open"))?;
        let token = decode_token(token_str)?;
        let stream_id = msg.get("stream_id").cloned().unwrap_or_else(|| json!(1));
        let geometry = parse_terminal_geometry(msg.get("size"));
        let size = geometry_to_pty_size(geometry);
        let extra_env = parse_env_list(msg.get("env"));

        let record = self
            .blocks
            .entry(block_id.to_string())
            .or_insert_with(|| BlockRecord {
                config: BlockConfig::default(),
                session: None,
            });
        if let Some(old) = record.session.take() {
            old.stop();
        }

        let mut socket = UnixStream::connect(&endpoint)
            .with_context(|| format!("Failed to connect to Rex data endpoint {endpoint}"))?;
        let mut handshake = [0u8; 17];
        handshake[0] = 1;
        handshake[1..17].copy_from_slice(&token);
        socket
            .write_all(&handshake)
            .context("Failed to send Rex data handshake")?;
        socket.flush()?;

        let socket_for_cancel = socket.try_clone()?;
        let canceled = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(true));
        let child_slot: Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>> =
            Arc::new(Mutex::new(None));

        let session = Arc::new(RunningSession {
            stream_id: stream_id.clone(),
            canceled: Arc::clone(&canceled),
            running: Arc::clone(&running),
            child: Arc::clone(&child_slot),
            socket: Some(socket_for_cancel),
        });
        record.session = Some(session);

        let config = record.config.clone();
        let binary_path = self.binary_path.clone();
        let writer_out = Arc::clone(&self.writer);
        let block_id_out = block_id.to_string();
        let rex_env_out: Vec<(String, String)> = extra_env
            .iter()
            .filter(|(k, _)| matches!(k.as_str(), "REX_SERVER" | "REX_BIN_DIR" | "PATH"))
            .cloned()
            .collect();

        spawn_pty_bridge_thread(
            socket,
            size,
            binary_path,
            config,
            block_id_out,
            stream_id,
            extra_env,
            rex_env_out,
            writer_out,
            canceled,
            running,
            child_slot,
            0,
        )?;

        Ok(())
    }

    fn stop_all(&mut self) {
        for record in self.blocks.values_mut() {
            if let Some(session) = record.session.take() {
                session.stop();
            }
        }
    }
}

fn send_json_line(writer: &Arc<Mutex<File>>, msg: &Value) -> Result<()> {
    let mut line = serde_json::to_vec(msg)?;
    line.push(b'\n');
    let mut guard = writer
        .lock()
        .map_err(|_| anyhow!("plugin writer lock poisoned"))?;
    guard.write_all(&line)?;
    guard.flush()?;
    Ok(())
}

pub fn creator_descriptor() -> Value {
    json!({
        "name": CREATOR_NAME,
        "title": "Rui",
        "description": "GitHub pull request and local git diff reviewer powered by rui.",
        "flavors": [
            {
                "name": FLAVOR_SHORT,
                "title": "Rui",
                "description": "Full Rui review interface running as a native Rex block.",
                "ui": ["terminal"],
                "options_schema": {
                    "type": "object",
                    "properties": {
                        "dir": {
                            "type": "string",
                            "description": "Repository directory to review."
                        },
                        "mode": {
                            "type": "string",
                            "description": "Initial mode: 'local' or 'prs'."
                        },
                        "pr": {
                            "type": "integer",
                            "description": "Optional pull request number to open directly."
                        }
                    }
                }
            }
        ],
        "api": {
            "methods": {
                "state": {
                    "description": "Return this Rui block's configured directory, mode, PR, and running status.",
                    "input_schema": {
                        "type": "object",
                        "additionalProperties": false
                    },
                    "output_schema": {
                        "type": "object"
                    }
                }
            }
        }
    })
}

fn parse_options(options: Option<&Value>) -> BlockConfig {
    let Some(obj) = options.and_then(Value::as_object) else {
        return BlockConfig::default();
    };
    let dir = obj
        .get("dir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(expand_tilde);
    let mode = obj
        .get("mode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let pr = obj.get("pr").and_then(Value::as_u64);
    BlockConfig { dir, mode, pr }
}

fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return format!("{home}/{rest}");
    }
    if path == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        return home;
    }
    path.to_string()
}

fn decode_token(raw: &str) -> Result<[u8; 16]> {
    let decoded = URL_SAFE_NO_PAD
        .decode(raw)
        .or_else(|_| URL_SAFE.decode(raw))
        .or_else(|_| STANDARD.decode(raw))
        .context("Invalid base64 token in terminal.open")?;
    let arr: [u8; 16] = decoded
        .try_into()
        .map_err(|_| anyhow!("Rex terminal.open token must be 16 bytes"))?;
    Ok(arr)
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn spawn_pty_bridge_thread(
    mut socket: UnixStream,
    size: PtySize,
    binary_path: PathBuf,
    config: BlockConfig,
    block_id: String,
    stream_id: Value,
    extra_env: Vec<(String, String)>,
    rex_env: Vec<(String, String)>,
    writer: Arc<Mutex<File>>,
    canceled: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>>,
    prior_bytes: u64,
) -> Result<()> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(size)
        .context("Failed to open PTY for Rui block")?;

    let cmd = build_rui_command(&binary_path, &config, &block_id, &extra_env);
    let child = pair
        .slave
        .spawn_command(cmd)
        .context("Failed to spawn rui inside Rex block PTY")?;
    drop(pair.slave);

    if let Ok(mut guard) = child_slot.lock() {
        *guard = Some(child);
    }

    let master: Arc<Mutex<Box<dyn MasterPty + Send>>> = Arc::new(Mutex::new(pair.master));
    let pty_reader = master
        .lock()
        .map_err(|_| anyhow!("PTY master lock poisoned"))?
        .try_clone_reader()
        .context("Failed to clone PTY reader")?;
    let pty_writer = master
        .lock()
        .map_err(|_| anyhow!("PTY master lock poisoned"))?
        .take_writer()
        .context("Failed to take PTY writer")?;

    let socket_for_input = socket.try_clone()?;

    // Thread 1: Rex data socket frames -> PTY stdin & PTY resize
    let canceled_in = Arc::clone(&canceled);
    let master_in = Arc::clone(&master);
    thread::spawn(move || {
        pump_rex_frames_to_pty(socket_for_input, pty_writer, master_in, canceled_in);
    });

    // Thread 2: PTY stdout -> Rex data socket, then close block cleanly or emit data.closed
    thread::spawn(move || {
        let total_bytes = prior_bytes + pump_pty_to_rex_socket(pty_reader, &mut socket, &canceled);
        let exit_ok = child_slot
            .lock()
            .ok()
            .and_then(|mut g| g.as_mut().and_then(|c| c.wait().ok()))
            .is_some_and(|status| status.success());
        running.store(false, Ordering::SeqCst);
        let was_canceled = canceled.load(Ordering::SeqCst);

        if !was_canceled && exit_ok && request_rex_block_close(&block_id, &rex_env) {
            let _ = socket.shutdown(std::net::Shutdown::Both);
            return;
        }

        let closed_msg =
            build_data_closed_message(&block_id, &stream_id, total_bytes, was_canceled, exit_ok);
        let _ = send_json_line(&writer, &closed_msg);
        let _ = socket.shutdown(std::net::Shutdown::Both);
    });

    Ok(())
}

#[cfg(unix)]
fn parse_terminal_geometry(size: Option<&Value>) -> TerminalGeometry {
    let cols = size
        .and_then(|s| s.get("columns"))
        .and_then(Value::as_u64)
        .unwrap_or(80)
        .clamp(10, u16::MAX as u64) as u32;
    let rows = size
        .and_then(|s| s.get("rows"))
        .and_then(Value::as_u64)
        .unwrap_or(24)
        .clamp(4, u16::MAX as u64) as u32;
    let cell_w = size
        .and_then(|s| s.get("cell_width"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u16::MAX as u64) as u32;
    let cell_h = size
        .and_then(|s| s.get("cell_height"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u16::MAX as u64) as u32;
    TerminalGeometry {
        cols,
        rows,
        cell_w,
        cell_h,
    }
}

#[cfg(unix)]
fn geometry_to_pty_size(g: TerminalGeometry) -> PtySize {
    let cols = g.cols.clamp(10, u16::MAX as u32) as u16;
    let rows = g.rows.clamp(4, u16::MAX as u32) as u16;
    let pixel_width = (cols as u64)
        .saturating_mul(g.cell_w as u64)
        .min(u16::MAX as u64) as u16;
    let pixel_height = (rows as u64)
        .saturating_mul(g.cell_h as u64)
        .min(u16::MAX as u64) as u16;
    PtySize {
        rows,
        cols,
        pixel_width,
        pixel_height,
    }
}

fn parse_env_list(env: Option<&Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(arr) = env.and_then(Value::as_array) {
        for item in arr {
            if let Some(pair) = item.as_str()
                && let Some((k, v)) = pair.split_once('=')
            {
                out.push((k.to_string(), v.to_string()));
            }
        }
    } else if let Some(obj) = env.and_then(Value::as_object) {
        for (k, v) in obj {
            if let Some(val) = v.as_str() {
                out.push((k.clone(), val.to_string()));
            }
        }
    }
    out
}

fn resolve_rui_args(config: &BlockConfig, cwd: Option<&Path>) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(pr) = config.pr {
        args.push(pr.to_string());
        return args;
    }
    match config.mode.as_deref() {
        Some("local") => args.push("--local".to_string()),
        Some("prs") | Some("github") => {}
        _ => {
            // Default to GitHub PR list when the directory has a GitHub remote,
            // otherwise fall back to --local so non-GitHub git repos still work.
            let has_github = cwd
                .and_then(|d| detect_local_repo_at(d).ok().flatten())
                .is_some();
            if !has_github {
                args.push("--local".to_string());
            }
        }
    }
    args
}

fn build_rui_command(
    binary_path: &Path,
    config: &BlockConfig,
    block_id: &str,
    extra_env: &[(String, String)],
) -> CommandBuilder {
    let cwd = config
        .dir
        .as_deref()
        .map(PathBuf::from)
        .or_else(|| {
            extra_env
                .iter()
                .find(|(k, _)| k == "PWD")
                .map(|(_, v)| PathBuf::from(v))
        })
        .filter(|p| p.is_dir());

    let mut cmd = CommandBuilder::new(binary_path);
    for arg in resolve_rui_args(config, cwd.as_deref()) {
        cmd.arg(arg);
    }
    if let Some(dir) = &cwd {
        cmd.cwd(dir);
    }

    let mut has_term = false;
    let mut has_path = false;
    for (k, v) in extra_env {
        if k == "TERM" {
            has_term = true;
        }
        if k == "PATH" {
            has_path = true;
        }
        cmd.env(k, v);
    }
    if !has_term {
        cmd.env("TERM", "xterm-rex");
    }
    cmd.env("COLORTERM", "truecolor");
    cmd.env("REX_BLOCK", block_id);

    if !has_path {
        let mut path = std::env::var("PATH").unwrap_or_default();
        if let Ok(home) = std::env::var("HOME") {
            for extra in [
                format!("{home}/.cargo/bin"),
                format!("{home}/.local/bin"),
                "/usr/local/bin".to_string(),
                "/opt/homebrew/bin".to_string(),
            ] {
                if !path.split(':').any(|p| p == extra) {
                    if !path.is_empty() {
                        path.push(':');
                    }
                    path.push_str(&extra);
                }
            }
        }
        if !path.is_empty() {
            cmd.env("PATH", path);
        }
    }

    cmd
}

#[cfg(unix)]
fn pump_rex_frames_to_pty(
    mut socket: UnixStream,
    mut pty_writer: Box<dyn Write + Send>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    canceled: Arc<AtomicBool>,
) {
    let mut buf = Vec::with_capacity(16384);
    let mut chunk = [0u8; 8192];
    while !canceled.load(Ordering::SeqCst) {
        let n = match socket.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);

        let mut offset = 0usize;
        while buf.len().saturating_sub(offset) >= 5 {
            let kind = buf[offset];
            let len = u32::from_be_bytes([
                buf[offset + 1],
                buf[offset + 2],
                buf[offset + 3],
                buf[offset + 4],
            ]) as usize;
            if buf.len().saturating_sub(offset + 5) < len {
                break;
            }
            let payload = &buf[offset + 5..offset + 5 + len];
            match kind {
                1 => {
                    if pty_writer.write_all(payload).is_err() {
                        return;
                    }
                    let _ = pty_writer.flush();
                }
                2 if len == 16 => {
                    let cols = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
                    let rows = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
                    let cell_w =
                        u32::from_be_bytes([payload[8], payload[9], payload[10], payload[11]]);
                    let cell_h =
                        u32::from_be_bytes([payload[12], payload[13], payload[14], payload[15]]);
                    let next_size = PtySize {
                        rows: rows.clamp(4, u16::MAX as u32) as u16,
                        cols: cols.clamp(10, u16::MAX as u32) as u16,
                        pixel_width: (cols as u64)
                            .saturating_mul(cell_w as u64)
                            .min(u16::MAX as u64) as u16,
                        pixel_height: (rows as u64)
                            .saturating_mul(cell_h as u64)
                            .min(u16::MAX as u64) as u16,
                    };
                    if let Ok(guard) = master.lock() {
                        let _ = guard.resize(next_size);
                    }
                }
                _ => {}
            }
            offset += 5 + len;
        }
        if offset > 0 {
            buf.drain(..offset);
        }
    }
}

#[cfg(unix)]
fn pump_pty_to_rex_socket(
    mut pty_reader: Box<dyn Read + Send>,
    socket: &mut UnixStream,
    canceled: &AtomicBool,
) -> u64 {
    let mut total = 0u64;
    let mut chunk = [0u8; 16384];
    while !canceled.load(Ordering::SeqCst) {
        let n = match pty_reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if socket.write_all(&chunk[..n]).is_err() {
            break;
        }
        total += n as u64;
    }
    total
}

fn request_rex_block_close(block_id: &str, extra_env: &[(String, String)]) -> bool {
    let bin_dir = extra_env
        .iter()
        .find(|(k, _)| k == "REX_BIN_DIR")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var("REX_BIN_DIR").ok());
    let rex_bin = bin_dir
        .as_deref()
        .map(|dir| Path::new(dir).join("rex"))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("rex"));

    let mut cmd = std::process::Command::new(rex_bin);
    cmd.args(["block", "close", block_id]);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn build_data_closed_message(
    block_id: &str,
    stream_id: &Value,
    count: u64,
    was_canceled: bool,
    exit_ok: bool,
) -> Value {
    if !was_canceled && exit_ok {
        json!({
            "type": "data.closed",
            "block_id": block_id,
            "stream_id": stream_id,
            "count": count,
            "code": 0,
            "message": "",
            "terminal_result": "closed",
        })
    } else {
        json!({
            "type": "data.closed",
            "block_id": block_id,
            "stream_id": stream_id,
            "count": count,
            "code": 1,
            "message": if was_canceled { "canceled" } else { "process exited with error" },
            "terminal_result": "failed",
        })
    }
}

fn parse_plugin_pipes(raw: &str) -> Result<(i32, i32)> {
    let (r, w) = raw
        .trim()
        .split_once(',')
        .ok_or_else(|| anyhow!("REX_PLUGIN_PIPES must be '<read_fd>,<write_fd>'"))?;
    let read_fd = r
        .trim()
        .parse::<i32>()
        .context("invalid read fd in REX_PLUGIN_PIPES")?;
    let write_fd = w
        .trim()
        .parse::<i32>()
        .context("invalid write fd in REX_PLUGIN_PIPES")?;
    Ok((read_fd, write_fd))
}

#[cfg(unix)]
pub fn run_rex_plugin() -> Result<()> {
    let raw = std::env::var("REX_PLUGIN_PIPES")
        .context("REX_PLUGIN_PIPES is not set (rui rex-plugin is launched by Rex Server 1.1+)")?;
    let (read_fd, write_fd) = parse_plugin_pipes(&raw)?;
    let reader_file = unsafe { File::from_raw_fd(read_fd) };
    let writer_file = unsafe { File::from_raw_fd(write_fd) };
    let binary_path = std::env::current_exe().context("Failed to locate rui executable")?;
    run_rex_plugin_with_files(reader_file, writer_file, binary_path)
}

#[cfg(not(unix))]
pub fn run_rex_plugin() -> Result<()> {
    bail!("rui rex-plugin is currently supported on Unix systems only");
}

fn run_rex_plugin_with_files(
    reader_file: File,
    writer_file: File,
    binary_path: PathBuf,
) -> Result<()> {
    let mut host = PluginHost::new(writer_file, binary_path);
    let mut reader = BufReader::new(reader_file);
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if !host.handle_message(&msg)? {
            break;
        }
    }

    host.stop_all();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_plugin_pipes_and_decode_token() {
        assert_eq!(parse_plugin_pipes("3,4").unwrap(), (3, 4));
        assert!(parse_plugin_pipes("bad").is_err());

        let raw = [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let encoded = URL_SAFE_NO_PAD.encode(raw);
        assert_eq!(decode_token(&encoded).unwrap(), raw);
    }

    #[test]
    fn build_data_closed_message_distinguishes_clean_exit_from_failure() {
        let ok = build_data_closed_message("block:1", &json!(7), 123, false, true);
        assert_eq!(ok["type"], "data.closed");
        assert_eq!(ok["code"], 0);
        assert_eq!(ok["terminal_result"], "closed");
        assert_eq!(ok["count"], 123);

        let canceled = build_data_closed_message("block:1", &json!(7), 12, true, true);
        assert_eq!(canceled["code"], 1);
        assert_eq!(canceled["message"], "canceled");
        assert_eq!(canceled["terminal_result"], "failed");
    }

    #[test]
    fn resolve_rui_args_handles_pr_local_and_prs_modes() {
        assert_eq!(
            resolve_rui_args(
                &BlockConfig {
                    dir: None,
                    mode: Some("local".to_string()),
                    pr: None,
                },
                None
            ),
            vec!["--local"]
        );
        assert_eq!(
            resolve_rui_args(
                &BlockConfig {
                    dir: None,
                    mode: Some("prs".to_string()),
                    pr: None,
                },
                None
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            resolve_rui_args(
                &BlockConfig {
                    dir: None,
                    mode: None,
                    pr: Some(42),
                },
                None
            ),
            vec!["42"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn plugin_host_handles_hello_create_state_and_shutdown_over_pipes() {
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("state");

        // Create two UnixStream pairs to simulate Rex's bidirectional pipes.
        let (mut to_plugin, plugin_in) = UnixStream::pair().unwrap();
        let (plugin_out, from_plugin) = UnixStream::pair().unwrap();

        let in_file: File = std::os::fd::OwnedFd::from(plugin_in).into();
        let out_file: File = std::os::fd::OwnedFd::from(plugin_out).into();
        let fake_bin = PathBuf::from("/bin/true");

        let handle = thread::spawn(move || {
            run_rex_plugin_with_files(in_file, out_file, fake_bin).unwrap();
        });

        let mut reader = BufReader::new(from_plugin);
        let mut send_and_recv = |msg: Value| -> Value {
            let mut bytes = serde_json::to_vec(&msg).unwrap();
            bytes.push(b'\n');
            to_plugin.write_all(&bytes).unwrap();
            to_plugin.flush().unwrap();
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        };

        let welcome = send_and_recv(json!({
            "type": "hello",
            "api_revision": 77,
            "data_endpoint": dir.path().join("data.sock").display().to_string(),
            "state_dir": state_dir.display().to_string(),
        }));
        assert_eq!(welcome["type"], "welcome");
        assert_eq!(welcome["creators"][0]["name"], CREATOR_NAME);
        assert_eq!(welcome["creators"][0]["flavors"][0]["name"], FLAVOR_SHORT);

        let created = send_and_recv(json!({
            "type": "block.create",
            "id": 1,
            "block_id": "block:abc123",
            "options": { "dir": "/tmp/repo", "mode": "local" }
        }));
        assert_eq!(created["type"], "reply");
        assert_eq!(created["id"], 1);

        let st = send_and_recv(json!({
            "type": "block.call",
            "id": 2,
            "block_id": "block:abc123",
            "method": "state",
            "args": {}
        }));
        assert_eq!(st["result"]["dir"], "/tmp/repo");
        assert_eq!(st["result"]["mode"], "local");
        assert_eq!(st["result"]["running"], false);

        let bye = send_and_recv(json!({ "type": "shutdown" }));
        assert_eq!(bye["type"], "bye");
        handle.join().unwrap();
    }
}
