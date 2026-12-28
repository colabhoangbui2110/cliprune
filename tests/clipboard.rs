use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use cliprune::classify::ClipKind;
use cliprune::clipboard::{
    CaptureMime, IngestPayload, MAX_IMAGE_BYTES, SELF_COPY_SUPPRESS_MS, SECRET_HINT_MIME,
    SelfCopyGuard, build_new_clip_from_ingest, read_png_dimensions, read_temp_image_bounded,
    select_capture_mime, text_mime_candidates,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cliprune-clip-{prefix}-{}-{n}",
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

fn minimal_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::from(&b"\x89PNG\r\n\x1a\n"[..]);
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes
}

#[test]
fn secret_hint_and_mime_priority() {
    let secret = vec![SECRET_HINT_MIME.to_string(), "text/plain".to_string()];
    assert_eq!(
        select_capture_mime(&secret, Some(" secret\n")),
        CaptureMime::IgnoreSecret
    );
    assert_eq!(
        select_capture_mime(&secret, Some("non-secret")),
        CaptureMime::Text { has_html: false }
    );

    let img_only = vec!["image/png".to_string()];
    assert_eq!(
        select_capture_mime(&img_only, None),
        CaptureMime::ImagePng
    );

    let img_and_text = vec!["image/png".to_string(), "text/plain".to_string()];
    assert_eq!(
        select_capture_mime(&img_and_text, None),
        CaptureMime::Text { has_html: false }
    );

    let files = vec!["text/uri-list".to_string(), "text/plain".to_string()];
    assert_eq!(
        select_capture_mime(&files, None),
        CaptureMime::FileUriList
    );

    let gnome_files = vec![
        "x-special/gnome-copied-files".to_string(),
        "text/plain".to_string(),
    ];
    assert_eq!(
        select_capture_mime(&gnome_files, None),
        CaptureMime::FileUriList
    );

    let rich = vec![
        "text/plain;charset=utf-8".to_string(),
        "text/html".to_string(),
    ];
    assert_eq!(
        select_capture_mime(&rich, None),
        CaptureMime::Text { has_html: true }
    );

    assert_eq!(select_capture_mime(&[], None), CaptureMime::IgnoreEmpty);
}

#[test]
fn text_mime_candidates_prefers_exact_lowercase_and_keeps_fallbacks() {
    let warp = vec![
        "SAVE_TARGETS".to_string(),
        "TARGETS".to_string(),
        "text/plain;charset=UTF-8".to_string(),
        "text/plain;charset=utf-8".to_string(),
        "UTF8_STRING".to_string(),
    ];
    assert_eq!(
        text_mime_candidates(&warp),
        vec![
            "text/plain;charset=utf-8",
            "UTF8_STRING",
            "text/plain;charset=UTF-8",
        ]
    );

    let upper_only = vec!["text/plain;charset=UTF-8".to_string()];
    assert_eq!(
        select_capture_mime(&upper_only, None),
        CaptureMime::Text { has_html: false }
    );
    assert_eq!(
        text_mime_candidates(&upper_only),
        vec!["text/plain;charset=UTF-8"]
    );

    let parameterized = vec![
        "text/plain;charset=ISO-8859-1".to_string(),
        "text/plain".to_string(),
    ];
    assert_eq!(
        text_mime_candidates(&parameterized),
        vec!["text/plain", "text/plain;charset=ISO-8859-1"]
    );
}

#[test]
fn self_copy_guard_suppresses_echo_within_window() {
    let mut guard = SelfCopyGuard::new(SELF_COPY_SUPPRESS_MS);
    guard.mark("abc", 1000);
    guard.mark("def", 1050);
    assert!(guard.should_suppress("abc", 1100));
    assert!(guard.should_suppress("def", 1100));
    assert!(guard.should_suppress("abc", 2999));
    assert!(!guard.should_suppress("xyz", 1500));
    assert!(!guard.should_suppress("abc", 3001));
    assert!(guard.should_suppress("def", 3040));
    assert!(!guard.should_suppress("def", 3051));
}

