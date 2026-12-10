use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Value, json};

pub const CONTROL_SUBPROTOCOL: &str = "rex.control.v1";
pub const TERMINAL_DATA_SUBPROTOCOL: &str = "rex.data.terminal.v1";
const CONTROL_API_REVISION: u32 = 25;
const CONTROL_API_MIN_REVISION: u32 = 1;
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_REX_APC_BYTES: usize = 64 * 1024;

static NONCE_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RexEndpoint {
    #[cfg(unix)]
    Unix(PathBuf),
    Tcp(String),
}

impl RexEndpoint {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        #[cfg(unix)]
        if let Some(rest) = trimmed.strip_prefix("unix://") {
            let path = PathBuf::from(rest);
            return (!path.as_os_str().is_empty()).then_some(Self::Unix(path));
        }
        #[cfg(unix)]
        if let Some(rest) = trimmed.strip_prefix("unix:") {
            let path = PathBuf::from(rest);
            return (!path.as_os_str().is_empty()).then_some(Self::Unix(path));
        }
        #[cfg(unix)]
        if trimmed.starts_with('/') {
            return Some(Self::Unix(PathBuf::from(trimmed)));
        }
        for prefix in ["ws://", "http://"] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let addr = rest.split('/').next().unwrap_or("").trim();
                if !addr.is_empty() {
                    return Some(Self::Tcp(addr.to_string()));
                }
            }
        }
        if trimmed.contains(':') && !trimmed.contains("://") {
            return Some(Self::Tcp(trimmed.to_string()));
        }
        None
    }

    pub fn discover_fast() -> Option<Self> {
        Self::discover_fast_with_env(|name| std::env::var(name).ok(), |path| path.exists())
    }

    fn discover_fast_with_env(
        env: impl Fn(&str) -> Option<String>,
        exists: impl Fn(&Path) -> bool,
    ) -> Option<Self> {
        if let Some(raw) = env("REX_SERVER")
            && let Some(endpoint) = Self::parse(&raw)
        {
            return Some(endpoint);
        }
        #[cfg(unix)]
        if let Some(runtime_dir) = env("XDG_RUNTIME_DIR")
            && !runtime_dir.is_empty()
        {
            let socket = PathBuf::from(runtime_dir).join("rex").join("server.sock");
            if exists(&socket) {
                return Some(Self::Unix(socket));
            }
        }
        None
    }

    /// Discovers the Rex server endpoint, falling back to `rex whoami --json`
    /// when environment variables and the default Linux runtime socket are absent
    /// (for example on macOS or custom server setups).
    pub fn discover() -> Option<Self> {
        if let Some(endpoint) = Self::discover_fast() {
            return Some(endpoint);
        }
        discover_via_cli()
    }

    pub fn is_available_fast() -> bool {
        Self::discover_fast().is_some()
    }

    fn connect(&self, timeout: Option<Duration>) -> Result<Transport> {
        match self {
            #[cfg(unix)]
            Self::Unix(path) => {
                let stream = UnixStream::connect(path).with_context(|| {
                    format!("Could not connect to Rex server at {}", path.display())
                })?;
                stream.set_read_timeout(timeout)?;
                stream.set_write_timeout(timeout)?;
                Ok(Transport::Unix(stream))
            }
            Self::Tcp(addr) => {
                let stream = TcpStream::connect(addr)
                    .with_context(|| format!("Could not connect to Rex server at {addr}"))?;
                stream.set_read_timeout(timeout)?;
                stream.set_write_timeout(timeout)?;
                Ok(Transport::Tcp(stream))
            }
        }
    }
}

