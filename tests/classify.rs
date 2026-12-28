use cliprune::classify::{
    ClipKind, classify_file_uris, classify_image, classify_text, extract_domain, parse_color_rgba,
    parse_file_uris, sha256_hex, truncate_chars,
};

#[test]
fn parses_valid_and_invalid_colors() {
    assert_eq!(parse_color_rgba("#f90"), Some([0xff, 0x99, 0x00, 0xff]));
    assert_eq!(parse_color_rgba("#F97316"), Some([0xf9, 0x73, 0x16, 0xff]));
    assert_eq!(
        parse_color_rgba("#f97316cc"),
        Some([0xf9, 0x73, 0x16, 0xcc])
    );
    assert_eq!(
        parse_color_rgba("rgb(249, 115, 22)"),
        Some([249, 115, 22, 255])
    );
    assert_eq!(
        parse_color_rgba("rgba(249, 115, 22, 0.5)"),
        Some([249, 115, 22, 128])
    );
    assert_eq!(parse_color_rgba("#12345"), None);
    assert_eq!(parse_color_rgba("rgb(300, 0, 0)"), None);
    assert_eq!(parse_color_rgba("rgba(0, 0, 0, 1.5)"), None);
    assert_eq!(parse_color_rgba("not-a-color"), None);
}

#[test]
fn classifies_color_link_code_and_text() {
    let color = classify_text("  #F97316  ");
    assert_eq!(color.kind, ClipKind::Color);
    assert_eq!(color.preview_meta, "#F97316");

    let link = classify_text("https://github.com/anomalyco/rune");
    assert_eq!(link.kind, ClipKind::Link);
    assert!(link.preview_meta.contains("github.com"));
    assert_eq!(
        extract_domain("https://www.pasteapp.io/pricing"),
        Some("www.pasteapp.io".to_string())
    );

    let rust_code = classify_text("pub fn toggle() {\n    overlay.show();\n}");
    assert_eq!(rust_code.kind, ClipKind::Code);

    let js_code = classify_text("const greet = (name) => {\n  return name;\n};");
    assert_eq!(js_code.kind, ClipKind::Code);

    let json = classify_text("{\"ok\": true, \"count\": 3}");
    assert_eq!(json.kind, ClipKind::Code);

    let sql = classify_text("SELECT id, text_content FROM clips WHERE kind = 'code';");
    assert_eq!(sql.kind, ClipKind::Code);

    let plain = classify_text("Remember to buy coffee beans on the way home.");
    assert_eq!(plain.kind, ClipKind::Text);
}

