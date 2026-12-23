use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::store::{DockEdge, LayoutKind};

pub const MAX_IPC_LINE_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
pub enum IpcError {
    AlreadyRunning(PathBuf),
    Io(io::Error),
    Codec(String),
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning(p) => write!(f, "daemon already running at {}", p.display()),
            Self::Io(e) => write!(f, "IPC IO error: {e}"),
            Self::Codec(msg) => write!(f, "IPC codec error: {msg}"),
        }
    }
}

impl std::error::Error for IpcError {}

impl From<io::Error> for IpcError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum IpcRequest {
    Toggle {
        #[serde(default)]
        activation_token: Option<String>,
    },
    Show {
        #[serde(default)]
        activation_token: Option<String>,
    },
    Hide,
    Stack {
        #[serde(default)]
        activation_token: Option<String>,
    },
    StackToggle,
    StackNext,
    Settings {
        #[serde(default)]
        activation_token: Option<String>,
    },
    Pause,
    Resume,
    PauseToggle,
    Status,
    Quit,
    ExtHello {
        #[serde(default)]
        can_paste: bool,
    },
    Ingest {
        #[serde(default)]
        mime_types: Vec<String>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        html: Option<String>,
        #[serde(default)]
        uri_list: Option<String>,
        #[serde(default)]
        image_temp_path: Option<String>,
        #[serde(default)]
        image_width: Option<u32>,
        #[serde(default)]
        image_height: Option<u32>,
        #[serde(default)]
        source_app: Option<String>,
        #[serde(default)]
        source_app_id: Option<String>,
        #[serde(default)]
        password_secret: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum ExtPush {
    Place {
        layout: LayoutKind,
        #[serde(default)]
        dock_edge: DockEdge,
        quick_look: bool,
        modal_open: bool,
        visible: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
    },
    Paste,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl IpcResponse {
    pub fn ok() -> Self {
        Self {
            ok: true,
            message: None,
            data: None,
        }
    }

    pub fn ok_msg(msg: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: Some(msg.into()),
            data: None,
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: Some(msg.into()),
            data: None,
        }
    }
}

pub enum ServerEvent {
    Command {
        req: IpcRequest,
        reply: SyncSender<IpcResponse>,
    },
    ExtensionConnected(bool),
}

fn current_uid() -> u32 {
    fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0)
}

fn runtime_base_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    PathBuf::from(format!("/tmp/cliprune-{}", current_uid()))
}

pub fn default_socket_path() -> PathBuf {
    runtime_base_dir().join("cliprune.sock")
}

pub fn default_temp_image_dir() -> PathBuf {
    runtime_base_dir().join("cliprune")
}

pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

enum LineRead {
    Eof,
    Line(String),
    TooLong,
}

fn read_line_bounded<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<LineRead> {
    let mut buf = Vec::new();
    let mut limited = reader.take((limit + 1) as u64);
    let n = limited.read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(LineRead::Eof);
    }
    if buf.len() > limit {
        return Ok(LineRead::TooLong);
    }
    let line = String::from_utf8(buf)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8"))?;
    Ok(LineRead::Line(line))
}

fn write_json_line(stream: &mut UnixStream, value: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}