fn discover_via_cli() -> Option<RexEndpoint> {
    let program = std::env::var_os("REX_BIN_DIR")
        .map(|dir| PathBuf::from(dir).join("rex"))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("rex"));
    let output = std::process::Command::new(program)
        .args(["whoami", "--json", "--autostart=false"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: Value = serde_json::from_slice(&output.stdout).ok()?;
    RexEndpoint::parse(json.get("endpoint")?.as_str()?)
}

enum Transport {
    #[cfg(unix)]
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Transport {
    fn try_clone(&self) -> io::Result<Self> {
        match self {
            #[cfg(unix)]
            Self::Unix(stream) => Ok(Self::Unix(stream.try_clone()?)),
            Self::Tcp(stream) => Ok(Self::Tcp(stream.try_clone()?)),
        }
    }

    fn shutdown(&self) {
        match self {
            #[cfg(unix)]
            Self::Unix(stream) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
            Self::Tcp(stream) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

impl Read for Transport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            #[cfg(unix)]
            Self::Unix(stream) => stream.read(buf),
            Self::Tcp(stream) => stream.read(buf),
        }
    }
}

impl Write for Transport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            #[cfg(unix)]
            Self::Unix(stream) => stream.write(buf),
            Self::Tcp(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            #[cfg(unix)]
            Self::Unix(stream) => stream.flush(),
            Self::Tcp(stream) => stream.flush(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    Text(String),
    Binary(Vec<u8>),
    Close(Option<u16>, String),
}

struct WsReader {
    reader: BufReader<Transport>,
}

struct WsWriter {
    writer: Transport,
}

impl WsWriter {
    fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mask = next_mask_key();
        let mut header = Vec::with_capacity(14);
        header.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len < 126 {
            header.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            header.push(0x80 | 126);
            header.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(len as u64).to_be_bytes());
        }
        header.extend_from_slice(&mask);
        self.writer.write_all(&header)?;
        if !payload.is_empty() {
            let mut masked = payload.to_vec();
            for (index, byte) in masked.iter_mut().enumerate() {
                *byte ^= mask[index & 3];
            }
            self.writer.write_all(&masked)?;
        }
        self.writer.flush()
    }

    fn send_text(&mut self, text: &str) -> io::Result<()> {
        self.write_frame(0x1, text.as_bytes())
    }

    fn send_binary(&mut self, data: &[u8]) -> io::Result<()> {
        self.write_frame(0x2, data)
    }

    fn send_pong(&mut self, data: &[u8]) -> io::Result<()> {
        self.write_frame(0xA, data)
    }

    fn send_close(&mut self, code: u16) -> io::Result<()> {
        self.write_frame(0x8, &code.to_be_bytes())
    }

    fn shutdown(&self) {
        self.writer.shutdown();
    }
}

impl WsReader {
    fn read_raw_frame(&mut self) -> Result<(bool, u8, Vec<u8>)> {
        let mut head = [0u8; 2];
        self.reader
            .read_exact(&mut head)
            .context("WebSocket connection closed")?;
        let fin = (head[0] & 0x80) != 0;
        let opcode = head[0] & 0x0f;
        let masked = (head[1] & 0x80) != 0;
        let len_code = head[1] & 0x7f;
        let len: usize = match len_code {
            0..=125 => usize::from(len_code),
            126 => {
                let mut ext = [0u8; 2];
                self.reader.read_exact(&mut ext)?;
                usize::from(u16::from_be_bytes(ext))
            }
            127 => {
                let mut ext = [0u8; 8];
                self.reader.read_exact(&mut ext)?;
                let raw = u64::from_be_bytes(ext);
                usize::try_from(raw).context("WebSocket frame too large")?
            }
            _ => unreachable!(),
        };
        if len > MAX_FRAME_BYTES {
            bail!("WebSocket frame exceeds {MAX_FRAME_BYTES} bytes");
        }
        let mask = if masked {
            let mut m = [0u8; 4];
            self.reader.read_exact(&mut m)?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; len];
        if len > 0 {
            self.reader.read_exact(&mut payload)?;
        }
        if let Some(mask) = mask {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index & 3];
            }
        }
        Ok((fin, opcode, payload))
    }

    fn read_message(&mut self, writer: &Mutex<WsWriter>) -> Result<WsMessage> {
        let mut fragmented_opcode: Option<u8> = None;
        let mut buffer = Vec::new();
        loop {
            let (fin, opcode, payload) = self.read_raw_frame()?;
            match opcode {
                0x9 => {
                    if let Ok(mut guard) = writer.lock() {
                        let _ = guard.send_pong(&payload);
                    }
                    continue;
                }
                0xA => continue,
                0x8 => {
                    let (code, reason) = if payload.len() >= 2 {
                        let code = u16::from_be_bytes([payload[0], payload[1]]);
                        let reason = String::from_utf8_lossy(&payload[2..]).into_owned();
                        (Some(code), reason)
                    } else {
                        (None, String::new())
                    };
                    return Ok(WsMessage::Close(code, reason));
                }
                0x1 | 0x2 => {
                    if fin && fragmented_opcode.is_none() {
                        return decode_data_message(opcode, payload);
                    }
                    fragmented_opcode = Some(opcode);
                    buffer.clear();
                    buffer.extend_from_slice(&payload);
                    if fin {
                        let op = fragmented_opcode.take().unwrap_or(opcode);
                        return decode_data_message(op, std::mem::take(&mut buffer));
                    }
                }
                0x0 => {
                    let Some(op) = fragmented_opcode else {
                        bail!("Unexpected WebSocket continuation frame");
                    };
                    if buffer.len() + payload.len() > MAX_FRAME_BYTES {
                        bail!("Fragmented WebSocket message exceeds {MAX_FRAME_BYTES} bytes");
                    }
                    buffer.extend_from_slice(&payload);
                    if fin {
                        return decode_data_message(op, std::mem::take(&mut buffer));
                    }
                }
                other => bail!("Unsupported WebSocket opcode 0x{other:x}"),
            }
        }
    }
}

fn decode_data_message(opcode: u8, payload: Vec<u8>) -> Result<WsMessage> {
    match opcode {
        0x1 => Ok(WsMessage::Text(
            String::from_utf8(payload).context("Invalid UTF-8 in WebSocket text frame")?,
        )),
        0x2 => Ok(WsMessage::Binary(payload)),
        other => bail!("Unexpected WebSocket data opcode 0x{other:x}"),
    }
}

