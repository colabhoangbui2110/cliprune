use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use crate::classify::{
    ClipKind, GNOME_COPIED_FILES_MIME, URI_LIST_MIME, build_file_clipboard_payloads,
    classify_file_uris, classify_image, classify_text, normalize_file_uris, sha256_hex,
};
use crate::store::{Clip, NewClip};

pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
pub const SELF_COPY_SUPPRESS_MS: i64 = 2000;
pub const YDOTOOL_DELAY_MS: u64 = 120;
pub const SECRET_HINT_MIME: &str = "x-kde-passwordManagerHint";

#[derive(Debug)]
pub enum ClipError {
    Io(io::Error),
    Rejected(String),
    CommandFailed(String),
}

impl fmt::Display for ClipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "clipboard IO error: {e}"),
            Self::Rejected(msg) => write!(f, "clipboard payload rejected: {msg}"),
            Self::CommandFailed(msg) => write!(f, "clipboard command failed: {msg}"),
        }
    }
}

impl std::error::Error for ClipError {}

impl From<io::Error> for ClipError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMime {
    IgnoreSecret,
    ImagePng,
    FileUriList,
    Text { has_html: bool },
    IgnoreEmpty,
}

fn has_mime(mime_types: &[String], target: &str) -> bool {
    mime_types.iter().any(|m| {
        m.eq_ignore_ascii_case(target)
            || m.split_once(';')
                .is_some_and(|(base, _)| base.eq_ignore_ascii_case(target))
    })
}

pub fn text_mime_candidates(mime_types: &[String]) -> Vec<String> {
    const PREFERRED: &[&str] = &[
        "text/plain;charset=utf-8",
        "text/plain",
        "UTF8_STRING",
        "STRING",
    ];
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |m: &str| {
        if !out.iter().any(|existing| existing == m) {
            out.push(m.to_string());
        }
    };
    for target in PREFERRED {
        for m in mime_types {
            if m == target {
                push_unique(m);
            }
        }
    }
    for target in PREFERRED {
        for m in mime_types {
            if m.eq_ignore_ascii_case(target) {
                push_unique(m);
            }
        }
    }
    for m in mime_types {
        if m.split_once(';')
            .is_some_and(|(base, _)| base.eq_ignore_ascii_case("text/plain"))
        {
            push_unique(m);
        }
    }
    out
}

pub fn select_capture_mime(mime_types: &[String], secret_hint_value: Option<&str>) -> CaptureMime {
    if has_mime(mime_types, SECRET_HINT_MIME)
        && secret_hint_value.is_some_and(|v| v.trim().eq_ignore_ascii_case("secret"))
    {
        return CaptureMime::IgnoreSecret;
    }

    let has_text = has_mime(mime_types, "text/plain")
        || has_mime(mime_types, "UTF8_STRING")
        || has_mime(mime_types, "STRING");
    let has_html = has_mime(mime_types, "text/html");
    let has_uri = has_mime(mime_types, URI_LIST_MIME)
        || has_mime(mime_types, GNOME_COPIED_FILES_MIME);
    let has_png = has_mime(mime_types, "image/png");

    if has_uri {
        CaptureMime::FileUriList
    } else if has_png && !has_text {
        CaptureMime::ImagePng
    } else if has_text {
        CaptureMime::Text { has_html }
    } else if has_png {
        CaptureMime::ImagePng
    } else {
        CaptureMime::IgnoreEmpty
    }
}

#[derive(Debug, Clone)]
pub struct SelfCopyGuard {
    window_ms: i64,
    entries: Vec<(String, i64)>,
}

impl SelfCopyGuard {
    pub fn new(window_ms: i64) -> Self {
        Self {
            window_ms,
            entries: Vec::new(),
        }
    }

    pub fn mark(&mut self, hash: &str, now_ms: i64) {
        if hash.is_empty() {
            return;
        }
        let deadline = now_ms + self.window_ms;
        self.entries.retain(|(_, exp)| *exp >= now_ms);
        if let Some(existing) = self.entries.iter_mut().find(|(h, _)| h == hash) {
            existing.1 = deadline;
        } else {
            self.entries.push((hash.to_string(), deadline));
        }
    }

    pub fn should_suppress(&mut self, hash: &str, now_ms: i64) -> bool {
        self.entries.retain(|(_, exp)| *exp >= now_ms);
        self.entries.iter().any(|(h, _)| h == hash)
    }
}