pub struct IpcServer {
    socket_path: PathBuf,
    stop: Arc<AtomicBool>,
    ext_writer: Arc<Mutex<Option<(u64, UnixStream)>>>,
    ext_connected: Arc<AtomicBool>,
    ext_can_paste: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl IpcServer {
    pub fn bind(
        socket_path: &Path,
        on_event: impl Fn(ServerEvent) + Send + Sync + 'static,
    ) -> Result<Self, IpcError> {
        if let Some(parent) = socket_path.parent()
            && !parent.as_os_str().is_empty()
        {
            ensure_private_dir(parent)?;
        }

        if socket_path.exists() {
            match UnixStream::connect(socket_path) {
                Ok(_) => return Err(IpcError::AlreadyRunning(socket_path.to_path_buf())),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    let _ = fs::remove_file(socket_path);
                }
                Err(e) => return Err(IpcError::Io(e)),
            }
        }

        let listener = UnixListener::bind(socket_path)?;
        fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;

        let stop = Arc::new(AtomicBool::new(false));
        let ext_writer: Arc<Mutex<Option<(u64, UnixStream)>>> = Arc::new(Mutex::new(None));
        let ext_connected = Arc::new(AtomicBool::new(false));
        let ext_can_paste = Arc::new(AtomicBool::new(false));
        let next_ext_id = Arc::new(std::sync::atomic::AtomicU64::new(1));
        let handler = Arc::new(on_event);

        let stop_bg = Arc::clone(&stop);
        let ext_writer_bg = Arc::clone(&ext_writer);
        let ext_connected_bg = Arc::clone(&ext_connected);
        let ext_can_paste_bg = Arc::clone(&ext_can_paste);
        let next_ext_id_bg = Arc::clone(&next_ext_id);

        let thread = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let handler = Arc::clone(&handler);
                        let ext_writer = Arc::clone(&ext_writer_bg);
                        let ext_connected = Arc::clone(&ext_connected_bg);
                        let ext_can_paste = Arc::clone(&ext_can_paste_bg);
                        let next_ext_id = Arc::clone(&next_ext_id_bg);
                        thread::spawn(move || {
                            handle_client(
                                stream,
                                handler,
                                ext_writer,
                                ext_connected,
                                ext_can_paste,
                                next_ext_id,
                            );
                        });
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        });

        Ok(Self {
            socket_path: socket_path.to_path_buf(),
            stop,
            ext_writer,
            ext_connected,
            ext_can_paste,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub fn push_to_extension(&self, event: &ExtPush) {
        let mut guard = self.ext_writer.lock().unwrap_or_else(|e| e.into_inner());
        let failed = if let Some((_, stream)) = guard.as_mut() {
            write_json_line(stream, event).is_err()
        } else {
            false
        };
        if failed {
            *guard = None;
            self.ext_connected.store(false, Ordering::Relaxed);
            self.ext_can_paste.store(false, Ordering::Relaxed);
        }
    }

    pub fn extension_connected(&self) -> bool {
        self.ext_connected.load(Ordering::Relaxed)
    }

    pub fn extension_can_paste(&self) -> bool {
        self.ext_can_paste.load(Ordering::Relaxed)
    }

    pub fn shutdown_in_place(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(&self.socket_path);
    }

    pub fn shutdown(self) {
        self.shutdown_in_place();
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.shutdown_in_place();
    }
}

fn handle_client(
    stream: UnixStream,
    handler: Arc<dyn Fn(ServerEvent) + Send + Sync>,
    ext_writer: Arc<Mutex<Option<(u64, UnixStream)>>>,
    ext_connected: Arc<AtomicBool>,
    ext_can_paste: Arc<AtomicBool>,
    next_ext_id: Arc<std::sync::atomic::AtomicU64>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(None);
    let Ok(mut write_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut ext_id: Option<u64> = None;

    loop {
        let line = match read_line_bounded(&mut reader, MAX_IPC_LINE_BYTES) {
            Ok(LineRead::Eof) => break,
            Ok(LineRead::TooLong) => {
                let _ = write_json_line(&mut write_stream, &IpcResponse::err("message too large"));
                break;
            }
            Ok(LineRead::Line(line)) => line,
            Err(e) => {
                let _ = write_json_line(&mut write_stream, &IpcResponse::err(e.to_string()));
                break;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: IpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let _ = write_json_line(
                    &mut write_stream,
                    &IpcResponse::err(format!("invalid JSON: {e}")),
                );
                if ext_id.is_none() {
                    break;
                }
                continue;
            }
        };

        if let IpcRequest::ExtHello { can_paste } = req {
            if let Ok(push_stream) = write_stream.try_clone() {
                let id = next_ext_id.fetch_add(1, Ordering::Relaxed);
                ext_id = Some(id);
                {
                    let mut guard = ext_writer.lock().unwrap_or_else(|e| e.into_inner());
                    *guard = Some((id, push_stream));
                }
                ext_can_paste.store(can_paste, Ordering::Relaxed);
                ext_connected.store(true, Ordering::Relaxed);
                handler(ServerEvent::ExtensionConnected(true));
                let _ = write_json_line(&mut write_stream, &IpcResponse::ok_msg("connected"));
                continue;
            }
            let _ = write_json_line(
                &mut write_stream,
                &IpcResponse::err("failed to clone extension stream"),
            );
            break;
        }

        let (tx, rx) = mpsc::sync_channel(1);
        handler(ServerEvent::Command { req, reply: tx });
        let resp = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| IpcResponse::err("daemon handler timeout"));
        if write_json_line(&mut write_stream, &resp).is_err() {
            break;
        }
        if ext_id.is_none() {
            break;
        }
    }

    if let Some(id) = ext_id {
        let mut clear = false;
        {
            let mut guard = ext_writer.lock().unwrap_or_else(|e| e.into_inner());
            if guard.as_ref().is_some_and(|(cur, _)| *cur == id) {
                *guard = None;
                clear = true;
            }
        }
        if clear {
            ext_connected.store(false, Ordering::Relaxed);
            ext_can_paste.store(false, Ordering::Relaxed);
            handler(ServerEvent::ExtensionConnected(false));
        }
    }
}

pub fn send_request(socket_path: &Path, req: &IpcRequest) -> Result<IpcResponse, IpcError> {
    let mut stream = UnixStream::connect(socket_path)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    write_json_line(&mut stream, req)?;
    let mut reader = BufReader::new(stream);
    match read_line_bounded(&mut reader, MAX_IPC_LINE_BYTES)? {
        LineRead::Line(line) => serde_json::from_str(&line)
            .map_err(|e| IpcError::Codec(format!("invalid response JSON: {e}"))),
        LineRead::Eof => Err(IpcError::Codec("unexpected EOF from daemon".into())),
        LineRead::TooLong => Err(IpcError::Codec("response exceeded IPC size limit".into())),
    }
}