fn ws_connect(
    endpoint: &RexEndpoint,
    path: &str,
    subprotocol: &str,
    timeout: Option<Duration>,
) -> Result<(WsReader, Arc<Mutex<WsWriter>>)> {
    let mut stream = endpoint.connect(timeout)?;
    let key_bytes = next_ws_key_bytes();
    let key = STANDARD.encode(key_bytes);
    let request = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: localhost\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\n\
         Sec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Protocol: {subprotocol}\r\n\
         \r\n"
    );
    stream.write_all(request.as_bytes())?;
    stream.flush()?;

    let write_half = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .context("Could not read WebSocket handshake response")?;
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    if status_code != 101 {
        bail!(
            "Rex WebSocket handshake failed ({}): {}",
            path,
            status_line.trim()
        );
    }

    let expected_accept = websocket_accept_key(&key);
    let mut saw_accept = false;
    let mut saw_protocol: Option<String> = None;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("sec-websocket-accept") {
                if value != expected_accept {
                    bail!("Invalid Sec-WebSocket-Accept from Rex server");
                }
                saw_accept = true;
            } else if name.eq_ignore_ascii_case("sec-websocket-protocol") {
                saw_protocol = Some(value.to_string());
            }
        }
    }
    if !saw_accept {
        bail!("Missing Sec-WebSocket-Accept header from Rex server");
    }
    if let Some(proto) = saw_protocol.as_deref()
        && proto != subprotocol
    {
        bail!("Rex server negotiated unexpected subprotocol {proto:?} (expected {subprotocol:?})");
    }

    Ok((
        WsReader { reader },
        Arc::new(Mutex::new(WsWriter { writer: write_half })),
    ))
}

fn next_ws_key_bytes() -> [u8; 16] {
    let seq = NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = u64::from(std::process::id());
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&(nanos ^ seq.rotate_left(17)).to_le_bytes());
    out[8..].copy_from_slice(&(pid.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ seq).to_le_bytes());
    out
}

fn next_mask_key() -> [u8; 4] {
    let seq = NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    (nanos ^ (seq as u32).rotate_left(7) ^ std::process::id()).to_le_bytes()
}

pub fn websocket_accept_key(sec_websocket_key: &str) -> String {
    let mut input = Vec::with_capacity(sec_websocket_key.len() + WS_GUID.len());
    input.extend_from_slice(sec_websocket_key.as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    STANDARD.encode(sha1(&input))
}

/// FIPS 180-4 SHA-1 (used strictly for RFC 6455 Sec-WebSocket-Accept verification).
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc_u32),
                _ => (b ^ c ^ d, 0xca62_c1d6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut digest = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

fn client_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "freebsd") {
        "freebsd"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "other"
    }
}

fn build_hello_json() -> String {
    json!({
        "type": "hello",
        "api_revision": CONTROL_API_REVISION,
        "api_min_revision": CONTROL_API_MIN_REVISION,
        "client": {
            "kind": "app",
            "platform": client_platform(),
            "name": "rui",
            "version": env!("CARGO_PKG_VERSION"),
        }
    })
    .to_string()
}

/// Synchronous Rex control connection (`rex.control.v1`) for short-lived RPC calls.
pub struct RexControlClient {
    reader: WsReader,
    writer: Arc<Mutex<WsWriter>>,
    next_id: u64,
}

impl RexControlClient {
    pub fn connect(endpoint: &RexEndpoint) -> Result<Self> {
        Self::connect_with_timeout(endpoint, Some(Duration::from_secs(10)))
    }

    pub fn connect_with_timeout(endpoint: &RexEndpoint, timeout: Option<Duration>) -> Result<Self> {
        let (mut reader, writer) =
            ws_connect(endpoint, "/api/control", CONTROL_SUBPROTOCOL, timeout)?;
        {
            let mut guard = writer.lock().map_err(|_| anyhow!("Rex writer poisoned"))?;
            guard.send_text(&build_hello_json())?;
        }
        let welcome_msg = reader.read_message(&writer)?;
        let WsMessage::Text(text) = welcome_msg else {
            bail!("Expected JSON welcome message from Rex server");
        };
        let welcome: Value =
            serde_json::from_str(&text).context("Invalid JSON in Rex welcome message")?;
        if welcome.get("type").and_then(Value::as_str) != Some("welcome") {
            bail!("Unexpected first Rex control message: {text}");
        }
        if welcome.get("protocol").and_then(Value::as_str) != Some(CONTROL_SUBPROTOCOL) {
            bail!("Unexpected Rex control protocol in welcome: {text}");
        }
        Ok(Self {
            reader,
            writer,
            next_id: 1,
        })
    }