pub fn mark_clip_self_copy(guard: &mut SelfCopyGuard, clip: &Clip, now_ms: i64) {
    guard.mark(&clip.hash, now_ms);
    if clip.kind == ClipKind::File
        && let Some(raw) = clip.text_content.as_deref()
        && let Some(payloads) = build_file_clipboard_payloads(raw)
    {
        guard.mark(&payloads.canonical_hash, now_ms);
        guard.mark(&payloads.plain_hash, now_ms);
    }
}

pub fn read_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}

pub fn read_temp_image_bounded(
    path: &Path,
    allowed_dir: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, ClipError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(ClipError::Rejected("temp image must be a regular file".into()));
    }
    let canon_allowed = fs::canonicalize(allowed_dir)?;
    let parent = path
        .parent()
        .ok_or_else(|| ClipError::Rejected("temp image has no parent dir".into()))?;
    let canon_parent = fs::canonicalize(parent)?;
    if canon_parent != canon_allowed {
        return Err(ClipError::Rejected(
            "temp image path outside allowed directory".into(),
        ));
    }
    if meta.len() > max_bytes as u64 {
        let _ = fs::remove_file(path);
        return Err(ClipError::Rejected("image exceeds 5 MB limit".into()));
    }

    let mut file = fs::File::open(path)?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    (&mut file)
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)?;
    let _ = fs::remove_file(path);
    if buf.len() > max_bytes {
        return Err(ClipError::Rejected("image exceeds 5 MB limit".into()));
    }
    Ok(buf)
}

pub struct IngestPayload {
    pub mime_types: Vec<String>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub uri_list: Option<String>,
    pub image_temp_path: Option<String>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub source_app: Option<String>,
    pub source_app_id: Option<String>,
    pub password_secret: bool,
}

pub fn build_new_clip_from_ingest(
    payload: IngestPayload,
    allowed_temp_dir: &Path,
    now_ms: i64,
) -> Result<Option<NewClip>, ClipError> {
    if payload.password_secret {
        return Ok(None);
    }

    let selected = select_capture_mime(&payload.mime_types, None);

    match selected {
        CaptureMime::IgnoreSecret | CaptureMime::IgnoreEmpty => Ok(None),
        CaptureMime::ImagePng => {
            let Some(temp_path) = payload.image_temp_path else {
                return Ok(None);
            };
            let bytes = read_temp_image_bounded(
                Path::new(&temp_path),
                allowed_temp_dir,
                MAX_IMAGE_BYTES,
            )?;
            if bytes.is_empty() {
                return Ok(None);
            }
            let dims = read_png_dimensions(&bytes);
            let width = payload.image_width.or_else(|| dims.map(|d| d.0));
            let height = payload.image_height.or_else(|| dims.map(|d| d.1));
            let classified = classify_image(width, height, bytes.len());
            Ok(Some(NewClip {
                hash: sha256_hex(&bytes),
                kind: classified.kind,
                text_content: None,
                html_content: None,
                image_bytes: Some(bytes),
                image_width: width,
                image_height: height,
                source_app: payload.source_app,
                source_app_id: payload.source_app_id,
                preview_meta: classified.preview_meta,
                copied_at: now_ms,
            }))
        }
        CaptureMime::FileUriList => {
            let raw = payload.uri_list.as_deref().or(payload.text.as_deref()).unwrap_or("");
            let uris = normalize_file_uris(raw);
            if !uris.is_empty() {
                let canonical = uris.join("\n");
                let classified = classify_file_uris(&canonical);
                return Ok(Some(NewClip {
                    hash: sha256_hex(canonical.as_bytes()),
                    kind: classified.kind,
                    text_content: Some(canonical),
                    html_content: None,
                    image_bytes: None,
                    image_width: None,
                    image_height: None,
                    source_app: payload.source_app,
                    source_app_id: payload.source_app_id,
                    preview_meta: classified.preview_meta,
                    copied_at: now_ms,
                }));
            }
            let Some(text) = payload
                .text
                .or(payload.uri_list)
                .filter(|t| !t.trim().is_empty())
            else {
                return Ok(None);
            };
            let classified = classify_text(&text);
            let html_content = payload.html.filter(|h| !h.trim().is_empty());
            Ok(Some(NewClip {
                hash: sha256_hex(text.as_bytes()),
                kind: classified.kind,
                text_content: Some(text),
                html_content,
                image_bytes: None,
                image_width: None,
                image_height: None,
                source_app: payload.source_app,
                source_app_id: payload.source_app_id,
                preview_meta: classified.preview_meta,
                copied_at: now_ms,
            }))
        }
        CaptureMime::Text { .. } => {
            let Some(text) = payload.text else {
                return Ok(None);
            };
            if text.trim().is_empty() {
                return Ok(None);
            }
            let classified = classify_text(&text);
            let html_content = payload.html.filter(|h| !h.trim().is_empty());
            Ok(Some(NewClip {
                hash: sha256_hex(text.as_bytes()),
                kind: classified.kind,
                text_content: Some(text),
                html_content,
                image_bytes: None,
                image_width: None,
                image_height: None,
                source_app: payload.source_app,
                source_app_id: payload.source_app_id,
                preview_meta: classified.preview_meta,
                copied_at: now_ms,
            }))
        }
    }
}

