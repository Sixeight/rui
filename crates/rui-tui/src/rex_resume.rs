use std::fmt;
use std::io::{self, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

pub const TOKEN_ENV: &str = "OSC7577_TOKEN";
pub(crate) const MAX_SEQUENCE_BYTES: usize = 2048;
pub(crate) const MAX_ARGV_ELEMENTS: usize = 64;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ResumeToken(String);

impl ResumeToken {
    pub(crate) fn new(value: String) -> Option<Self> {
        (!value.is_empty()).then_some(Self(value))
    }

    fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl fmt::Debug for ResumeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResumeToken([REDACTED])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResumeTarget {
    pub argv: Vec<String>,
    pub cwd: Option<String>,
}

static CAPTURED_TOKEN: OnceLock<Option<ResumeToken>> = OnceLock::new();
static RESUME_EPOCH: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub(crate) static EPOCH_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Captures `OSC7577_TOKEN` and removes it from the process environment so
/// child processes cannot inherit the token and overwrite rui's resume record.
///
/// Must be called during single-threaded startup before spawning any threads.
pub fn take_token_from_env() {
    let _ = CAPTURED_TOKEN.get_or_init(|| {
        let token = std::env::var(TOKEN_ENV).ok().and_then(ResumeToken::new);
        if std::env::var_os(TOKEN_ENV).is_some() {
            // SAFETY: Called once at process startup before spawning threads.
            unsafe {
                std::env::remove_var(TOKEN_ENV);
            }
        }
        token
    });
}

pub(crate) fn active_token() -> Option<ResumeToken> {
    if let Some(captured) = CAPTURED_TOKEN.get() {
        return captured.clone();
    }
    std::env::var(TOKEN_ENV).ok().and_then(ResumeToken::new)
}

pub(crate) fn current_epoch() -> u64 {
    RESUME_EPOCH.load(Ordering::SeqCst)
}

/// Bumps the epoch when leaving the terminal temporarily (e.g. `$EDITOR`),
/// forcing a fresh OSC 7577 report upon return without sending `clear=1`.
pub(crate) fn notify_terminal_left() {
    RESUME_EPOCH.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn unix_timestamp_secs() -> Option<u64> {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    (secs > 0).then_some(secs)
}

fn has_control_char(value: &str) -> bool {
    value.chars().any(char::is_control)
}

fn is_valid_program_name(program: &str) -> bool {
    if program.is_empty() || has_control_char(program) {
        return false;
    }
    if Path::new(program).is_absolute() {
        return true;
    }
    !program.starts_with('-') && !program.contains('/') && !program.contains('\\')
}

pub(crate) fn encode_report(
    pid: u32,
    time: u64,
    target: &ResumeTarget,
    token: &ResumeToken,
) -> Option<Vec<u8>> {
    if pid == 0 || time == 0 {
        return None;
    }
    if target.argv.is_empty() || target.argv.len() > MAX_ARGV_ELEMENTS {
        return None;
    }
    if !is_valid_program_name(&target.argv[0]) {
        return None;
    }
    if target.argv.iter().any(|arg| has_control_char(arg)) {
        return None;
    }

    let mut body = format!("pid={pid}:time={time}:argv=");
    for (index, arg) in target.argv.iter().enumerate() {
        if index > 0 {
            body.push(',');
        }
        body.push_str(&STANDARD.encode(arg.as_bytes()));
    }

    if let Some(cwd) = target.cwd.as_deref() {
        if cwd.is_empty() || has_control_char(cwd) || !Path::new(cwd).is_absolute() {
            return None;
        }
        body.push_str(":cwd=");
        body.push_str(&STANDARD.encode(cwd.as_bytes()));
    }

    finalize_osc(&body, token)
}

pub(crate) fn encode_clear(pid: u32, time: u64, token: &ResumeToken) -> Option<Vec<u8>> {
    if pid == 0 || time == 0 {
        return None;
    }
    let body = format!("pid={pid}:time={time}:clear=1");
    finalize_osc(&body, token)
}

pub(crate) fn write_batch(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    out.write_all(bytes)?;
    out.flush()
}

fn finalize_osc(body_before_mac: &str, token: &ResumeToken) -> Option<Vec<u8>> {
    // `\x1b]7577;` (7) + body + `:mac=` (5) + hex64 (64) + `\x1b\\` (2)
    let total_len = 7 + body_before_mac.len() + 5 + 64 + 2;
    if total_len > MAX_SEQUENCE_BYTES {
        return None;
    }

    let mut mac_input = Vec::with_capacity(body_before_mac.len() + 1 + token.as_bytes().len());
    mac_input.extend_from_slice(body_before_mac.as_bytes());
    mac_input.push(b':');
    mac_input.extend_from_slice(token.as_bytes());
    let mac = sha256_hex(&mac_input);

    let mut bytes = Vec::with_capacity(total_len);
    bytes.extend_from_slice(b"\x1b]7577;");
    bytes.extend_from_slice(body_before_mac.as_bytes());
    bytes.extend_from_slice(b":mac=");
    bytes.extend_from_slice(mac.as_bytes());
    bytes.extend_from_slice(b"\x1b\\");
    Some(bytes)
}

/// FIPS 180-4 SHA-256 returning 64 lowercase hexadecimal characters.
fn sha256_hex(data: &[u8]) -> String {
    const H_INIT: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut state = H_INIT;
    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut hex = String::with_capacity(64);
    for word in state {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{word:08x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_token() -> ResumeToken {
        ResumeToken::new("dummy-token-replace-me".to_string()).unwrap()
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn encode_report_matches_official_spec_vectors() {
        let token = spec_token();

        let nvim = ResumeTarget {
            argv: vec![
                "nvim".to_string(),
                "-S".to_string(),
                "/home/user/.local/state/nvim/sessions/8f2c1d.vim".to_string(),
            ],
            cwd: None,
        };
        assert_eq!(
            encode_report(74877, 1795543200, &nvim, &token).unwrap(),
            b"\x1b]7577;pid=74877:time=1795543200:argv=bnZpbQ==,LVM=,L2hvbWUvdXNlci8ubG9jYWwvc3RhdGUvbnZpbS9zZXNzaW9ucy84ZjJjMWQudmlt:mac=9dbb99bfb856749a87563839d7ce9062818d78cf25909db93f309e0cd3b1909b\x1b\\"
        );

        let lazygit = ResumeTarget {
            argv: vec!["lazygit".to_string()],
            cwd: Some("/home/user/src/project".to_string()),
        };
        assert_eq!(
            encode_report(74877, 1795543200, &lazygit, &token).unwrap(),
            b"\x1b]7577;pid=74877:time=1795543200:argv=bGF6eWdpdA==:cwd=L2hvbWUvdXNlci9zcmMvcHJvamVjdA==:mac=35cb909805c380336efd3689a125acc774a9dec8422a1d21492ebec06ca758e1\x1b\\"
        );

        let wrapper = ResumeTarget {
            argv: vec![
                "resume-wrap".to_string(),
                "ssh".to_string(),
                "devbox".to_string(),
            ],
            cwd: None,
        };
        assert_eq!(
            encode_report(90412, 1795543200, &wrapper, &token).unwrap(),
            b"\x1b]7577;pid=90412:time=1795543200:argv=cmVzdW1lLXdyYXA=,c3No,ZGV2Ym94:mac=e76149d0ba54a83570ffab0583867dacdfa23928ba9d18604f0badea88b62b65\x1b\\"
        );
    }

    #[test]
    fn encode_clear_matches_official_spec_vector() {
        let token = spec_token();
        assert_eq!(
            encode_clear(74877, 1795543200, &token).unwrap(),
            b"\x1b]7577;pid=74877:time=1795543200:clear=1:mac=c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93\x1b\\"
        );
    }

    #[test]
    fn encode_report_rejects_invalid_inputs_and_enforces_limits() {
        let token = spec_token();
        let valid = ResumeTarget {
            argv: vec!["rui".to_string()],
            cwd: Some("/tmp/repo".to_string()),
        };

        assert!(encode_report(0, 1795543200, &valid, &token).is_none());
        assert!(encode_report(100, 0, &valid, &token).is_none());
        assert!(encode_clear(0, 1795543200, &token).is_none());
        assert!(encode_clear(100, 0, &token).is_none());

        for bad_argv in [
            vec![],
            vec!["".to_string()],
            vec!["-rui".to_string()],
            vec!["./rui".to_string()],
            vec!["target/debug/rui".to_string()],
            vec!["rui".to_string(), "bad\narg".to_string()],
            vec!["rui".to_string(), "bad\x1barg".to_string()],
            vec!["rui".to_string(), "bad\u{0085}arg".to_string()],
            (0..=MAX_ARGV_ELEMENTS).map(|i| format!("a{i}")).collect(),
        ] {
            let target = ResumeTarget {
                argv: bad_argv,
                cwd: Some("/tmp/repo".to_string()),
            };
            assert!(
                encode_report(100, 1795543200, &target, &token).is_none(),
                "expected rejection for {target:?}"
            );
        }

        for bad_cwd in ["", "relative/path", "/tmp/bad\ndir", "/tmp/bad\x7fdir"] {
            let target = ResumeTarget {
                argv: vec!["rui".to_string()],
                cwd: Some(bad_cwd.to_string()),
            };
            assert!(
                encode_report(100, 1795543200, &target, &token).is_none(),
                "expected rejection for cwd={bad_cwd:?}"
            );
        }

        // Absolute argv[0] is valid per spec.
        let abs_program = ResumeTarget {
            argv: vec!["/usr/local/bin/rui".to_string()],
            cwd: Some("/tmp/repo".to_string()),
        };
        assert!(encode_report(100, 1795543200, &abs_program, &token).is_some());

        // Overlong sequence exceeds 2048-byte limit.
        let overlong = ResumeTarget {
            argv: vec!["rui".to_string()],
            cwd: Some(format!("/{}", "a".repeat(2000))),
        };
        assert!(encode_report(100, 1795543200, &overlong, &token).is_none());
    }

    #[test]
    fn token_rejects_empty_and_redacts_debug() {
        assert!(ResumeToken::new(String::new()).is_none());
        let token = spec_token();
        let debug = format!("{token:?}");
        assert!(!debug.contains("dummy-token-replace-me"));
        assert!(debug.contains("REDACTED"));
    }

    #[test]
    fn notify_terminal_left_bumps_epoch() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let before = current_epoch();
        notify_terminal_left();
        assert_eq!(current_epoch(), before.wrapping_add(1));
    }
}