    pub fn call(&mut self, method: &str, payload: Option<Value>) -> Result<Value> {
        let id = self.next_id.to_string();
        self.next_id += 1;
        let mut req = json!({
            "type": "request",
            "id": id,
            "method": method,
        });
        if let Some(payload) = payload {
            req["payload"] = payload;
        }
        {
            let mut guard = self
                .writer
                .lock()
                .map_err(|_| anyhow!("Rex writer poisoned"))?;
            guard.send_text(&req.to_string())?;
        }

        loop {
            match self.reader.read_message(&self.writer)? {
                WsMessage::Text(text) => {
                    let msg: Value = serde_json::from_str(&text)
                        .context("Invalid JSON on Rex control connection")?;
                    if msg.get("type").and_then(Value::as_str) != Some("response") {
                        continue;
                    }
                    if msg.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                        continue;
                    }
                    if let Some(error) = msg.get("error").filter(|v| !v.is_null()) {
                        let code = error.get("code").and_then(Value::as_str).unwrap_or("error");
                        let message = error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("Rex RPC error");
                        bail!("Rex {method} failed ({code}): {message}");
                    }
                    return Ok(msg.get("payload").cloned().unwrap_or(Value::Null));
                }
                WsMessage::Binary(_) => continue,
                WsMessage::Close(code, reason) => {
                    bail!("Rex control connection closed ({code:?}): {reason}");
                }
            }
        }
    }

    pub fn block_method(
        &mut self,
        session_id: &str,
        block_id: &str,
        full_method: &str,
        args: Option<Value>,
    ) -> Result<Value> {
        let mut payload = json!({
            "session_id": session_id,
            "block_id": block_id,
        });
        if let Some(args) = args {
            payload["args"] = args;
        }
        self.call(full_method, Some(payload))
    }

    /// Promotes this control client into a long-lived background-read handle
    /// that automatically answers server keepalive pings while handling calls.
    pub fn into_live(self) -> RexLiveControl {
        let pending: Arc<Mutex<HashMap<String, mpsc::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let reader_pending = Arc::clone(&pending);
        let reader_writer = Arc::clone(&self.writer);
        let mut reader = self.reader;
        std::thread::spawn(move || {
            let failure = loop {
                match reader.read_message(&reader_writer) {
                    Ok(WsMessage::Text(text)) => {
                        let Ok(msg) = serde_json::from_str::<Value>(&text) else {
                            continue;
                        };
                        if msg.get("type").and_then(Value::as_str) != Some("response") {
                            continue;
                        }
                        let Some(id) = msg.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        let tx = reader_pending
                            .lock()
                            .ok()
                            .and_then(|mut map| map.remove(id));
                        if let Some(tx) = tx {
                            let reply = if let Some(error) =
                                msg.get("error").filter(|v| !v.is_null())
                            {
                                let code =
                                    error.get("code").and_then(Value::as_str).unwrap_or("error");
                                let message = error
                                    .get("message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("Rex RPC error");
                                Err(anyhow!("Rex RPC failed ({code}): {message}"))
                            } else {
                                Ok(msg.get("payload").cloned().unwrap_or(Value::Null))
                            };
                            let _ = tx.send(reply);
                        }
                    }
                    Ok(WsMessage::Binary(_)) => continue,
                    Ok(WsMessage::Close(code, reason)) => {
                        break format!("Rex control connection closed ({code:?}): {reason}");
                    }
                    Err(error) => break format!("Rex control connection lost: {error:#}"),
                }
            };
            if let Ok(mut map) = reader_pending.lock() {
                for (_, tx) in map.drain() {
                    let _ = tx.send(Err(anyhow!("{failure}")));
                }
            }
        });
        RexLiveControl {
            writer: self.writer,
            pending,
            next_id: AtomicU64::new(self.next_id),
        }
    }
}

/// Thread-safe long-lived Rex control connection (keeps keepalive pings alive).
pub struct RexLiveControl {
    writer: Arc<Mutex<WsWriter>>,
    pending: Arc<Mutex<HashMap<String, mpsc::Sender<Result<Value>>>>>,
    next_id: AtomicU64,
}

impl RexLiveControl {
    pub fn connect(endpoint: &RexEndpoint) -> Result<Self> {
        Ok(RexControlClient::connect_with_timeout(endpoint, None)?.into_live())
    }

    pub fn call(&self, method: &str, payload: Option<Value>) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        let mut req = json!({
            "type": "request",
            "id": id,
            "method": method,
        });
        if let Some(payload) = payload {
            req["payload"] = payload;
        }
        let (tx, rx) = mpsc::channel();
        {
            let mut map = self
                .pending
                .lock()
                .map_err(|_| anyhow!("Rex pending map poisoned"))?;
            map.insert(id.clone(), tx);
        }
        let send_res = {
            let mut guard = self
                .writer
                .lock()
                .map_err(|_| anyhow!("Rex writer poisoned"))?;
            guard.send_text(&req.to_string())
        };
        if let Err(error) = send_res {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&id);
            }
            return Err(error).with_context(|| format!("Could not send Rex {method} request"));
        }
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| anyhow!("Timed out waiting for Rex {method} reply"))?
    }

    pub fn block_method(
        &self,
        session_id: &str,
        block_id: &str,
        full_method: &str,
        args: Option<Value>,
    ) -> Result<Value> {
        let mut payload = json!({
            "session_id": session_id,
            "block_id": block_id,
        });
        if let Some(args) = args {
            payload["args"] = args;
        }
        self.call(full_method, Some(payload))
    }

    pub fn close(&self) {
        if let Ok(mut guard) = self.writer.lock() {
            let _ = guard.send_close(1000);
            guard.shutdown();
        }
    }
}

