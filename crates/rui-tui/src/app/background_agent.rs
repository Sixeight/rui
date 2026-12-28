use super::multiplexer::{BUILTIN_STRIP_ENV, Multiplexer, WindowRequest};
use anyhow::{Context, Result, bail};
use rui_core::background_agent::AgentAttachTarget;
pub(super) use rui_core::background_agent::{
    AgentBackendSpec, AgentCleanup, AgentSession, AgentStatusSnapshot, LaunchedAgent,
    agent_backend_for_spec, agent_identity, worktree_agent_identity,
};
use rui_core::rex_client::RexControlClient;
use serde_json::json;
use std::process::Command;

pub(super) enum EmbeddedAttachSpec {
    Pty(portable_pty::CommandBuilder),
    RexBlock {
        endpoint: rui_core::rex_client::RexEndpoint,
        session_id: String,
        block_id: String,
    },
}

pub(super) trait AgentTerminal {
    fn open_window(&self, identity: &str, multiplexer: &Multiplexer) -> Result<()>;
    fn detach_window(&self, identity: &str, multiplexer: Option<&Multiplexer>) -> Result<bool>;
    fn embedded_attach_spec(
        &self,
        identity: &str,
        extra_strip_env: &[String],
    ) -> Result<EmbeddedAttachSpec>;
    fn attach(&self, identity: &str) -> Result<()>;
}

impl AgentTerminal for Box<dyn rui_core::background_agent::AgentBackend> {
    fn open_window(&self, identity: &str, multiplexer: &Multiplexer) -> Result<()> {
        match self.attach_target(identity)? {
            AgentAttachTarget::Pty {
                program,
                args,
                cwd,
                session_key,
            } => {
                let window_name = format!("{identity}-{session_key}");
                multiplexer.open_window(&WindowRequest {
                    name: &window_name,
                    cwd: &cwd,
                    program: &program,
                    args: &args,
                })
            }
            AgentAttachTarget::RexBlock {
                endpoint,
                session_id,
                block_id,
                ..
            } => open_rex_block_in_rex(&endpoint, &session_id, &block_id),
        }
    }

    fn detach_window(&self, identity: &str, multiplexer: Option<&Multiplexer>) -> Result<bool> {
        match self.attach_target(identity)? {
            AgentAttachTarget::Pty { session_key, .. } => {
                let Some(multiplexer) = multiplexer else {
                    return Ok(false);
                };
                let window_name = format!("{identity}-{session_key}");
                multiplexer.close_window(&window_name)
            }
            AgentAttachTarget::RexBlock {
                endpoint,
                session_id,
                block_id,
                ..
            } => rui_core::rex_agent::detach_rex_block(&endpoint, &session_id, &block_id),
        }
    }

    fn embedded_attach_spec(
        &self,
        identity: &str,
        extra_strip_env: &[String],
    ) -> Result<EmbeddedAttachSpec> {
        match self.attach_target(identity)? {
            AgentAttachTarget::Pty {
                program, args, cwd, ..
            } => Ok(EmbeddedAttachSpec::Pty(pty_attach_command(
                &program,
                &args,
                &cwd,
                extra_strip_env,
            )?)),
            AgentAttachTarget::RexBlock {
                endpoint,
                session_id,
                block_id,
                ..
            } => Ok(EmbeddedAttachSpec::RexBlock {
                endpoint,
                session_id,
                block_id,
            }),
        }
    }

    fn attach(&self, identity: &str) -> Result<()> {
        match self.attach_target(identity)? {
            AgentAttachTarget::Pty {
                program, args, cwd, ..
            } => {
                let status = Command::new(&program)
                    .args(&args)
                    .current_dir(&cwd)
                    .env_remove(crate::rex_resume::TOKEN_ENV)
                    .status()
                    .context("Could not attach to background Agent session")?;
                if !status.success() {
                    bail!("Agent attach exited with {status}");
                }
                Ok(())
            }
            AgentAttachTarget::RexBlock {
                endpoint,
                session_id,
                block_id,
                ..
            } => open_rex_block_in_rex(&endpoint, &session_id, &block_id),
        }
    }
}

