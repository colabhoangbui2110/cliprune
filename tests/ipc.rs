use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cliprune::ipc::{
    ExtPush, IpcError, IpcRequest, IpcResponse, IpcServer, MAX_IPC_LINE_BYTES, ServerEvent,
    send_request,
};
use cliprune::store::{DockEdge, LayoutKind};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cliprune-ipc-{prefix}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn round_trips_commands_and_enforces_0600_mode() {
    let tmp = TempDir::new("rt");
    let sock = tmp.0.join("cliprune.sock");
    let server = IpcServer::bind(&sock, |ev| {
        if let ServerEvent::Command { req, reply } = ev {
            let msg = match req {
                IpcRequest::Toggle { .. } => "toggled",
                IpcRequest::Status => "running",
                IpcRequest::StackNext => "popped",
                _ => "other",
            };
            let _ = reply.send(IpcResponse {
                ok: true,
                message: Some(msg.to_string()),
                data: None,
            });
        }
    })
    .unwrap();

    let mode = fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    assert_eq!(
        send_request(
            &sock,
            &IpcRequest::Toggle {
                activation_token: Some("tok-123".into())
            }
        )
        .unwrap()
        .message
        .as_deref(),
        Some("toggled")
    );
    assert_eq!(
        send_request(&sock, &IpcRequest::Status).unwrap().message.as_deref(),
        Some("running")
    );
    assert_eq!(
        send_request(&sock, &IpcRequest::StackNext).unwrap().message.as_deref(),
        Some("popped")
    );
    server.shutdown();
    assert!(!sock.exists());
}

#[test]
fn recovers_stale_socket_preserves_live_and_rejects_bad_lines() {
    let tmp = TempDir::new("stale");
    let sock = tmp.0.join("cliprune.sock");

    // Leave a stale socket file on disk (drop closes listener fd without unlinking path).
    {
        let _stale = UnixListener::bind(&sock).unwrap();
    }
    assert!(sock.exists());

    let server = IpcServer::bind(&sock, |ev| {
        if let ServerEvent::Command { reply, .. } = ev {
            let _ = reply.send(IpcResponse::ok());
        }
    })
    .unwrap();

    // Second bind on live socket must fail with AlreadyRunning and leave live server intact.
    assert!(matches!(
        IpcServer::bind(&sock, |_| {}),
        Err(IpcError::AlreadyRunning(_))
    ));

    // Malformed JSON line returns ok:false.
    {
        let mut s = UnixStream::connect(&sock).unwrap();
        s.write_all(b"{bad json\n").unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        let resp: IpcResponse = serde_json::from_str(&line).unwrap();
        assert!(!resp.ok);
    }

    // Oversized (>1 MB) line returns ok:false without killing server.
    {
        let mut s = UnixStream::connect(&sock).unwrap();
        let mut huge = vec![b'a'; MAX_IPC_LINE_BYTES + 128];
        huge.push(b'\n');
        let _ = s.write_all(&huge);
        let _ = s.flush();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        let resp: IpcResponse = serde_json::from_str(&line).unwrap();
        assert!(!resp.ok);
    }

    assert!(send_request(&sock, &IpcRequest::Status).unwrap().ok);
    server.shutdown();
}

#[test]
fn extension_hello_receives_place_push_and_tracks_disconnect() {
    let tmp = TempDir::new("ext");
    let sock = tmp.0.join("cliprune.sock");
    let server = IpcServer::bind(&sock, |_| {}).unwrap();
    assert!(!server.extension_connected());

    let mut ext = UnixStream::connect(&sock).unwrap();
    ext.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    ext.write_all(b"{\"cmd\":\"ext-hello\"}\n").unwrap();
    ext.flush().unwrap();

    let mut reader = BufReader::new(ext.try_clone().unwrap());
    let mut ack = String::new();
    reader.read_line(&mut ack).unwrap();
    let ack_resp: IpcResponse = serde_json::from_str(&ack).unwrap();
    assert!(ack_resp.ok);
    assert!(server.extension_connected());
    assert!(!server.extension_can_paste());

    let push = ExtPush::Place {
        layout: LayoutKind::FloatingDock,
        dock_edge: DockEdge::Left,
        quick_look: true,
        modal_open: false,
        visible: true,
        width: Some(1240),
        height: Some(660),
    };
    server.push_to_extension(&push);

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let decoded: ExtPush = serde_json::from_str(&line).unwrap();
    assert_eq!(decoded, push);

    drop(reader);
    drop(ext);
    // Give listener thread a moment to observe EOF.
    for _ in 0..40 {
        if !server.extension_connected() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!server.extension_connected());
    server.shutdown_in_place();
    assert!(!sock.exists());
}

#[test]
fn extension_hello_with_can_paste_receives_paste_and_resets_on_disconnect() {
    let tmp = TempDir::new("ext-paste");
    let sock = tmp.0.join("cliprune.sock");
    let server = IpcServer::bind(&sock, |_| {}).unwrap();

    let mut ext = UnixStream::connect(&sock).unwrap();
    ext.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    ext.write_all(b"{\"cmd\":\"ext-hello\",\"can_paste\":true}\n")
        .unwrap();
    ext.flush().unwrap();

    let mut reader = BufReader::new(ext.try_clone().unwrap());
    let mut ack = String::new();
    reader.read_line(&mut ack).unwrap();
    assert!(server.extension_connected());
    assert!(server.extension_can_paste());

    server.push_to_extension(&ExtPush::Paste);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let decoded: ExtPush = serde_json::from_str(&line).unwrap();
    assert_eq!(decoded, ExtPush::Paste);

    drop(reader);
    drop(ext);
    for _ in 0..40 {
        if !server.extension_connected() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!server.extension_connected());
    assert!(!server.extension_can_paste());
    server.shutdown_in_place();
}

#[test]
fn ensures_private_temp_dir_mode_0700() {
    let tmp = TempDir::new("privdir");
    let sub = tmp.0.join("incoming");
    cliprune::ipc::ensure_private_dir(&sub).unwrap();
    let mode = fs::metadata(&sub).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn round_trips_pause_toggle_command() {
    let tmp = TempDir::new("ptoggle");
    let sock = tmp.0.join("cliprune.sock");
    let server = IpcServer::bind(&sock, |ev| {
        if let ServerEvent::Command { req, reply } = ev {
            let msg = match req {
                IpcRequest::PauseToggle => "pause-toggled",
                _ => "other",
            };
            let _ = reply.send(IpcResponse {
                ok: true,
                message: Some(msg.to_string()),
                data: None,
            });
        }
    })
    .unwrap();
    assert_eq!(
        send_request(&sock, &IpcRequest::PauseToggle)
            .unwrap()
            .message
            .as_deref(),
        Some("pause-toggled")
    );
    server.shutdown_in_place();
}