#[test]
fn classifies_and_decodes_file_uris() {
    use cliprune::classify::{
        build_file_clipboard_payloads, decode_file_uri_paths, normalize_file_uris,
    };

    let list = "file:///home/user/B%C3%A1o%20c%C3%A1o.pdf\r\nfile:///tmp/a.png\n";
    let names = parse_file_uris(list);
    assert_eq!(names, vec!["Báo cáo.pdf", "a.png"]);
    let classified = classify_file_uris(list);
    assert_eq!(classified.kind, ClipKind::File);
    assert!(classified.preview_meta.contains("2"));
    assert!(classified.preview_meta.contains("Báo cáo.pdf"));

    let gnome_fmt = "copy\n# comment\nfile://localhost/home/user/B%C3%A1o%20c%C3%A1o.pdf\r\nfile:///tmp/a.png\n";
    assert_eq!(
        normalize_file_uris(gnome_fmt),
        vec![
            "file://localhost/home/user/B%C3%A1o%20c%C3%A1o.pdf",
            "file:///tmp/a.png",
        ]
    );
    assert_eq!(
        decode_file_uri_paths(gnome_fmt),
        vec!["/home/user/Báo cáo.pdf", "/tmp/a.png"]
    );

    let p_crlf = build_file_clipboard_payloads(list).unwrap();
    let p_lf = build_file_clipboard_payloads(
        "file:///home/user/B%C3%A1o%20c%C3%A1o.pdf\nfile:///tmp/a.png",
    )
    .unwrap();
    let p_gnome = build_file_clipboard_payloads(
        "cut\nfile:///home/user/B%C3%A1o%20c%C3%A1o.pdf\nfile:///tmp/a.png",
    )
    .unwrap();
    assert_eq!(p_crlf, p_lf);
    assert_eq!(p_crlf, p_gnome);
    assert_eq!(
        String::from_utf8(p_crlf.gnome_copied_files).unwrap(),
        "copy\nfile:///home/user/B%C3%A1o%20c%C3%A1o.pdf\nfile:///tmp/a.png"
    );
    assert_eq!(
        String::from_utf8(p_crlf.uri_list).unwrap(),
        "file:///home/user/B%C3%A1o%20c%C3%A1o.pdf\r\nfile:///tmp/a.png\r\n"
    );
    assert_eq!(p_crlf.plain_paths, "/home/user/Báo cáo.pdf\n/tmp/a.png");
    assert_eq!(
        p_crlf.canonical_hash,
        sha256_hex(b"file:///home/user/B%C3%A1o%20c%C3%A1o.pdf\nfile:///tmp/a.png")
    );

    assert!(build_file_clipboard_payloads("https://example.com/a.pdf\n").is_none());
}

#[test]
fn classifies_image_metadata() {
    let classified = classify_image(Some(1920), Some(1080), 253_952);
    assert_eq!(classified.kind, ClipKind::Image);
    assert!(classified.preview_meta.contains("1920×1080"));
    assert!(classified.preview_meta.contains("248 KB"));
}

#[test]
fn classifies_and_summarizes_vietnamese_utf8_without_panic() {
    let sample = "Ghi chú Đà Nẵng — tiếng Việt có dấu";
    let classified = classify_text(sample);
    assert_eq!(classified.kind, ClipKind::Text);
    let truncated = truncate_chars(sample, 12);
    assert!(truncated.ends_with('…'));
    assert_eq!(truncated.chars().count(), 12);
}