pub(super) fn sync_rex_agent_theme(
    backend: &dyn rui_core::background_agent::AgentBackend,
    identity: &str,
) {
    let Ok(AgentAttachTarget::RexBlock {
        endpoint,
        session_id,
        block_id,
        ..
    }) = backend.attach_target(identity)
    else {
        return;
    };
    let Ok(mut client) = RexControlClient::connect(&endpoint) else {
        return;
    };
    let _ = client.block_method(
        &session_id,
        &block_id,
        "com.superlogical.terminal.set_theme",
        Some(super::agent_terminal_theme::rex_set_theme_args()),
    );
}

fn open_rex_block_in_rex(
    endpoint: &rui_core::rex_client::RexEndpoint,
    session_id: &str,
    block_id: &str,
) -> Result<()> {
    let rex_block = std::env::var("REX_BLOCK").ok();
    let rex_session = std::env::var("REX_SESSION").ok();
    open_rex_block_in_rex_with_env(
        endpoint,
        session_id,
        block_id,
        rex_block.as_deref(),
        rex_session.as_deref(),
    )
}

fn open_rex_block_in_rex_with_env(
    endpoint: &rui_core::rex_client::RexEndpoint,
    session_id: &str,
    block_id: &str,
    rex_block: Option<&str>,
    rex_session: Option<&str>,
) -> Result<()> {
    let mut client = RexControlClient::connect(endpoint)?;
    let attached = client.call(
        "session.attach_all",
        Some(json!({"event_scope": "session"})),
    )?;
    let caller_session_id = rex_block
        .filter(|value| !value.is_empty())
        .and_then(|block| rui_core::rex_agent::resolve_session_for_block(&mut client, block))
        .or_else(|| {
            let value = rex_session.filter(|v| !v.is_empty())?;
            attached
                .get("sessions")?
                .as_array()?
                .iter()
                .find_map(|session| {
                    let sid = session.get("session_id")?.as_str()?;
                    let label = session
                        .get("label")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    (sid == value || label == value).then(|| sid.to_string())
                })
        });

    let described = client.call(
        "session.describe_block",
        Some(json!({
            "session_id": session_id,
            "block_id": block_id,
        })),
    )?;
    let block = described.get("block");
    let placement = block
        .and_then(|b| b.get("placement"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("detached");
    if placement == "placed" {
        client.call(
            "session.focus_block",
            Some(json!({
                "session_id": session_id,
                "block_id": block_id,
            })),
        )?;
        return Ok(());
    }

    let window_label = block
        .and_then(|b| b.get("label"))
        .and_then(serde_json::Value::as_str)
        .filter(|label| !label.is_empty())
        .unwrap_or(block_id);
    let created = client.call(
        "session.new_window",
        Some(json!({
            "session_id": session_id,
            "window_label": window_label,
            "layout": {
                "block": {
                    "flavor": "com.superlogical.terminal.shell",
                    "options": {
                        "shell": "none",
                        "command": ["/bin/sh", "-c", "exit 0"],
                        "exit": { "on_completion": false },
                    }
                }
            }
        })),
    )?;
    let window_id = created
        .get("window_id")
        .and_then(serde_json::Value::as_str)
        .context("Rex session.new_window did not return a window_id")?
        .to_string();
    let placeholder_block_id = created
        .get("block_ids")
        .and_then(serde_json::Value::as_array)
        .and_then(|ids| ids.first())
        .and_then(serde_json::Value::as_str)
        .context("Rex session.new_window did not return a placeholder block_id")?
        .to_string();

    if let Err(error) = client.call(
        "session.move_block",
        Some(json!({
            "session_id": session_id,
            "block_id": block_id,
            "anchor_block_id": placeholder_block_id,
            "direction": "horizontal",
            "side": "after",
        })),
    ) {
        let _ = client.call(
            "block.close",
            Some(json!({
                "session_id": session_id,
                "block_id": placeholder_block_id,
            })),
        );
        return Err(error);
    }

    let _ = client.call(
        "block.close",
        Some(json!({
            "session_id": session_id,
            "block_id": placeholder_block_id,
        })),
    );

    let focus_session_id = match caller_session_id.as_deref() {
        Some(target_sid) if target_sid != session_id => {
            client.call(
                "session.transfer_window",
                Some(json!({
                    "session_id": session_id,
                    "window_id": window_id,
                    "to_session_id": target_sid,
                    "focus": true,
                })),
            )?;
            target_sid
        }
        _ => session_id,
    };

    client.call(
        "session.focus_block",
        Some(json!({
            "session_id": focus_session_id,
            "block_id": block_id,
        })),
    )?;
    Ok(())
}

fn pty_attach_command(
    program: &std::path::Path,
    args: &[String],
    cwd: &std::path::Path,
    extra_strip_env: &[String],
) -> Result<portable_pty::CommandBuilder> {
    let mut command = portable_pty::CommandBuilder::new(program);
    command.args(args);
    command.cwd(cwd);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    for name in BUILTIN_STRIP_ENV {
        command.env_remove(name);
    }
    for name in extra_strip_env {
        if !name.is_empty() {
            command.env_remove(name);
        }
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_agent_attach_uses_pty_with_session_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("claude");
        let args = vec!["attach".into(), "abc12345".into()];
        let command =
            pty_attach_command(&program, &args, dir.path(), &["WEZTERM_PANE".to_string()]).unwrap();
        assert_eq!(
            command.get_argv(),
            &[program.into_os_string(), "attach".into(), "abc12345".into()]
        );
        assert_eq!(
            command.get_cwd().map(|cwd| cwd.as_os_str()),
            Some(dir.path().as_os_str())
        );
        assert_eq!(
            command.get_env("TERM"),
            Some(std::ffi::OsStr::new("xterm-256color"))
        );
        for name in [
            "TMUX",
            "TMUX_PANE",
            "REX_SESSION",
            "REX_BLOCK",
            "REX_SERVER",
            "REX_CLIENT",
            "OSC7577_TOKEN",
            "WEZTERM_PANE",
            "COLUMNS",
            "LINES",
        ] {
            assert!(command.get_env(name).is_none());
        }
    }

    #[test]
    fn background_agent_attach_uses_backend_command_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("another-agent");
        let args = vec!["resume".into(), "session-42".into()];
        let command = pty_attach_command(&program, &args, dir.path(), &[]).unwrap();
        assert_eq!(
            command.get_argv(),
            &[
                program.into_os_string(),
                "resume".into(),
                "session-42".into()
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn open_rex_block_places_detached_block_in_new_window_and_transfers_to_caller_session() {
        use rui_core::rex_client::{CONTROL_SUBPROTOCOL, RexEndpoint, websocket_accept_key};
        use serde_json::Value;
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("rex-open.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let srv_calls = Arc::clone(&calls);

        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            reader.read_line(&mut req_line).unwrap();
            let mut key = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("sec-websocket-key")
                {
                    key = v.trim().to_string();
                }
            }
            let accept = websocket_accept_key(&key);
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {accept}\r\n\
                 Sec-WebSocket-Protocol: {CONTROL_SUBPROTOCOL}\r\n\
                 \r\n"
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();

            fn read_frame(stream: &mut UnixStream) -> Option<(u8, Vec<u8>)> {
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

            fn send_text(stream: &mut UnixStream, value: &Value) {
                let bytes = value.to_string().into_bytes();
                let mut header = vec![0x81];
                if bytes.len() < 126 {
                    header.push(bytes.len() as u8);
                } else {
                    header.push(126);
                    header.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
                }
                let _ = stream.write_all(&header);
                let _ = stream.write_all(&bytes);
                let _ = stream.flush();
            }

            while let Some((op, payload)) = read_frame(&mut stream) {
                if op == 0x8 {
                    break;
                }
                if op != 0x1 {
                    continue;
                }
                let msg: Value = serde_json::from_slice(&payload).unwrap();
                match msg["type"].as_str() {
                    Some("hello") => send_text(
                        &mut stream,
                        &json!({
                            "type": "welcome",
                            "protocol": CONTROL_SUBPROTOCOL,
                            "limits": {"max_message_bytes": 1_048_576},
                        }),
                    ),
                    Some("request") => {
                        let id = msg["id"].as_str().unwrap();
                        let method = msg["method"].as_str().unwrap().to_string();
                        let params = msg["payload"].clone();
                        srv_calls
                            .lock()
                            .unwrap()
                            .push((method.clone(), params.clone()));
                        let reply = match method.as_str() {
                            "session.attach_all" => json!({
                                "sessions": [
                                    {"session_id": "session:rui-agents", "label": "rui-agents"},
                                    {"session_id": "session:newmo", "label": "newmo-app"},
                                ]
                            }),
                            "target.resolve" => json!({
                                "results": [{
                                    "query": "block:caller",
                                    "status": "resolved",
                                    "target": {
                                        "kind": "session",
                                        "session_id": "session:newmo",
                                        "label": "newmo-app",
                                    }
                                }]
                            }),
                            "session.describe_block" => json!({
                                "block": {
                                    "block_id": "block:agent",
                                    "label": "rui-agent-owner/repo-1",
                                    "placement": "detached",
                                }
                            }),
                            "session.new_window" => json!({
                                "window_id": "window:new-1",
                                "block_ids": ["block:placeholder"],
                                "revision": 2,
                            }),
                            "session.move_block" => {
                                assert_eq!(params["session_id"], "session:rui-agents");
                                assert_eq!(params["block_id"], "block:agent");
                                assert_eq!(params["anchor_block_id"], "block:placeholder");
                                json!({"created_split_id": "split:1", "revision": 3})
                            }
                            "block.close" => {
                                assert_eq!(params["session_id"], "session:rui-agents");
                                assert_eq!(params["block_id"], "block:placeholder");
                                json!({"block_id": "block:placeholder", "revision": 4})
                            }
                            "session.transfer_window" => {
                                assert_eq!(params["session_id"], "session:rui-agents");
                                assert_eq!(params["window_id"], "window:new-1");
                                assert_eq!(params["to_session_id"], "session:newmo");
                                assert_eq!(params["focus"], true);
                                json!({"revision": 5, "to_revision": 9})
                            }
                            "session.focus_block" => {
                                assert_eq!(params["session_id"], "session:newmo");
                                assert_eq!(params["block_id"], "block:agent");
                                json!({"revision": 10})
                            }
                            _ => json!({}),
                        };
                        send_text(
                            &mut stream,
                            &json!({
                                "type": "response",
                                "id": id,
                                "seq": 0,
                                "payload": reply,
                            }),
                        );
                    }
                    _ => {}
                }
            }
        });

        open_rex_block_in_rex_with_env(
            &RexEndpoint::Unix(sock),
            "session:rui-agents",
            "block:agent",
            Some("block:caller"),
            None,
        )
        .unwrap();

        let methods: Vec<String> = calls
            .lock()
            .unwrap()
            .iter()
            .map(|(m, _)| m.clone())
            .collect();
        assert!(methods.contains(&"session.new_window".to_string()));
        assert!(methods.contains(&"session.move_block".to_string()));
        assert!(methods.contains(&"block.close".to_string()));
        assert!(methods.contains(&"session.transfer_window".to_string()));
        assert!(methods.contains(&"session.focus_block".to_string()));
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires a running local Rex server"]
    fn live_rex_open_detached_block_in_new_window_and_transfer_to_caller_session() {
        use rui_core::rex_client::{RexControlClient, RexEndpoint};

        let endpoint = RexEndpoint::discover().expect("local Rex server not running");
        let mut control = RexControlClient::connect(&endpoint).unwrap();
        let pid = std::process::id();
        let src_session = control
            .call(
                "session.create",
                Some(json!({"label": format!("rui-open-src-{pid}")})),
            )
            .unwrap()["session_id"]
            .as_str()
            .unwrap()
            .to_string();
        let dst_session = control
            .call(
                "session.create",
                Some(json!({"label": format!("rui-open-dst-{pid}")})),
            )
            .unwrap()["session_id"]
            .as_str()
            .unwrap()
            .to_string();

        struct Cleanup {
            endpoint: RexEndpoint,
            sessions: Vec<String>,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                if let Ok(mut client) = RexControlClient::connect(&self.endpoint) {
                    let _ = client.call(
                        "session.attach_all",
                        Some(json!({"event_scope": "session"})),
                    );
                    for sid in &self.sessions {
                        let _ = client.call("session.destroy", Some(json!({"session_id": sid})));
                    }
                }
            }
        }
        let _cleanup = Cleanup {
            endpoint: endpoint.clone(),
            sessions: vec![src_session.clone(), dst_session.clone()],
        };

        control
            .call(
                "session.attach_all",
                Some(json!({"event_scope": "session"})),
            )
            .unwrap();

        // Create a placed caller block in dst_session (like rui running in newmo-app).
        let dst_win = control
            .call(
                "session.new_window",
                Some(json!({
                    "session_id": dst_session,
                    "window_label": "caller",
                    "layout": {
                        "block": {
                            "flavor": "com.superlogical.terminal.shell",
                            "options": {
                                "shell": "none",
                                "command": ["/bin/sh", "-c", "sleep 30"],
                                "exit": {"on_completion": false}
                            }
                        }
                    }
                })),
            )
            .unwrap();
        let caller_block = dst_win["block_ids"][0].as_str().unwrap().to_string();

        // Create a detached agent block in src_session (which has 0 windows, like rui-agents).
        let agent_block = control
            .call(
                "session.new_block",
                Some(json!({
                    "session_id": src_session,
                    "flavor": "com.superlogical.terminal.shell",
                    "label": "rui-agent-live-open-test",
                    "options": {
                        "shell": "none",
                        "command": ["/bin/sh", "-c", "sleep 30"],
                        "exit": {"on_completion": false}
                    }
                })),
            )
            .unwrap()["block_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Open the detached block from the caller in dst_session.
        open_rex_block_in_rex_with_env(
            &endpoint,
            &src_session,
            &agent_block,
            Some(&caller_block),
            None,
        )
        .unwrap();

        // Verify the block is now placed in dst_session and src_session has no leaked placeholder.
        let dst_described = control
            .call(
                "session.describe_block",
                Some(json!({
                    "session_id": dst_session,
                    "block_id": agent_block,
                })),
            )
            .unwrap();
        assert_eq!(dst_described["block"]["placement"], "placed");
        let src_blocks = control
            .call(
                "session.list_blocks",
                Some(json!({"session_id": src_session})),
            )
            .unwrap();
        assert_eq!(src_blocks["blocks"].as_array().unwrap().len(), 0);

        // Detach the placed block back to background and verify it stays alive and can be reopened.
        assert!(
            rui_core::rex_agent::detach_rex_block(&endpoint, &dst_session, &agent_block).unwrap()
        );
        let detached_described = control
            .call(
                "session.describe_block",
                Some(json!({
                    "session_id": dst_session,
                    "block_id": agent_block,
                })),
            )
            .unwrap();
        assert_eq!(detached_described["block"]["placement"], "detached");
        let process = control
            .block_method(
                &dst_session,
                &agent_block,
                "com.superlogical.terminal.process",
                None,
            )
            .unwrap();
        assert!(
            process["last_exit"].is_null(),
            "detached block should stay running: {process}"
        );
        assert!(
            !rui_core::rex_agent::detach_rex_block(&endpoint, &dst_session, &agent_block).unwrap()
        );

        // Re-opening places the still-running block into a window again.
        open_rex_block_in_rex_with_env(
            &endpoint,
            &dst_session,
            &agent_block,
            Some(&caller_block),
            None,
        )
        .unwrap();
        let reopened = control
            .call(
                "session.describe_block",
                Some(json!({
                    "session_id": dst_session,
                    "block_id": agent_block,
                })),
            )
            .unwrap();
        assert_eq!(reopened["block"]["placement"], "placed");
    }
}