#[test]
fn ingest_file_uris_normalizes_hash_and_falls_back_for_http_uris() {
    let tmp = TempDir::new("file-ingest");
    let crlf = build_new_clip_from_ingest(
        IngestPayload {
            mime_types: vec!["text/uri-list".into(), "text/plain".into()],
            text: Some("/tmp/a.pdf\n/tmp/b.pdf".into()),
            html: None,
            uri_list: Some("file:///tmp/a.pdf\r\nfile:///tmp/b.pdf\r\n".into()),
            image_temp_path: None,
            image_width: None,
            image_height: None,
            source_app: Some("Files".into()),
            source_app_id: Some("org.gnome.Nautilus.desktop".into()),
            password_secret: false,
        },
        &tmp.0,
        200,
    )
    .unwrap()
    .unwrap();
    let gnome = build_new_clip_from_ingest(
        IngestPayload {
            mime_types: vec!["x-special/gnome-copied-files".into()],
            text: None,
            html: None,
            uri_list: Some("copy\nfile:///tmp/a.pdf\nfile:///tmp/b.pdf".into()),
            image_temp_path: None,
            image_width: None,
            image_height: None,
            source_app: Some("Files".into()),
            source_app_id: Some("org.gnome.Nautilus.desktop".into()),
            password_secret: false,
        },
        &tmp.0,
        201,
    )
    .unwrap()
    .unwrap();
    assert_eq!(crlf.kind, ClipKind::File);
    assert_eq!(crlf.text_content.as_deref(), Some("file:///tmp/a.pdf\nfile:///tmp/b.pdf"));
    assert_eq!(crlf.hash, gnome.hash);
    assert_eq!(crlf.text_content, gnome.text_content);

    let http_uri = build_new_clip_from_ingest(
        IngestPayload {
            mime_types: vec!["text/uri-list".into(), "text/plain".into()],
            text: Some("https://example.com/doc.pdf".into()),
            html: None,
            uri_list: Some("https://example.com/doc.pdf\r\n".into()),
            image_temp_path: None,
            image_width: None,
            image_height: None,
            source_app: Some("Chrome".into()),
            source_app_id: Some("google-chrome.desktop".into()),
            password_secret: false,
        },
        &tmp.0,
        202,
    )
    .unwrap()
    .unwrap();
    assert_eq!(http_uri.kind, ClipKind::Link);
}

#[test]
fn rejects_outside_dir_symlink_and_oversized_temp_images() {
    let tmp = TempDir::new("tempimg");
    let allowed = tmp.0.join("incoming");
    let outside = tmp.0.join("outside");
    fs::create_dir_all(&allowed).unwrap();
    fs::create_dir_all(&outside).unwrap();

    // Outside file must be rejected AND NOT deleted.
    let outside_file = outside.join("secret.png");
    fs::write(&outside_file, minimal_png(10, 10)).unwrap();
    assert!(read_temp_image_bounded(&outside_file, &allowed, MAX_IMAGE_BYTES).is_err());
    assert!(outside_file.exists());

    // Symlink inside allowed dir pointing outside must be rejected AND target NOT deleted.
    let link_out = allowed.join("link-out.png");
    symlink(&outside_file, &link_out).unwrap();
    assert!(read_temp_image_bounded(&link_out, &allowed, MAX_IMAGE_BYTES).is_err());
    assert!(outside_file.exists());

    // Symlink pointing to a file inside allowed dir must also be rejected.
    let real_inside = allowed.join("real.png");
    fs::write(&real_inside, minimal_png(12, 8)).unwrap();
    let link_in = allowed.join("link-in.png");
    symlink(&real_inside, &link_in).unwrap();
    assert!(read_temp_image_bounded(&link_in, &allowed, MAX_IMAGE_BYTES).is_err());
    assert!(real_inside.exists());

    // Oversized file (> MAX_IMAGE_BYTES) rejected.
    let big = allowed.join("big.png");
    fs::write(&big, vec![0u8; MAX_IMAGE_BYTES + 1]).unwrap();
    assert!(read_temp_image_bounded(&big, &allowed, MAX_IMAGE_BYTES).is_err());

    // Valid PNG read, dimensions parsed, temp file removed.
    let bytes = read_temp_image_bounded(&real_inside, &allowed, MAX_IMAGE_BYTES).unwrap();
    assert_eq!(read_png_dimensions(&bytes), Some((12, 8)));
    assert!(!real_inside.exists());
}

#[test]
fn build_new_clip_skips_whitespace_and_password_secret() {
    let tmp = TempDir::new("ingest");
    let secret = build_new_clip_from_ingest(
        IngestPayload {
            mime_types: vec!["text/plain".into()],
            text: Some("hunter2".into()),
            html: None,
            uri_list: None,
            image_temp_path: None,
            image_width: None,
            image_height: None,
            source_app: Some("KeePassXC".into()),
            source_app_id: Some("org.keepassxc.KeePassXC".into()),
            password_secret: true,
        },
        &tmp.0,
        100,
    )
    .unwrap();
    assert!(secret.is_none());

    let ws = build_new_clip_from_ingest(
        IngestPayload {
            mime_types: vec!["text/plain".into()],
            text: Some("   \n\t ".into()),
            html: None,
            uri_list: None,
            image_temp_path: None,
            image_width: None,
            image_height: None,
            source_app: None,
            source_app_id: None,
            password_secret: false,
        },
        &tmp.0,
        101,
    )
    .unwrap();
    assert!(ws.is_none());

    let url = build_new_clip_from_ingest(
        IngestPayload {
            mime_types: vec!["text/plain".into()],
            text: Some("https://pasteapp.io/features".into()),
            html: Some("<a href=\"https://pasteapp.io/features\">Paste</a>".into()),
            uri_list: None,
            image_temp_path: None,
            image_width: None,
            image_height: None,
            source_app: Some("Chrome".into()),
            source_app_id: Some("google-chrome.desktop".into()),
            password_secret: false,
        },
        &tmp.0,
        102,
    )
    .unwrap()
    .unwrap();
    assert_eq!(url.kind, ClipKind::Link);
    assert!(url.html_content.is_some());
    assert_eq!(url.source_app.as_deref(), Some("Chrome"));
}