pub fn ydotool_available() -> bool {
    Command::new("which")
        .arg("ydotool")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn ydotool_socket_ready() -> bool {
    if let Some(sock) = std::env::var_os("YDOTOOL_SOCKET")
        && !sock.is_empty()
    {
        return Path::new(&sock).exists();
    }
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime_dir.is_empty()
        && Path::new(&runtime_dir).join(".ydotool_socket").exists()
    {
        return true;
    }
    Path::new("/tmp/.ydotool_socket").exists()
}

fn run_detached_stdin_cmd(program: &str, args: &[&str], bytes: &[u8]) -> Result<(), ClipError> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes)?;
    }
    // Never wait_with_output() on wl-copy: its forked clipboard server keeps stderr open.
    let status = child.wait()?;
    if !status.success() {
        return Err(ClipError::CommandFailed(format!("{program} exited with {status}")));
    }
    Ok(())
}

pub fn copy_text_via_wl_copy(text: &str) -> Result<(), ClipError> {
    run_detached_stdin_cmd("wl-copy", &["--type", "text/plain;charset=utf-8"], text.as_bytes())
}

pub fn copy_via_wl_copy(
    clip: &Clip,
    images_dir: &Path,
    plain_only: bool,
) -> Result<(), ClipError> {
    if let Some(rel) = clip.image_path.as_deref() {
        let bytes = fs::read(images_dir.join(rel))?;
        return run_detached_stdin_cmd("wl-copy", &["--type", "image/png"], &bytes);
    }
    if clip.kind == ClipKind::File
        && let Some(raw) = clip.text_content.as_deref()
        && let Some(payloads) = build_file_clipboard_payloads(raw)
    {
        if plain_only {
            return copy_text_via_wl_copy(&payloads.plain_paths);
        }
        return run_detached_stdin_cmd("wl-copy", &["--type", URI_LIST_MIME], &payloads.uri_list);
    }
    let text = clip.text_content.as_deref().unwrap_or("");
    copy_text_via_wl_copy(text)
}

pub fn trigger_ydotool_paste() -> Result<(), ClipError> {
    thread::sleep(Duration::from_millis(YDOTOOL_DELAY_MS));
    let out = Command::new("ydotool")
        .args(["key", "29:1", "47:1", "47:0", "29:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = match (stderr.is_empty(), stdout.is_empty()) {
            (false, false) => format!("{stderr}; {stdout}"),
            (false, true) => stderr,
            (true, false) => stdout,
            (true, true) => format!("exit {}", out.status),
        };
        return Err(ClipError::CommandFailed(detail));
    }
    Ok(())
}

pub struct WlWatcherHandle {
    child: Child,
}

impl Drop for WlWatcherHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wl_paste_bytes(mime: &str, max_bytes: usize) -> Option<Vec<u8>> {
    let mut child = Command::new("wl-paste")
        .args(["--no-newline", "--type", mime])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let mut buf = Vec::new();
    let _ = stdout.take((max_bytes + 1) as u64).read_to_end(&mut buf);
    let status = child.wait().ok()?;
    if !status.success() || buf.len() > max_bytes {
        return None;
    }
    Some(buf)
}