#[test]
fn computes_sha256_hex() {
    assert_eq!(
        sha256_hex(b"hello"),
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
}

#[test]
fn clip_kind_round_trips_strings() {
    for kind in [
        ClipKind::Text,
        ClipKind::Code,
        ClipKind::Link,
        ClipKind::Color,
        ClipKind::Image,
        ClipKind::File,
    ] {
        assert_eq!(ClipKind::from_str_lossy(kind.as_str()), kind);
        assert!(!kind.label().is_empty());
    }
    assert_eq!(ClipKind::from_str_lossy("unknown"), ClipKind::Text);
}

#[test]
fn detects_and_masks_sensitive_text_and_formats_source() {
    use cliprune::classify::{is_sensitive_text, mask_sensitive_text, source_display_name};

    assert!(!is_sensitive_text("hello world from ClipRune"));
    assert!(!is_sensitive_text("https://github.com/anomalyco/rune"));
    assert!(is_sensitive_text("OPENAI_API_KEY=sk-proj-1234567890abcdef"));
    assert!(is_sensitive_text("ghp_1234567890abcdef123456"));
    assert!(is_sensitive_text("password=supersecret"));
    assert!(is_sensitive_text("Authorization: Bearer abcdef1234567890"));
    assert!(is_sensitive_text("-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----"));
    assert!(is_sensitive_text("4111 1111 1111 1111"));
    assert!(!is_sensitive_text("4111 1111 1111 1112"));

    let masked_kv = mask_sensitive_text("password=supersecret");
    assert!(!masked_kv.contains("supersecret"));
    assert!(masked_kv.contains("••••"));

    let masked_key = mask_sensitive_text("export KEY=sk-proj-1234567890abcdef");
    assert!(!masked_key.contains("1234567890"));

    assert_eq!(
        source_display_name(Some("Google Chrome"), Some("google-chrome.desktop")),
        Some("Google Chrome".into())
    );
    assert_eq!(
        source_display_name(None, Some("code.desktop")),
        Some("code".into())
    );
    assert_eq!(source_display_name(None, None), None);
}

#[test]
fn folds_vietnamese_diacritics_and_scores_search_matches() {
    use cliprune::classify::{fold_vietnamese, search_match_score};

    assert_eq!(
        fold_vietnamese("Lưu ý thêm ở Đà Nẵng — ĐẶC BIỆT"),
        "luu y them o da nang — dac biet"
    );
    assert_eq!(fold_vietnamese("the\u{0302}m"), "them");

    let whole = search_match_score("them", &["lưu ý thêm"]).unwrap();
    let prefix = search_match_score("them", &["theme dark"]).unwrap();
    let infix = search_match_score("them", &["anthem"]).unwrap();
    assert!(whole > prefix);
    assert!(prefix > infix);

    assert!(search_match_score("thêm", &["theme dark"]).is_none());
    assert!(search_match_score("thêm", &["lưu ý thêm"]).is_some());
    assert!(search_match_score("sqlite them", &["lưu ý thêm trong SQLite"]).is_some());
}

#[test]
fn detects_standalone_passwords_and_vault_sources_without_false_positives() {
    use cliprune::classify::{
        is_secret_source_app, is_sensitive_text, looks_like_standalone_password,
        mask_sensitive_text,
    };

    for pwd in [
        "P@ssw0rd!",
        "MyP@ss123!",
        "Tr0ub4dor&3",
        "k9$Lm2!pQ8xR",
        "s3cr3t#2026",
        "xK9mP2vQ7rT4",
        "W8nR4pL2mK",
        "aB3dE6gH9jK2mN5p",
        "P@ssw0rd2026!\n",
    ] {
        assert!(
            looks_like_standalone_password(pwd),
            "expected standalone password: {pwd:?}"
        );
        assert!(is_sensitive_text(pwd), "expected sensitive: {pwd:?}");
    }
    assert_eq!(mask_sensitive_text("P@ssw0rd!"), "••••••••");

    for benign in [
        "Hoang.Bui123@company.com",
        "550e8400-e29b-41d4-a716-446655440000",
        "13e2db37aa1bdf33641746274a07490f",
        "HelloWorld2026",
        "Base64Encoder",
        "LAP60947-hoangbm2",
        "cliprune-v0.1.2-linux-x86_64.tar.gz",
        "ubuntu:24.04",
        "LANG=en_US.UTF-8",
        "2026-12-23T11:19:12+07:00",
        "Aa1!Aa1!",
        "run(arg123)",
        "/home/user/ClipRune-v0.1.2/file.rs",
        "multiline\nP@ssw0rd!",
    ] {
        assert!(
            !looks_like_standalone_password(benign),
            "unexpected password match: {benign:?}"
        );
    }

    for (app, id) in [
        (Some("Bitwarden"), None),
        (Some("1Password"), Some("1password.desktop")),
        (Some("KeePassXC"), None),
        (Some("Proton Pass"), None),
        (None, Some("org.gnome.seahorse.Application.desktop")),
        (None, Some("org.gnome.World.Secrets.desktop")),
        (Some("Secrets"), None),
    ] {
        assert!(
            is_secret_source_app(app, id),
            "expected vault source: ({app:?}, {id:?})"
        );
    }
    for (app, id) in [
        (Some("Compass"), None),
        (Some("VS Code"), Some("code.desktop")),
        (Some("Google Chrome"), Some("google-chrome.desktop")),
        (Some("Warp"), Some("dev.warp.Warp.desktop")),
    ] {
        assert!(
            !is_secret_source_app(app, id),
            "unexpected vault source: ({app:?}, {id:?})"
        );
    }
}