impl Drop for RexLiveControl {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RexDataWelcome {
    pub reconnect_token: [u8; 16],
    pub resume_ttl_ms: u32,
    pub channel_nonce: u64,
}

/// Connected `rex.data.terminal.v1` stream after the HELLO/WELCOME handshake.
pub struct RexTerminalDataStream {
    reader: WsReader,
    writer: Arc<Mutex<WsWriter>>,
    pub welcome: RexDataWelcome,
    pending: Vec<u8>,
    pending_offset: usize,
    eof: bool,
}

impl RexTerminalDataStream {
    pub fn connect(endpoint: &RexEndpoint, ticket_b64url: &str) -> Result<Self> {
        let ticket = URL_SAFE_NO_PAD
            .decode(ticket_b64url)
            .context("Invalid base64url ticket from Rex data.connect")?;
        if ticket.len() != 16 {
            bail!(
                "Unexpected Rex data ticket length: {} (expected 16)",
                ticket.len()
            );
        }
        let (mut reader, writer) =
            ws_connect(endpoint, "/api/data", TERMINAL_DATA_SUBPROTOCOL, None)?;
        let mut hello = [0u8; 17];
        hello[0] = 0x01;
        hello[1..17].copy_from_slice(&ticket);
        {
            let mut guard = writer
                .lock()
                .map_err(|_| anyhow!("Rex data writer poisoned"))?;
            guard.send_binary(&hello)?;
        }

        let welcome_msg = reader.read_message(&writer)?;
        let WsMessage::Binary(bytes) = welcome_msg else {
            bail!("Expected binary WELCOME/REJECT on Rex data connection");
        };
        let welcome = parse_data_handshake_reply(&bytes)?;
        Ok(Self {
            reader,
            writer,
            welcome,
            pending: Vec::new(),
            pending_offset: 0,
            eof: false,
        })
    }

    /// Reads the next chunk of live terminal stream bytes (or `Ok(None)` on clean close).
    pub fn read_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        if self.pending_offset < self.pending.len() {
            let chunk = self.pending[self.pending_offset..].to_vec();
            self.pending.clear();
            self.pending_offset = 0;
            return Ok(Some(chunk));
        }
        if self.eof {
            return Ok(None);
        }
        match self.reader.read_message(&self.writer)? {
            WsMessage::Binary(bytes) => Ok(Some(bytes)),
            WsMessage::Text(_) => Ok(Some(Vec::new())),
            WsMessage::Close(Some(1000 | 4000), _) => {
                self.eof = true;
                Ok(None)
            }
            WsMessage::Close(code, reason) => {
                self.eof = true;
                bail!("Rex terminal stream closed ({code:?}): {reason}");
            }
        }
    }

    pub fn close_handle(&self) -> RexStreamCloser {
        RexStreamCloser {
            writer: Arc::clone(&self.writer),
        }
    }
}

impl Read for RexTerminalDataStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.pending_offset >= self.pending.len() {
            if self.eof {
                return Ok(0);
            }
            match self.reader.read_message(&self.writer) {
                Ok(WsMessage::Binary(bytes)) => {
                    if bytes.is_empty() {
                        continue;
                    }
                    self.pending = bytes;
                    self.pending_offset = 0;
                }
                Ok(WsMessage::Text(_)) => continue,
                Ok(WsMessage::Close(Some(1000 | 4000), _)) => {
                    self.eof = true;
                    return Ok(0);
                }
                Ok(WsMessage::Close(code, reason)) => {
                    self.eof = true;
                    return Err(io::Error::other(format!(
                        "Rex terminal stream closed ({code:?}): {reason}"
                    )));
                }
                Err(error) => {
                    self.eof = true;
                    return Err(io::Error::other(error.to_string()));
                }
            }
        }
        let available = &self.pending[self.pending_offset..];
        let count = available.len().min(buf.len());
        buf[..count].copy_from_slice(&available[..count]);
        self.pending_offset += count;
        if self.pending_offset >= self.pending.len() {
            self.pending.clear();
            self.pending_offset = 0;
        }
        Ok(count)
    }
}

#[derive(Clone)]
pub struct RexStreamCloser {
    writer: Arc<Mutex<WsWriter>>,
}

impl RexStreamCloser {
    pub fn close(&self) {
        if let Ok(mut guard) = self.writer.lock() {
            let _ = guard.send_close(1000);
            guard.shutdown();
        }
    }
}