fn wl_paste_list_types() -> Vec<String> {
    let Ok(out) = Command::new("wl-paste").arg("--list-types").output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn spawn_wl_paste_watcher(
    on_event: impl Fn(NewClip) + Send + 'static,
) -> Option<WlWatcherHandle> {
    let mut child = Command::new("wl-paste")
        .args(["--watch", "sh", "-c", "printf 'C\\n'"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    // Give wl-paste a brief moment to fail immediately on compositors without wlr-data-control (e.g. Mutter 50.1).
    thread::sleep(Duration::from_millis(120));
    if let Ok(Some(_)) = child.try_wait() {
        return None;
    }

    let stdout = child.stdout.take()?;
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if line.is_err() {
                break;
            }
            let mime_types = wl_paste_list_types();
            let secret_hint = if has_mime(&mime_types, SECRET_HINT_MIME) {
                wl_paste_bytes(SECRET_HINT_MIME, 256)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
            } else {
                None
            };
            match select_capture_mime(&mime_types, secret_hint.as_deref()) {
                CaptureMime::IgnoreSecret | CaptureMime::IgnoreEmpty => {}
                CaptureMime::ImagePng => {
                    if let Some(bytes) = wl_paste_bytes("image/png", MAX_IMAGE_BYTES)
                        && !bytes.is_empty()
                    {
                        let dims = read_png_dimensions(&bytes);
                        let (w, h) = dims.map_or((None, None), |(w, h)| (Some(w), Some(h)));
                        let classified = classify_image(w, h, bytes.len());
                        on_event(NewClip {
                            hash: sha256_hex(&bytes),
                            kind: classified.kind,
                            text_content: None,
                            html_content: None,
                            image_bytes: Some(bytes),
                            image_width: w,
                            image_height: h,
                            source_app: None,
                            source_app_id: None,
                            preview_meta: classified.preview_meta,
                            copied_at: now_unix_ms(),
                        });
                    }
                }
                CaptureMime::FileUriList => {
                    let raw = if has_mime(&mime_types, URI_LIST_MIME) {
                        wl_paste_bytes(URI_LIST_MIME, MAX_IMAGE_BYTES)
                    } else {
                        None
                    }
                    .or_else(|| {
                        has_mime(&mime_types, GNOME_COPIED_FILES_MIME)
                            .then(|| wl_paste_bytes(GNOME_COPIED_FILES_MIME, MAX_IMAGE_BYTES))
                            .flatten()
                    });
                    if let Some(bytes) = raw {
                        let uri = String::from_utf8_lossy(&bytes).into_owned();
                        let uris = normalize_file_uris(&uri);
                        if !uris.is_empty() {
                            let canonical = uris.join("\n");
                            let classified = classify_file_uris(&canonical);
                            on_event(NewClip {
                                hash: sha256_hex(canonical.as_bytes()),
                                kind: classified.kind,
                                text_content: Some(canonical),
                                html_content: None,
                                image_bytes: None,
                                image_width: None,
                                image_height: None,
                                source_app: None,
                                source_app_id: None,
                                preview_meta: classified.preview_meta,
                                copied_at: now_unix_ms(),
                            });
                            continue;
                        }
                    }
                    let fallback = text_mime_candidates(&mime_types).into_iter().find_map(|mime| {
                        let bytes = wl_paste_bytes(&mime, MAX_IMAGE_BYTES)?;
                        let decoded = String::from_utf8_lossy(&bytes).into_owned();
                        (!decoded.trim().is_empty()).then_some(decoded)
                    });
                    if let Some(text) = fallback {
                        let classified = classify_text(&text);
                        on_event(NewClip {
                            hash: sha256_hex(text.as_bytes()),
                            kind: classified.kind,
                            text_content: Some(text),
                            html_content: None,
                            image_bytes: None,
                            image_width: None,
                            image_height: None,
                            source_app: None,
                            source_app_id: None,
                            preview_meta: classified.preview_meta,
                            copied_at: now_unix_ms(),
                        });
                    }
                }
                CaptureMime::Text { has_html } => {
                    let text = text_mime_candidates(&mime_types).into_iter().find_map(|mime| {
                        let bytes = wl_paste_bytes(&mime, MAX_IMAGE_BYTES)?;
                        let decoded = String::from_utf8_lossy(&bytes).into_owned();
                        (!decoded.trim().is_empty()).then_some(decoded)
                    });
                    if let Some(text) = text {
                        let html = if has_html {
                            wl_paste_bytes("text/html", MAX_IMAGE_BYTES)
                                .map(|b| String::from_utf8_lossy(&b).into_owned())
                                .filter(|h| !h.trim().is_empty())
                        } else {
                            None
                        };
                        let classified = classify_text(&text);
                        on_event(NewClip {
                            hash: sha256_hex(text.as_bytes()),
                            kind: classified.kind,
                            text_content: Some(text),
                            html_content: html,
                            image_bytes: None,
                            image_width: None,
                            image_height: None,
                            source_app: None,
                            source_app_id: None,
                            preview_meta: classified.preview_meta,
                            copied_at: now_unix_ms(),
                        });
                    }
                }
            }
        }
    });

    Some(WlWatcherHandle { child })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::run_detached_stdin_cmd;

    #[test]
    fn detached_stdin_cmd_does_not_wait_for_forked_grandchild_stderr() {
        let start = Instant::now();
        let res = run_detached_stdin_cmd(
            "sh",
            &["-c", "cat >/dev/null; (sleep 3 &); exit 0"],
            b"png-bytes",
        );
        assert!(res.is_ok(), "unexpected error: {res:?}");
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "waited {:?} for forked grandchild holding stderr",
            start.elapsed()
        );
    }
}
