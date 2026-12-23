use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use cliprune::classify::{ClipKind, sha256_hex};
use cliprune::store::{
    AutoPasteMode, ClipQuery, DockEdge, LayoutKind, NewClip, QueryTab, SecretFilter, Settings,
    Store, ThemeMode,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cliprune-test-{prefix}-{}-{n}",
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

fn text_clip(text: &str, copied_at: i64, source_app: Option<&str>) -> NewClip {
    NewClip {
        hash: sha256_hex(text.as_bytes()),
        kind: ClipKind::Text,
        text_content: Some(text.to_string()),
        html_content: None,
        image_bytes: None,
        image_width: None,
        image_height: None,
        source_app: source_app.map(str::to_string),
        source_app_id: source_app.map(|s| s.to_lowercase()),
        preview_meta: format!("{} ký tự", text.chars().count()),
        copied_at,
    }
}

fn img_clip(bytes: &[u8], copied_at: i64, source_app: Option<&str>) -> NewClip {
    NewClip {
        hash: sha256_hex(bytes),
        kind: ClipKind::Image,
        text_content: None,
        html_content: None,
        image_bytes: Some(bytes.to_vec()),
        image_width: Some(2),
        image_height: Some(2),
        source_app: source_app.map(str::to_string),
        source_app_id: None,
        preview_meta: "PNG · 2×2".to_string(),
        copied_at,
    }
}

#[test]
fn initializes_permissions_wal_and_seed_pinboards() {
    let tmp = TempDir::new("init");
    let data_dir = tmp.0.join("cliprune");
    let store = Store::open(&data_dir).unwrap();

    let dir_mode = fs::metadata(&data_dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700);
    let db_mode = fs::metadata(data_dir.join("cliprune.db"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(db_mode, 0o600);

    let boards = store.list_pinboards().unwrap();
    assert_eq!(boards.len(), 2);
    assert_eq!(boards[0].name, "Code");
    assert_eq!(boards[1].name, "Links");

    for b in boards {
        store.delete_pinboard(b.id).unwrap();
    }
    drop(store);

    let reopened = Store::open(&data_dir).unwrap();
    assert!(reopened.list_pinboards().unwrap().is_empty());
}

#[test]
fn dedup_and_retention_protect_pinned_and_stacked_items_and_images() {
    let tmp = TempDir::new("retention");
    let store = Store::open(&tmp.0).unwrap();
    let mut settings = store.load_settings().unwrap();
    settings.max_history = 2;
    store.save_settings(&settings).unwrap();

    let png_a = b"\x89PNG-clip-A";
    let png_old = b"\x89PNG-clip-old";

    let (a, inserted_a) = store.insert_or_bump_clip(img_clip(png_a, 10, Some("Firefox"))).unwrap();
    assert!(inserted_a);
    let img_a_path = store.images_dir().join(a.image_path.as_ref().unwrap());
    assert!(img_a_path.exists());
    assert_eq!(fs::metadata(&img_a_path).unwrap().permissions().mode() & 0o777, 0o600);

    let code_board = store.list_pinboards().unwrap()[0].id;
    store.set_clip_pinboard(a.id, code_board, true, 11).unwrap();

    let (b, _) = store.insert_or_bump_clip(text_clip("stacked-b", 20, None)).unwrap();
    store.stack_push(b.id).unwrap();

    let (old_img, _) = store.insert_or_bump_clip(img_clip(png_old, 30, None)).unwrap();
    let old_img_path = store.images_dir().join(old_img.image_path.as_ref().unwrap());
    assert!(old_img_path.exists());

    store.insert_or_bump_clip(text_clip("unpinned-1", 40, None)).unwrap();
    store.insert_or_bump_clip(text_clip("unpinned-2", 50, None)).unwrap();

    // old_img should be evicted along with its PNG file; pinned A and stacked B survive.
    assert!(!old_img_path.exists());
    assert!(img_a_path.exists());

    // Re-insert A with None source_app -> keeps existing "Firefox", bumps copied_at, single row.
    let (a_bumped, inserted_again) = store.insert_or_bump_clip(img_clip(png_a, 60, None)).unwrap();
    assert!(!inserted_again);
    assert_eq!(a_bumped.id, a.id);
    assert_eq!(a_bumped.copied_at, 60);
    assert_eq!(a_bumped.source_app.as_deref(), Some("Firefox"));
    assert!(a_bumped.pinboard_ids.contains(&code_board));

    let all = store
        .list_clips(&ClipQuery {
            tab: QueryTab::History,
            ..Default::default()
        })
        .unwrap();
    let hashes: Vec<&str> = all.iter().map(|c| c.hash.as_str()).collect();
    assert!(hashes.contains(&a.hash.as_str()));
    assert!(hashes.contains(&b.hash.as_str()));
    assert!(!hashes.contains(&old_img.hash.as_str()));
}

#[test]
fn search_matches_vietnamese_and_source_app() {
    let tmp = TempDir::new("search");
    let store = Store::open(&tmp.0).unwrap();
    store
        .insert_or_bump_clip(text_clip("Ghi chú Đà Nẵng hôm nay", 1, Some("Firefox")))
        .unwrap();
    store
        .insert_or_bump_clip(text_clip("Other item", 2, Some("Terminal")))
        .unwrap();

    let by_vn = store
        .list_clips(&ClipQuery {
            tab: QueryTab::History,
            search: "đà nẵng".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_vn.len(), 1);
    assert_eq!(by_vn[0].source_app.as_deref(), Some("Firefox"));

    let by_app = store
        .list_clips(&ClipQuery {
            tab: QueryTab::History,
            search: "firefox".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_app.len(), 1);
}

#[test]
fn clear_unpinned_history_preserves_pinboards_and_stack() {
    let tmp = TempDir::new("clear");
    let store = Store::open(&tmp.0).unwrap();
    let board = store.list_pinboards().unwrap()[0].id;
    let (pinned, _) = store.insert_or_bump_clip(text_clip("keep-pinned", 1, None)).unwrap();
    store.set_clip_pinboard(pinned.id, board, true, 2).unwrap();
    let (stacked, _) = store.insert_or_bump_clip(text_clip("keep-stacked", 3, None)).unwrap();
    store.stack_push(stacked.id).unwrap();
    store.insert_or_bump_clip(text_clip("drop-me", 4, None)).unwrap();

    let removed = store.clear_unpinned_history().unwrap();
    assert_eq!(removed, 1);
    assert_eq!(store.counts().unwrap(), (2, 1, 1));
}

#[test]
fn stack_handles_duplicates_edges_and_empty_pop() {
    let tmp = TempDir::new("stack");
    let store = Store::open(&tmp.0).unwrap();
    assert!(store.stack_pop_head().unwrap().is_none());

    let (a, _) = store.insert_or_bump_clip(text_clip("A", 1, None)).unwrap();
    let (b, _) = store.insert_or_bump_clip(text_clip("B", 2, None)).unwrap();
    let p1 = store.stack_push(a.id).unwrap();
    let p2 = store.stack_push(b.id).unwrap();
    let p3 = store.stack_push(a.id).unwrap();
    assert!(p1 < p2 && p2 < p3);

    // Edge reorders are safe no-ops.
    store.stack_reorder(p1, -1).unwrap();
    store.stack_reorder(p3, 1).unwrap();
    let listed = store.stack_list().unwrap();
    assert_eq!(
        listed.iter().map(|c| c.text_content.as_deref().unwrap()).collect::<Vec<_>>(),
        vec!["A", "B", "A"]
    );

    // Reorder p2 up -> [B, A, A]
    store.stack_reorder(p2, -1).unwrap();
    let listed = store.stack_list().unwrap();
    assert_eq!(
        listed.iter().map(|c| c.text_content.as_deref().unwrap()).collect::<Vec<_>>(),
        vec!["B", "A", "A"]
    );

    // Pop first duplicate leaves second A intact.
    let first = store.stack_pop_head().unwrap().unwrap();
    assert_eq!(first.text_content.as_deref(), Some("B"));
    let second_pos = store.stack_list().unwrap()[0].stack_position.unwrap();
    let popped_dup = store.stack_pop_position(second_pos).unwrap().unwrap();
    assert_eq!(popped_dup.id, a.id);
    assert_eq!(store.stack_list().unwrap().len(), 1);
    assert_eq!(store.stack_list().unwrap()[0].id, a.id);

    store.stack_clear().unwrap();
    assert!(store.stack_list().unwrap().is_empty());
}

#[test]
fn settings_round_trip() {
    let tmp = TempDir::new("settings");
    let store = Store::open(&tmp.0).unwrap();
    assert!(!store.load_settings().unwrap().auto_update);
    let custom = Settings {
        layout: LayoutKind::FloatingDock,
        dock_edge: DockEdge::Right,
        theme: ThemeMode::Light,
        max_history: 1000,
        auto_paste: AutoPasteMode::Ydotool,
        auto_mask: false,
        auto_update: true,
        paused: true,
    };
    store.save_settings(&custom).unwrap();
    drop(store);

    let reopened = Store::open(&tmp.0).unwrap();
    assert_eq!(reopened.load_settings().unwrap(), custom);

    // Verify get_clip returns None for missing ID and Some with pinboard_ids for existing ID.
    assert!(reopened.get_clip(99999).unwrap().is_none());
    let (saved, _) = reopened
        .insert_or_bump_clip(text_clip("lookup-me", 10, Some("VS Code")))
        .unwrap();
    let board = reopened.list_pinboards().unwrap()[0].id;
    reopened.set_clip_pinboard(saved.id, board, true, 11).unwrap();
    let fetched = reopened.get_clip(saved.id).unwrap().unwrap();
    assert_eq!(fetched.text_content.as_deref(), Some("lookup-me"));
    assert_eq!(fetched.pinboard_ids, vec![board]);
}

#[test]
fn filters_by_source_secret_pinboard_pinned_and_time_and_lists_sources() {
    let tmp = TempDir::new("advanced-filters");
    let store = Store::open(&tmp.0).unwrap();
    let code_board = store.list_pinboards().unwrap()[0].id;

    let (secret_clip, _) = store
        .insert_or_bump_clip(text_clip(
            "OPENAI_API_KEY=sk-proj-demo1234567890abcdef",
            1_000,
            Some("Terminal"),
        ))
        .unwrap();
    let (normal_clip, _) = store
        .insert_or_bump_clip(text_clip("hello cliprune", 5_000, Some("VS Code")))
        .unwrap();
    store
        .insert_or_bump_clip(NewClip {
            hash: sha256_hex(b"vs-code-lowercase"),
            kind: ClipKind::Text,
            text_content: Some("lowercase source".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("vs code".into()),
            source_app_id: None,
            preview_meta: String::new(),
            copied_at: 7_000,
        })
        .unwrap();
    store
        .insert_or_bump_clip(NewClip {
            hash: sha256_hex(b"desktop-id-only"),
            kind: ClipKind::Text,
            text_content: Some("from desktop id".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: None,
            source_app_id: Some("code.desktop".into()),
            preview_meta: String::new(),
            copied_at: 9_000,
        })
        .unwrap();
    store
        .set_clip_pinboard(normal_clip.id, code_board, true, 5_001)
        .unwrap();

    let only_secret = store
        .list_clips(&ClipQuery {
            secret: SecretFilter::OnlySecret,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(only_secret.len(), 1);
    assert_eq!(only_secret[0].id, secret_clip.id);

    let hide_secret = store
        .list_clips(&ClipQuery {
            secret: SecretFilter::HideSecret,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hide_secret.len(), 3);
    assert!(hide_secret.iter().all(|c| c.id != secret_clip.id));

    let by_source = store
        .list_clips(&ClipQuery {
            source_app: Some("VS Code".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_source.len(), 2);

    let by_source_id = store
        .list_clips(&ClipQuery {
            source_app: Some("code.desktop".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_source_id.len(), 1);

    let by_pinboard = store
        .list_clips(&ClipQuery {
            pinboard_id: Some(code_board),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_pinboard.len(), 1);
    assert_eq!(by_pinboard[0].id, normal_clip.id);

    let pinned_only = store
        .list_clips(&ClipQuery {
            pinned_only: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(pinned_only.len(), 1);
    assert_eq!(pinned_only[0].id, normal_clip.id);

    let recent = store
        .list_clips(&ClipQuery {
            since_ms: Some(5_000),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(recent.len(), 3);

    // Deduplicated case-insensitively and ordered by MAX(copied_at) DESC.
    let sources = store.list_source_apps().unwrap();
    assert_eq!(sources, vec!["code", "vs code", "Terminal"]);
}

#[test]
fn search_supports_accentless_vietnamese_multitoken_and_ranking() {
    let tmp = TempDir::new("vn-search");
    let store = Store::open(&tmp.0).unwrap();
    store
        .insert_or_bump_clip(text_clip("theme dark config", 30, Some("VS Code")))
        .unwrap();
    let (note, _) = store
        .insert_or_bump_clip(text_clip(
            "neo 4 cạnh; lưu ý thêm là Auto-mask trong SQLite",
            20,
            Some("antigravity-app"),
        ))
        .unwrap();
    let (danang, _) = store
        .insert_or_bump_clip(text_clip("Ghi chú Đà Nẵng hôm nay", 10, Some("Firefox")))
        .unwrap();

    // Accentless "them" matches both "thêm" (whole word) and "theme" (prefix), ranking "thêm" first.
    let them = store
        .list_clips(&ClipQuery {
            search: "them".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(them.len(), 2);
    assert_eq!(them[0].id, note.id);

    // Accented "thêm" matches only the accented clip.
    let them_accent = store
        .list_clips(&ClipQuery {
            search: "thêm".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(them_accent.len(), 1);
    assert_eq!(them_accent[0].id, note.id);

    // Accentless multi-word Vietnamese phrase.
    let dn = store
        .list_clips(&ClipQuery {
            search: "da nang".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(dn.len(), 1);
    assert_eq!(dn[0].id, danang.id);

    // Out-of-order multi-token AND across text + source app.
    let multi = store
        .list_clips(&ClipQuery {
            search: "them sqlite".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(multi.len(), 1);
    assert_eq!(multi[0].id, note.id);

    let cross_field = store
        .list_clips(&ClipQuery {
            search: "them antigravity".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(cross_field.len(), 1);
    assert_eq!(cross_field[0].id, note.id);
}

#[test]
fn secret_override_vault_source_and_schema_migration_work() {
    let tmp = TempDir::new("secret-migration");
    let db_path = tmp.0.join("cliprune.db");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE clips (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 hash TEXT NOT NULL UNIQUE,
                 kind TEXT NOT NULL,
                 text_content TEXT,
                 html_content TEXT,
                 image_path TEXT,
                 image_width INTEGER,
                 image_height INTEGER,
                 byte_size INTEGER NOT NULL,
                 source_app TEXT,
                 source_app_id TEXT,
                 preview_meta TEXT NOT NULL DEFAULT '',
                 copied_at INTEGER NOT NULL
             );
             INSERT INTO clips (
                 hash, kind, text_content, byte_size, source_app, preview_meta, copied_at
             ) VALUES (
                 'legacy-hash-1', 'text', 'legacy note', 11, 'Notes', '11 ký tự', 100
             );",
        )
        .unwrap();
    }

    let store = Store::open(&tmp.0).unwrap();
    let migrated = store.list_clips(&ClipQuery::default()).unwrap();
    assert_eq!(migrated.len(), 1);
    assert_eq!(migrated[0].text_content.as_deref(), Some("legacy note"));
    assert_eq!(migrated[0].secret_override, None);
    assert!(!migrated[0].is_secret());

    let (vault_clip, _) = store
        .insert_or_bump_clip(text_clip("hoang1234", 200, Some("Bitwarden")))
        .unwrap();
    assert!(vault_clip.is_secret());

    let (auto_clip, _) = store
        .insert_or_bump_clip(text_clip("P@ssw0rd!", 300, Some("Chrome")))
        .unwrap();
    assert!(auto_clip.is_secret());

    let only_secret = store
        .list_clips(&ClipQuery {
            secret: SecretFilter::OnlySecret,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(only_secret.len(), 2);

    // Override normal legacy note -> secret, and override auto-detected password -> non-secret.
    store.set_clip_secret(migrated[0].id, Some(true)).unwrap();
    store.set_clip_secret(auto_clip.id, Some(false)).unwrap();
    drop(store);

    let reopened = Store::open(&tmp.0).unwrap();
    let legacy_after = reopened.get_clip(migrated[0].id).unwrap().unwrap();
    assert_eq!(legacy_after.secret_override, Some(true));
    assert!(legacy_after.is_secret());

    let auto_after = reopened.get_clip(auto_clip.id).unwrap().unwrap();
    assert_eq!(auto_after.secret_override, Some(false));
    assert!(!auto_after.is_secret());

    // Stack push/list/pop use shifted column index 14 for si.position.
    let pos = reopened.stack_push(legacy_after.id).unwrap();
    let stack = reopened.stack_list().unwrap();
    assert_eq!(stack.len(), 1);
    assert_eq!(stack[0].id, legacy_after.id);
    assert_eq!(stack[0].stack_position, Some(pos));
    assert_eq!(stack[0].secret_override, Some(true));

    let popped = reopened.stack_pop_position(pos).unwrap().unwrap();
    assert_eq!(popped.id, legacy_after.id);
    assert_eq!(popped.stack_position, Some(pos));
    assert_eq!(popped.secret_override, Some(true));
}