pub fn parse_data_handshake_reply(bytes: &[u8]) -> Result<RexDataWelcome> {
    if bytes.is_empty() {
        bail!("Empty Rex data handshake reply");
    }
    match bytes[0] {
        0x81 => {
            if bytes.len() != 32 {
                bail!("Invalid Rex WELCOME length: {} (expected 32)", bytes.len());
            }
            let mut reconnect_token = [0u8; 16];
            reconnect_token.copy_from_slice(&bytes[1..17]);
            let resume_ttl_ms = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
            let channel_nonce = u64::from_le_bytes([
                bytes[24], bytes[25], bytes[26], bytes[27], bytes[28], bytes[29], bytes[30],
                bytes[31],
            ]);
            if channel_nonce == 0 {
                bail!("Invalid Rex WELCOME: channel nonce is zero");
            }
            Ok(RexDataWelcome {
                reconnect_token,
                resume_ttl_ms,
                channel_nonce,
            })
        }
        0x82 => {
            let reason = bytes.get(1).copied().unwrap_or(0);
            let label = match reason {
                0x01 => "unknown or expired ticket",
                0x02 => "duplicate data connection for this block",
                0x03 => "stream unavailable",
                0x04 => "connection limit reached",
                0x05 => "malformed handshake",
                0x06 => "server error",
                0x07 => "subprotocol mismatch",
                _ => "unknown reason",
            };
            bail!("Rex data handshake rejected (0x{reason:02x}: {label})");
        }
        other => bail!("Unexpected Rex data handshake message 0x{other:02x}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RexStreamEvent {
    Vt(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    ChildExited { exit_code: i32 },
}

/// Splits live `rex.data.terminal.v1` bytes into normal VT output and
/// authenticated `ESC _ rex1;<nonce>;<json> ESC \` control messages.
pub struct RexStreamSplitter {
    prefix: Vec<u8>,
    state: SplitterState,
    apc_buf: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SplitterState {
    Ground,
    SawEsc,
    InApc,
    InApcEsc,
}

impl RexStreamSplitter {
    pub fn new(channel_nonce: u64) -> Self {
        Self {
            prefix: format!("rex1;{channel_nonce};").into_bytes(),
            state: SplitterState::Ground,
            apc_buf: Vec::new(),
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<RexStreamEvent> {
        let mut events = Vec::new();
        let mut vt = Vec::new();
        let flush_vt = |vt: &mut Vec<u8>, events: &mut Vec<RexStreamEvent>| {
            if !vt.is_empty() {
                events.push(RexStreamEvent::Vt(std::mem::take(vt)));
            }
        };

        for &byte in bytes {
            match self.state {
                SplitterState::Ground => {
                    if byte == 0x1b {
                        self.state = SplitterState::SawEsc;
                    } else {
                        vt.push(byte);
                    }
                }
                SplitterState::SawEsc => {
                    if byte == b'_' {
                        self.apc_buf.clear();
                        self.state = SplitterState::InApc;
                    } else if byte == 0x1b {
                        vt.push(0x1b);
                    } else {
                        vt.push(0x1b);
                        vt.push(byte);
                        self.state = SplitterState::Ground;
                    }
                }
                SplitterState::InApc => {
                    if byte == 0x1b {
                        self.state = SplitterState::InApcEsc;
                    } else {
                        self.apc_buf.push(byte);
                        // Bail out early if the APC payload cannot possibly match
                        // `rex1;<nonce>;` (e.g. Kitty graphics `G...`) or grows too large.
                        let prefix_len = self.prefix.len();
                        let mismatch = self.apc_buf.len() <= prefix_len
                            && self.apc_buf != self.prefix[..self.apc_buf.len()];
                        if mismatch || self.apc_buf.len() > MAX_REX_APC_BYTES {
                            vt.extend_from_slice(b"\x1b_");
                            vt.extend_from_slice(&self.apc_buf);
                            self.apc_buf.clear();
                            self.state = SplitterState::Ground;
                        }
                    }
                }
                SplitterState::InApcEsc => {
                    if byte == b'\\' {
                        if let Some(json_bytes) = self.apc_buf.strip_prefix(self.prefix.as_slice())
                        {
                            if let Some(event) = parse_rex_stream_control(json_bytes) {
                                flush_vt(&mut vt, &mut events);
                                events.push(event);
                            }
                        } else {
                            vt.extend_from_slice(b"\x1b_");
                            vt.extend_from_slice(&self.apc_buf);
                            vt.extend_from_slice(b"\x1b\\");
                        }
                        self.apc_buf.clear();
                        self.state = SplitterState::Ground;
                    } else {
                        self.apc_buf.push(0x1b);
                        if byte == 0x1b {
                            // Stay in InApcEsc in case next byte is '\\'.
                        } else {
                            self.apc_buf.push(byte);
                            self.state = SplitterState::InApc;
                        }
                        if self.apc_buf.len() > MAX_REX_APC_BYTES {
                            vt.extend_from_slice(b"\x1b_");
                            vt.extend_from_slice(&self.apc_buf);
                            self.apc_buf.clear();
                            self.state = SplitterState::Ground;
                        }
                    }
                }
            }
        }

        flush_vt(&mut vt, &mut events);
        events
    }
}

fn parse_rex_stream_control(json_bytes: &[u8]) -> Option<RexStreamEvent> {
    let value: Value = serde_json::from_slice(json_bytes).ok()?;
    match value.get("type")?.as_str()? {
        "resize" => {
            let cols = value.get("cols")?.as_u64()?.clamp(1, u16::MAX as u64) as u16;
            let rows = value.get("rows")?.as_u64()?.clamp(1, u16::MAX as u64) as u16;
            Some(RexStreamEvent::Resize { cols, rows })
        }
        "child_exited" => {
            let exit_code = value.get("exit_code")?.as_i64()? as i32;
            Some(RexStreamEvent::ChildExited { exit_code })
        }
        // Spec: skip types we don't handle (e.g. `theme`, future types).
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::net::UnixListener;

    #[test]
    fn sha1_and_websocket_accept_key_match_rfc_vectors() {
        let abc = sha1(b"abc");
        let hex: String = abc.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            websocket_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn endpoint_parsing_and_fast_discovery_respect_env_and_runtime_socket() {
        assert_eq!(
            RexEndpoint::parse("unix:///run/user/1000/rex/server.sock"),
            Some(RexEndpoint::Unix(PathBuf::from(
                "/run/user/1000/rex/server.sock"
            )))
        );
        assert_eq!(
            RexEndpoint::parse("ws://127.0.0.1:9999/api/control"),
            Some(RexEndpoint::Tcp("127.0.0.1:9999".to_string()))
        );
        assert_eq!(RexEndpoint::parse("   "), None);

        let from_env = RexEndpoint::discover_fast_with_env(
            |name| match name {
                "REX_SERVER" => Some("unix:///custom/rex.sock".to_string()),
                "XDG_RUNTIME_DIR" => Some("/run/user/1000".to_string()),
                _ => None,
            },
            |_| true,
        );
        assert_eq!(
            from_env,
            Some(RexEndpoint::Unix(PathBuf::from("/custom/rex.sock")))
        );

        let from_xdg = RexEndpoint::discover_fast_with_env(
            |name| (name == "XDG_RUNTIME_DIR").then(|| "/run/user/1000".to_string()),
            |path| path == Path::new("/run/user/1000/rex/server.sock"),
        );
        assert_eq!(
            from_xdg,
            Some(RexEndpoint::Unix(PathBuf::from(
                "/run/user/1000/rex/server.sock"
            )))
        );
    }

    #[test]
    fn data_handshake_reply_parses_welcome_and_rejects_errors() {
        let mut welcome = [0u8; 32];
        welcome[0] = 0x81;
        welcome[1..17].copy_from_slice(&[7u8; 16]);
        welcome[20..24].copy_from_slice(&60_000u32.to_le_bytes());
        welcome[24..32].copy_from_slice(&123456789u64.to_le_bytes());

        let parsed = parse_data_handshake_reply(&welcome).unwrap();
        assert_eq!(parsed.reconnect_token, [7u8; 16]);
        assert_eq!(parsed.resume_ttl_ms, 60_000);
        assert_eq!(parsed.channel_nonce, 123456789);

        let reject = parse_data_handshake_reply(&[0x82, 0x07]).unwrap_err();
        assert!(reject.to_string().contains("subprotocol mismatch"));
    }

    #[test]
    fn stream_splitter_extracts_authenticated_rex_messages_across_chunks_and_passes_other_apc() {
        let mut splitter = RexStreamSplitter::new(42);
        let input = concat!(
            "hello",
            "\x1b_rex1;42;{\"type\":\"resize\",\"cols\":100,\"rows\":30}\x1b\\",
            "\x1b_rex1;99;{\"type\":\"resize\",\"cols\":1,\"rows\":1}\x1b\\",
            "\x1b_Ga=T;AAAA\x1b\\",
            "\x1b_rex1;42;{\"type\":\"child_exited\",\"exit_code\":0}\x1b\\",
            "world"
        );
        // Feed 3 bytes at a time to exercise chunk boundary transitions.
        let mut collected = Vec::new();
        for chunk in input.as_bytes().chunks(3) {
            collected.extend(splitter.push(chunk));
        }

        // Coalesce adjacent Vt events for clean comparison.
        let mut merged = Vec::new();
        for ev in collected {
            match (merged.last_mut(), ev) {
                (Some(RexStreamEvent::Vt(prev)), RexStreamEvent::Vt(next)) => {
                    prev.extend_from_slice(&next);
                }
                (_, ev) => merged.push(ev),
            }
        }
        assert_eq!(
            merged,
            vec![
                RexStreamEvent::Vt(b"hello".to_vec()),
                RexStreamEvent::Resize {
                    cols: 100,
                    rows: 30
                },
                RexStreamEvent::Vt(
                    b"\x1b_rex1;99;{\"type\":\"resize\",\"cols\":1,\"rows\":1}\x1b\\\x1b_Ga=T;AAAA\x1b\\"
                        .to_vec()
                ),
                RexStreamEvent::ChildExited { exit_code: 0 },
                RexStreamEvent::Vt(b"world".to_vec()),
            ]
        );
    }

    #[cfg(unix)]
    fn accept_ws_on_server(stream: &mut UnixStream) -> (String, String) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        reader.read_line(&mut req_line).unwrap();
        let path = req_line.split_whitespace().nth(1).unwrap().to_string();
        let mut key = String::new();
        let mut protocol = String::new();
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
                    protocol = v.trim().to_string();
                }
            }
        }
        let accept = websocket_accept_key(&key);
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\
             Sec-WebSocket-Protocol: {protocol}\r\n\
             \r\n"
        );
        stream.write_all(resp.as_bytes()).unwrap();
        stream.flush().unwrap();
        (path, protocol)
    }

    #[cfg(unix)]
    fn server_write_frame(stream: &mut UnixStream, opcode: u8, payload: &[u8]) {
        let mut out = Vec::new();
        out.push(0x80 | opcode);
        if payload.len() < 126 {
            out.push(payload.len() as u8);
        } else {
            out.push(126);
            out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        out.extend_from_slice(payload);
        stream.write_all(&out).unwrap();
        stream.flush().unwrap();
    }

    #[cfg(unix)]
    fn server_read_client_frame(stream: &mut UnixStream) -> (u8, Vec<u8>) {
        let mut head = [0u8; 2];
        stream.read_exact(&mut head).unwrap();
        let opcode = head[0] & 0x0f;
        assert_ne!(head[1] & 0x80, 0, "client frames must be masked");
        let len = match head[1] & 0x7f {
            n @ 0..=125 => usize::from(n),
            126 => {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).unwrap();
                usize::from(u16::from_be_bytes(ext))
            }
            _ => panic!("unexpected length"),
        };
        let mut mask = [0u8; 4];
        stream.read_exact(&mut mask).unwrap();
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).unwrap();
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
        (opcode, payload)
    }

    #[cfg(unix)]
    #[test]
    fn control_client_roundtrips_hello_ping_events_and_rpc_calls() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("rex.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, proto) = accept_ws_on_server(&mut stream);
            assert_eq!(path, "/api/control");
            assert_eq!(proto, CONTROL_SUBPROTOCOL);

            let (op, hello) = server_read_client_frame(&mut stream);
            assert_eq!(op, 0x1);
            let hello_json: Value = serde_json::from_slice(&hello).unwrap();
            assert_eq!(hello_json["type"], "hello");
            server_write_frame(
                &mut stream,
                0x1,
                br#"{"type":"welcome","protocol":"rex.control.v1","limits":{"max_message_bytes":1048576}}"#,
            );

            // Expect RPC request, send ping + event before response.
            let (_, req) = server_read_client_frame(&mut stream);
            let req_json: Value = serde_json::from_slice(&req).unwrap();
            assert_eq!(req_json["method"], "session.list");
            let id = req_json["id"].as_str().unwrap();

            server_write_frame(&mut stream, 0x9, b"hb");
            let (pong_op, pong_payload) = server_read_client_frame(&mut stream);
            assert_eq!(pong_op, 0xA);
            assert_eq!(pong_payload, b"hb");

            server_write_frame(
                &mut stream,
                0x1,
                br#"{"type":"event","seq":1,"payload":{"type":"session_created","payload":{}}}"#,
            );
            let resp = json!({
                "type": "response",
                "id": id,
                "seq": 1,
                "payload": {"sessions": [{"session_id": "session:1", "label": "work"}]}
            });
            server_write_frame(&mut stream, 0x1, resp.to_string().as_bytes());

            // Second call returns error.
            let (_, req2) = server_read_client_frame(&mut stream);
            let req2_json: Value = serde_json::from_slice(&req2).unwrap();
            let err_resp = json!({
                "type": "response",
                "id": req2_json["id"],
                "seq": 1,
                "error": {"code": "not_found", "message": "block not found", "status": 404}
            });
            server_write_frame(&mut stream, 0x1, err_resp.to_string().as_bytes());
        });

        let endpoint = RexEndpoint::Unix(sock);
        let mut client = RexControlClient::connect(&endpoint).unwrap();
        let list = client.call("session.list", None).unwrap();
        assert_eq!(list["sessions"][0]["label"], "work");
        let err = client.call("block.close", Some(json!({}))).unwrap_err();
        assert!(err.to_string().contains("not_found"));
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn terminal_data_stream_performs_hello_welcome_and_streams_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("rex-data.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let ticket_bytes = [0xab_u8; 16];
        let ticket = URL_SAFE_NO_PAD.encode(ticket_bytes);

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, proto) = accept_ws_on_server(&mut stream);
            assert_eq!(path, "/api/data");
            assert_eq!(proto, TERMINAL_DATA_SUBPROTOCOL);

            let (op, hello) = server_read_client_frame(&mut stream);
            assert_eq!(op, 0x2);
            assert_eq!(hello.len(), 17);
            assert_eq!(hello[0], 0x01);
            assert_eq!(&hello[1..], &ticket_bytes);

            let mut welcome = [0u8; 32];
            welcome[0] = 0x81;
            welcome[1..17].copy_from_slice(&[0xcd; 16]);
            welcome[20..24].copy_from_slice(&60_000u32.to_le_bytes());
            welcome[24..32].copy_from_slice(&777u64.to_le_bytes());
            server_write_frame(&mut stream, 0x2, &welcome);

            server_write_frame(&mut stream, 0x2, b"chunk-1");
            server_write_frame(&mut stream, 0x2, b"chunk-2");
            server_write_frame(&mut stream, 0x8, &1000u16.to_be_bytes());
        });

        let endpoint = RexEndpoint::Unix(sock);
        let mut data = RexTerminalDataStream::connect(&endpoint, &ticket).unwrap();
        assert_eq!(data.welcome.channel_nonce, 777);
        let mut first = [0u8; 7];
        data.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"chunk-1");
        assert_eq!(data.read_chunk().unwrap().as_deref(), Some(&b"chunk-2"[..]));
        assert_eq!(data.read_chunk().unwrap(), None);
        server.join().unwrap();
    }
}
