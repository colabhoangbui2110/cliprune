use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use cliprune::classify::{ClipKind, sha256_hex};
use cliprune::state::{AppState, BridgeStatus};
use cliprune::store::{LayoutKind, NewClip, QueryTab, Store};
use cliprune::ui::{UiModel, view};
use rune::{Env, Key, KeyEvent, Runtime};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cliprune-ui-{prefix}-{}-{n}",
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

fn make_model(prefix: &str) -> (TempDir, UiModel) {
    let tmp = TempDir::new(prefix);
    let store = Store::open(&tmp.0).unwrap();
    let mut app = AppState::new(store, BridgeStatus::GnomeExtension, false).unwrap();
    app.on_ingest(
        NewClip {
            hash: sha256_hex(b"fn toggle() {}"),
            kind: ClipKind::Code,
            text_content: Some("fn toggle() { overlay.show(); }".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("VS Code".into()),
            source_app_id: None,
            preview_meta: "1 dòng".into(),
            copied_at: 20,
        },
        20,
    )
    .unwrap();
    app.on_ingest(
        NewClip {
            hash: sha256_hex(b"https://pasteapp.io"),
            kind: ClipKind::Link,
            text_content: Some("https://pasteapp.io".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("Firefox".into()),
            source_app_id: None,
            preview_meta: "pasteapp.io".into(),
            copied_at: 10,
        },
        10,
    )
    .unwrap();
    (tmp, UiModel::new(app, "/usr/local/bin/cliprune toggle".into()))
}

#[test]
fn switches_all_three_layouts_from_settings_modal() {
    let (_tmp, model) = make_model("layouts");
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 600.0), env);
    rt.frame(0.0);
    assert!(rt.find("layout-bottom-strip").is_some());

    rt.click("settings-btn");
    rt.frame(1.0 / 60.0);
    assert!(rt.find("settings-modal").is_some());

    rt.click("pick-layout-spotlight");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.settings.layout, LayoutKind::Spotlight);
    assert!(rt.find("layout-spotlight").is_some());

    rt.click("pick-layout-floating_dock");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.settings.layout, LayoutKind::FloatingDock);
    assert!(rt.find("layout-floating-dock").is_some());
}

#[test]
fn code_filter_chip_and_stack_button_work_in_spotlight() {
    let (_tmp, mut model) = make_model("filter");
    model.app.set_layout(LayoutKind::Spotlight);
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (920.0, 560.0), env);
    rt.frame(0.0);
    assert_eq!(rt.state.app.clips.len(), 2);

    rt.click("filter-code");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 1);
    assert_eq!(rt.state.app.clips[0].kind, ClipKind::Code);

    rt.click("preview-add-stack");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.counts.2, 1);
    rt.update(|s, _| s.app.set_tab(QueryTab::Stack));
    rt.frame(1.0 / 60.0);
    assert!(rt.find("tab-stack").is_some());
}

#[test]
fn space_opens_and_esc_closes_quick_look_in_floating_dock() {
    let (_tmp, mut model) = make_model("quicklook");
    model.app.set_layout(LayoutKind::FloatingDock);
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (980.0, 520.0), env);
    rt.frame(0.0);
    assert!(rt.find("quick-look-drawer").is_none());

    rt.update(|_, tx| tx.focus("cliprune-root", true));
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Text(" ".into())));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.quick_look);
    assert!(rt.find("quick-look-drawer").is_some());

    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.quick_look);
    assert!(rt.find("quick-look-drawer").is_none());
}

#[test]
fn pin_picker_creates_pinboard_and_empty_state_renders() {
    let (_tmp, model) = make_model("pin-empty");
    let env = Env { system_dark: false, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 400.0), env);
    rt.frame(0.0);

    rt.update(|s, _| {
        s.app.pin_picker_open = true;
        s.pinboard_edit.replace_text("Snippets");
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.find("pin-picker-modal").is_some());
    rt.click("create-pinboard-btn");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.pinboards.iter().any(|p| p.name == "Snippets"));

    rt.update(|s, _| {
        s.app.pin_picker_open = false;
        s.app.set_search("no-such-clip-zzzz".into());
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.find("empty-state").is_some());
}

#[test]
fn pin_picker_renames_and_deletes_pinboard() {
    let (_tmp, model) = make_model("pin-crud");
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 500.0), env);
    rt.frame(0.0);

    let first_id = rt.state.app.pinboards[0].id;
    rt.update(|s, _| {
        s.app.pin_picker_open = true;
    });
    rt.frame(1.0 / 60.0);
    rt.click(&format!("pin-rename-start-{first_id}"));
    rt.frame(1.0 / 60.0);
    rt.update(|s, _| s.pinboard_edit.replace_text("Renamed"));
    rt.frame(1.0 / 60.0);
    rt.click("pin-rename-save");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.app.pinboards.iter().find(|p| p.id == first_id).unwrap().name,
        "Renamed"
    );

    rt.click(&format!("pin-delete-{first_id}"));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.pinboards.iter().all(|p| p.id != first_id));
}
