use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use cliprune::classify::{ClipKind, sha256_hex};
use cliprune::state::{AppState, BridgeStatus};
use cliprune::store::{DockEdge, LayoutKind, NewClip, QueryTab, Store};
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

#[test]
fn settings_close_button_emits_sync_placement_false() {
    use cliprune::state::UiEffect;
    use std::sync::{Arc, Mutex};

    let (_tmp, mut model) = make_model("settings-close-fx");
    let captured: Arc<Mutex<Vec<UiEffect>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_cb = Arc::clone(&captured);
    model.effect_sink = Some(Arc::new(move |fx| {
        cap_cb.lock().unwrap().push(fx);
    }));
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 540.0), env);
    rt.frame(0.0);

    rt.click("settings-btn");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.settings_open);

    rt.click("settings-close");
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.settings_open);
    let events = captured.lock().unwrap();
    assert!(matches!(
        events.last(),
        Some(UiEffect::SyncPlacement { modal_open: false, .. })
    ));
}

#[test]
fn bottom_strip_filter_chips_and_card_actions_work() {
    let (_tmp, model) = make_model("strip-actions");
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 305.0), env);
    rt.frame(0.0);
    assert_eq!(rt.state.app.clips.len(), 2);

    rt.click("filter-code");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 1);
    assert_eq!(rt.state.app.clips[0].kind, ClipKind::Code);

    rt.click("clear-filters-btn");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 2);

    rt.click("card-pin-0");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.pin_picker_open);
    rt.click("pin-picker-close");
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.pin_picker_open);

    rt.click("pinboard-add-btn");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.pin_picker_open);
}

#[test]
fn stack_toolbar_and_card_reorder_controls_work() {
    let (_tmp, mut model) = make_model("stack-controls");
    let id0 = model.app.clips[0].id;
    let id1 = model.app.clips[1].id;
    model.app.store.stack_push(id0).unwrap();
    model.app.store.stack_push(id1).unwrap();
    model.app.set_tab(QueryTab::Stack);
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 305.0), env);
    rt.frame(0.0);
    assert_eq!(rt.state.app.clips[0].id, id0);

    rt.click("stack-rec-toggle");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.stack_recording);

    rt.click("card-stack-left-1");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips[0].id, id1);

    rt.click("card-stack-remove-0");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.counts.2, 1);

    rt.click("stack-clear-btn");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.counts.2, 0);
}

#[test]
fn pinboard_empty_state_renders() {
    let (_tmp, mut model) = make_model("pb-empty");
    let links_id = model.app.pinboards[1].id;
    model.app.set_tab(QueryTab::Pinboard(links_id));
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 305.0), env);
    rt.frame(0.0);
    assert!(rt.find("empty-state").is_some());
    assert!(rt.state.app.clips.is_empty());
}

#[test]
fn floating_dock_edge_selector_updates_edge_and_has_no_drag_handle() {
    let (_tmp, mut model) = make_model("dock-edge-ui");
    model.app.set_layout(LayoutKind::FloatingDock);
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1240.0, 660.0), env);
    rt.frame(0.0);
    assert!(rt.find("window-drag-handle").is_none());

    rt.click("settings-btn");
    rt.frame(1.0 / 60.0);
    rt.click("dock-edge-left");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.settings.dock_edge, DockEdge::Left);

    rt.click("dock-edge-right");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.settings.dock_edge, DockEdge::Right);

    rt.click("dock-edge-top");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.settings.dock_edge, DockEdge::Top);

    rt.click("dock-edge-bottom");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.settings.dock_edge, DockEdge::Bottom);
}

#[test]
fn multi_select_bar_and_autostart_and_automask_toggles_work() {
    use cliprune::state::UiEffect;
    use std::sync::{Arc, Mutex};

    let (_tmp, mut model) = make_model("multi-autostart-ui");
    let captured: Arc<Mutex<Vec<UiEffect>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_cb = Arc::clone(&captured);
    model.effect_sink = Some(Arc::new(move |fx| {
        cap_cb.lock().unwrap().push(fx);
    }));
    let autostart_calls: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let auto_cb = Arc::clone(&autostart_calls);
    model.autostart_toggle = Some(Arc::new(move |enabled| {
        auto_cb.lock().unwrap().push(enabled);
        Ok(enabled)
    }));

    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 540.0), env);
    rt.frame(0.0);

    rt.click("card-select-0");
    rt.frame(1.0 / 60.0);
    rt.click("card-select-1");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.selected_clip_ids.len(), 2);
    assert!(rt.find("multi-copy-btn").is_some());

    rt.click("multi-sep-btn");
    rt.frame(1.0 / 60.0);
    rt.click("multi-copy-btn");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.selected_clip_ids.is_empty());
    assert!(captured.lock().unwrap().iter().any(|e| matches!(
        e,
        UiEffect::CopyMergedAndHide { text, .. } if text.contains("\n\n")
    )));

    rt.click("settings-btn");
    rt.frame(1.0 / 60.0);
    rt.click("autostart-toggle");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.autostart_enabled);
    assert_eq!(*autostart_calls.lock().unwrap(), vec![true]);

    assert!(rt.state.app.settings.auto_mask);
    rt.click("auto-mask-toggle");
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.settings.auto_mask);
}

#[test]
fn filter_quick_secret_and_filter_modal_controls_work() {
    use cliprune::state::UiEffect;
    use std::sync::{Arc, Mutex};

    let (_tmp, mut model) = make_model("filter-modal-ui");
    model
        .app
        .on_ingest(
            NewClip {
                hash: sha256_hex(b"OPENAI_API_KEY=sk-proj-test1234567890abcdef"),
                kind: ClipKind::Text,
                text_content: Some("OPENAI_API_KEY=sk-proj-test1234567890abcdef".into()),
                html_content: None,
                image_bytes: None,
                image_width: None,
                image_height: None,
                source_app: Some("Terminal".into()),
                source_app_id: None,
                preview_meta: "43 ký tự".into(),
                copied_at: 30,
            },
            30,
        )
        .unwrap();
    let vscode_id = model
        .app
        .clips
        .iter()
        .find(|c| c.source_app.as_deref() == Some("VS Code"))
        .unwrap()
        .id;
    let board_id = model.app.pinboards[0].id;
    model.app.toggle_pin(vscode_id, board_id, 31).unwrap();

    let captured: Arc<Mutex<Vec<UiEffect>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_cb = Arc::clone(&captured);
    model.effect_sink = Some(Arc::new(move |fx| {
        cap_cb.lock().unwrap().push(fx);
    }));

    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 560.0), env);
    rt.frame(0.0);
    assert_eq!(rt.state.app.clips.len(), 3);

    // Quick 1-click Secret filter chip toggles OnlySecret <-> All.
    rt.click("filter-secret-quick");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 1);
    assert_eq!(rt.state.app.clips[0].source_app.as_deref(), Some("Terminal"));
    rt.click("filter-secret-quick");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 3);

    // Open filter modal and verify placement effect.
    rt.click("filter-panel-btn");
    rt.frame(1.0 / 60.0);
    assert!(rt.find("filter-modal").is_some());
    assert!(matches!(
        captured.lock().unwrap().last(),
        Some(UiEffect::SyncPlacement {
            modal_open: true,
            ..
        })
    ));

    // Hide secret leaves 2 clips.
    rt.click("filter-secret-hide");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 2);

    // Filter by most recent source (Terminal) combined with HideSecret leaves 0 clips,
    // then clearing restores all 3.
    rt.click("filter-source-0");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.clips.is_empty());
    rt.click("filter-modal-clear");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 3);

    // Pinned-only leaves the 1 pinned VS Code clip.
    rt.click("filter-pinned-only");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 1);
    assert_eq!(rt.state.app.clips[0].id, vscode_id);

    // Closing modal emits modal_open: false.
    rt.click("filter-modal-close");
    rt.frame(1.0 / 60.0);
    assert!(rt.find("filter-modal").is_none());
    assert!(matches!(
        captured.lock().unwrap().last(),
        Some(UiEffect::SyncPlacement {
            modal_open: false,
            ..
        })
    ));
}

#[test]
fn settings_shortcut_presets_and_custom_input_work() {
    use cliprune::shortcut::parse_to_gsettings_binding;
    use std::sync::{Arc, Mutex};

    let (_tmp, mut model) = make_model("shortcut-ui");
    let calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_cb = Arc::clone(&calls);
    model.shortcut_apply = Some(Arc::new(move |raw| {
        calls_cb.lock().unwrap().push(raw.to_string());
        parse_to_gsettings_binding(raw)
    }));

    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1060.0, 640.0), env);
    rt.frame(0.0);

    rt.click("settings-btn");
    rt.frame(1.0 / 60.0);
    assert!(rt.find("settings-modal").is_some());

    rt.click("shortcut-preset-ctrl-alt-v");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.shortcut_binding, "<Control><Alt>v");
    assert_eq!(rt.state.shortcut_edit.text, "Ctrl+Alt+V");

    rt.click("shortcut-preset-alt-v");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.shortcut_binding, "<Alt>v");
    assert_eq!(rt.state.shortcut_edit.text, "Alt+V");

    rt.update(|s, _| s.shortcut_edit.replace_text("Super+Shift+H"));
    rt.frame(1.0 / 60.0);
    rt.click("shortcut-apply-btn");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.shortcut_binding, "<Super><Shift>h");
    assert_eq!(rt.state.shortcut_edit.text, "Super+Shift+H");

    // Invalid bare key keeps previous binding and surfaces error toast.
    rt.update(|s, _| s.shortcut_edit.replace_text("v"));
    rt.frame(1.0 / 60.0);
    rt.click("shortcut-apply-btn");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.shortcut_binding, "<Super><Shift>h");
    assert!(
        rt.state
            .app
            .toast
            .as_ref()
            .is_some_and(|(m, _)| m.contains("Lỗi phím tắt"))
    );

    assert_eq!(
        *calls.lock().unwrap(),
        vec!["<Control><Alt>v", "<Alt>v", "Super+Shift+H", "v"]
    );
}

#[test]
fn spotlight_row_selects_on_first_click_and_copies_on_second_click() {
    use cliprune::state::UiEffect;
    use std::sync::{Arc, Mutex};

    let (_tmp, mut model) = make_model("spotlight-click-copy");
    model.app.set_layout(LayoutKind::Spotlight);
    let captured: Arc<Mutex<Vec<UiEffect>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_cb = Arc::clone(&captured);
    model.effect_sink = Some(Arc::new(move |fx| {
        cap_cb.lock().unwrap().push(fx);
    }));

    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1060.0, 640.0), env);
    rt.frame(0.0);
    assert_eq!(rt.state.app.selected_index, 0);

    // First click on row 1 selects it without copying.
    rt.click("sp-row-1");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.selected_index, 1);
    assert!(captured.lock().unwrap().is_empty());

    // Second click on the already-selected row copies & hides.
    rt.click("sp-row-1");
    rt.frame(1.0 / 60.0);
    assert!(captured.lock().unwrap().iter().any(|fx| matches!(
        fx,
        UiEffect::CopyAndHide { clip, .. } if clip.source_app.as_deref() == Some("Firefox")
    )));
}

#[test]
fn card_and_preview_secret_toggle_buttons_work() {
    let (_tmp, model) = make_model("secret-toggle-ui");
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 560.0), env);
    rt.frame(0.0);
    assert!(!rt.state.app.clips[0].is_secret());

    // Bottom Strip card button marks clip 0 as Secret.
    rt.click("card-secret-0");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.clips[0].is_secret());
    assert_eq!(rt.state.app.clips[0].secret_override, Some(true));

    // Switch to Spotlight and unmark via preview-secret-toggle.
    rt.update(|s, _| {
        s.app.set_layout(LayoutKind::Spotlight);
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.find("preview-secret-toggle").is_some());
    assert!(rt.find("preview-reveal-toggle").is_some());

    rt.click("preview-secret-toggle");
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.clips[0].is_secret());
    assert_eq!(rt.state.app.clips[0].secret_override, Some(false));
    assert!(rt.find("preview-reveal-toggle").is_none());
}

#[test]
fn bottom_strip_space_quick_look_preserves_window_width() {
    let (_tmp, model) = make_model("bottom-strip-ql-width");
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1920.0, 368.0), env);
    rt.frame(0.0);

    assert_eq!(rt.state.bottom_strip_width.get(), 1920.0);
    assert_eq!(
        rt.state
            .placement_target_size(LayoutKind::BottomStrip, DockEdge::Bottom, true, false),
        (1920.0, 368.0)
    );
    assert_eq!(
        rt.state
            .placement_target_size(LayoutKind::BottomStrip, DockEdge::Bottom, false, true),
        (1920.0, 620.0)
    );

    rt.update(|_, tx| tx.focus("cliprune-root", true));
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Text(" ".into())));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.quick_look);
    assert!(rt.find("quick-look-drawer").is_some());
    assert_eq!(rt.state.bottom_strip_width.get(), 1920.0);

    // Switching to Spotlight and back preserves the measured BottomStrip width.
    rt.update(|s, _| {
        s.app.set_layout(LayoutKind::Spotlight);
    });
    rt.set_viewport((1060.0, 640.0), 1.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.bottom_strip_width.get(), 1920.0);

    rt.update(|s, _| {
        s.app.set_layout(LayoutKind::BottomStrip);
    });
    assert_eq!(
        rt.state
            .placement_target_size(LayoutKind::BottomStrip, DockEdge::Bottom, false, false),
        (1920.0, 368.0)
    );
}

#[test]
fn arrow_navigation_scrolls_selected_card_into_view() {
    let (_tmp, mut model) = make_model("arrow-scroll");
    for i in 0..10 {
        let body = format!("clip number {i}");
        model
            .app
            .on_ingest(
                NewClip {
                    hash: sha256_hex(body.as_bytes()),
                    kind: ClipKind::Text,
                    text_content: Some(body),
                    html_content: None,
                    image_bytes: None,
                    image_width: None,
                    image_height: None,
                    source_app: Some("Warp".into()),
                    source_app_id: None,
                    preview_meta: "1 dòng".into(),
                    copied_at: 100 + i,
                },
                100 + i,
            )
            .unwrap();
    }
    assert_eq!(model.app.clips.len(), 12);

    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 368.0), env);
    rt.frame(0.0);
    assert_eq!(rt.scroll_offset_f64("strip-scroll").unwrap().0, 0.0);

    rt.update(|_, tx| tx.focus("cliprune-root", true));
    rt.frame(1.0 / 60.0);
    for _ in 0..8 {
        rt.key(KeyEvent::from(Key::Right));
        rt.frame(1.0 / 60.0);
    }
    for _ in 0..35 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.app.selected_index, 8);
    assert!(
        rt.scroll_offset_f64("strip-scroll").unwrap().0 > 0.0,
        "expected strip-scroll to move right, got {:?}",
        rt.scroll_offset_f64("strip-scroll")
    );

    for _ in 0..8 {
        rt.key(KeyEvent::from(Key::Left));
        rt.frame(1.0 / 60.0);
    }
    for _ in 0..35 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.app.selected_index, 0);
    assert_eq!(rt.scroll_offset_f64("strip-scroll").unwrap().0, 0.0);

    rt.update(|s, _| {
        s.app.set_layout(LayoutKind::Spotlight);
    });
    rt.set_viewport((920.0, 420.0), 1.0);
    rt.frame(1.0 / 60.0);
    rt.update(|_, tx| tx.focus("cliprune-root", true));
    rt.frame(1.0 / 60.0);
    for _ in 0..10 {
        rt.key(KeyEvent::from(Key::Down));
        rt.frame(1.0 / 60.0);
    }
    for _ in 0..35 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.app.selected_index, 10);
    assert!(
        rt.scroll_offset_f64("spotlight-list").unwrap().1 > 0.0,
        "expected spotlight-list to scroll down, got {:?}",
        rt.scroll_offset_f64("spotlight-list")
    );
}

#[test]
fn ctrl_f_toggle_down_exit_delete_guard_and_type_to_search_work_in_runtime() {
    use cliprune::state::UiEffect;
    use rune::Mods;
    use std::sync::{Arc, Mutex};

    let (_tmp, mut model) = make_model("ctrl-f-ux");
    let captured: Arc<Mutex<Vec<UiEffect>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_cb = Arc::clone(&captured);
    model.effect_sink = Some(Arc::new(move |fx| {
        cap_cb.lock().unwrap().push(fx);
    }));

    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 420.0), env);
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("cliprune-root", true));
    rt.frame(1.0 / 60.0);

    let ctrl = Mods { cmd: true, ctrl: true, ..Mods::default() };

    // Ctrl+F focuses search-input.
    rt.key(KeyEvent { key: Key::Command('f'), mods: ctrl });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.search_focused);

    // Typing filters clips; Delete inside search-input must NOT delete clips.
    rt.key(KeyEvent::from(Key::Text("toggle".into())));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.search_edit.text, "toggle");
    assert_eq!(rt.state.app.clips.len(), 1);
    rt.key(KeyEvent::from(Key::Delete));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.store.counts().unwrap().0, 2);

    // 2nd Ctrl+F unfocuses to root while preserving query.
    rt.key(KeyEvent { key: Key::Command('f'), mods: ctrl });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.search_focused);
    assert_eq!(rt.state.app.search, "toggle");
    assert_eq!(rt.state.app.clips.len(), 1);

    // Down in BottomStrip exits search-input keeping query.
    rt.key(KeyEvent { key: Key::Command('f'), mods: ctrl });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.search_focused);
    assert_eq!(rt.state.search_edit.range(), (0, "toggle".len()));
    rt.key(KeyEvent::from(Key::Down));
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.search_focused);
    assert_eq!(rt.state.app.search, "toggle");

    // Clear search and test Type-to-search vs Space vs '/'.
    rt.update(|s, tx| {
        s.app.set_search(String::new());
        s.sync_search_edit();
        s.app.search_focused = false;
        tx.focus("cliprune-root", true);
    });
    rt.frame(1.0 / 60.0);

    // Space still opens Quick Look.
    rt.key(KeyEvent::from(Key::Text(" ".into())));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.quick_look);
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.quick_look);

    // '/' focuses Search without inserting '/'.
    rt.key(KeyEvent::from(Key::Text("/".into())));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.search_focused);
    assert_eq!(rt.state.search_edit.text, "");

    // Unfocus then Type-to-search inserts 'p' and filters to pasteapp link.
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.search_focused);
    rt.key(KeyEvent::from(Key::Text("p".into())));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.search_focused);
    assert_eq!(rt.state.search_edit.text, "p");
    assert_eq!(rt.state.app.clips.len(), 1);
    assert_eq!(rt.state.app.clips[0].kind, ClipKind::Link);

    // In Spotlight, Down moves selection while staying in search-input.
    rt.update(|s, tx| {
        s.app.set_layout(LayoutKind::Spotlight);
        s.app.set_search(String::new());
        s.sync_search_edit();
        s.app.selected_index = 0;
        tx.focus("search-input", true);
    });
    rt.set_viewport((1060.0, 640.0), 1.0);
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Down));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.selected_index, 1);
    assert!(rt.state.app.search_focused);

    // Enter inside search-input copies selected clip and hides.
    captured.lock().unwrap().clear();
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(1.0 / 60.0);
    assert!(captured.lock().unwrap().iter().any(|fx| matches!(
        fx,
        UiEffect::CopyAndHide { clip, .. } if clip.kind == ClipKind::Link
    )));
}

#[test]
fn fast_nav_tab_jump_toggles_and_modal_enter_submit_work_in_runtime() {
    use cliprune::shortcut::parse_to_gsettings_binding;
    use cliprune::state::UiEffect;
    use rune::Mods;
    use std::sync::{Arc, Mutex};

    let (_tmp, mut model) = make_model("fast-nav-modals");
    for i in 0..10 {
        let body = format!("clip number {i}");
        model
            .app
            .on_ingest(
                NewClip {
                    hash: sha256_hex(body.as_bytes()),
                    kind: ClipKind::Text,
                    text_content: Some(body),
                    html_content: None,
                    image_bytes: None,
                    image_width: None,
                    image_height: None,
                    source_app: Some("Warp".into()),
                    source_app_id: None,
                    preview_meta: "1 dòng".into(),
                    copied_at: 100 + i,
                },
                100 + i,
            )
            .unwrap();
    }
    model.shortcut_apply = Some(Arc::new(parse_to_gsettings_binding));
    let captured: Arc<Mutex<Vec<UiEffect>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_cb = Arc::clone(&captured);
    model.effect_sink = Some(Arc::new(move |fx| {
        cap_cb.lock().unwrap().push(fx);
    }));

    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 620.0), env);
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("cliprune-root", true));
    rt.frame(1.0 / 60.0);

    let ctrl = Mods { cmd: true, ctrl: true, ..Mods::default() };
    let ctrl_shift = Mods {
        cmd: true,
        ctrl: true,
        shift: true,
        ..Mods::default()
    };

    // End / Home / PageDown / PageUp.
    rt.key(KeyEvent::from(Key::End));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.selected_index, 11);
    rt.key(KeyEvent::from(Key::PageUp));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.selected_index, 6);
    rt.key(KeyEvent::from(Key::PageDown));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.selected_index, 11);
    rt.key(KeyEvent::from(Key::Home));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.selected_index, 0);

    // Ctrl+H toggles secret, Ctrl+Shift+L toggles secret-only filter, Ctrl+Shift+P pauses.
    rt.key(KeyEvent { key: Key::Command('h'), mods: ctrl });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.clips[0].is_secret());

    rt.key(KeyEvent { key: Key::Command('l'), mods: ctrl_shift });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 1);
    rt.key(KeyEvent { key: Key::Command('l'), mods: ctrl_shift });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.clips.len(), 12);

    rt.key(KeyEvent { key: Key::Command('p'), mods: ctrl_shift });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.settings.paused);
    rt.key(KeyEvent { key: Key::Command('p'), mods: ctrl_shift });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.settings.paused);

    // Ctrl+1..9 tab jumps.
    let first_pb = rt.state.app.pinboards[0].id;
    rt.key(KeyEvent { key: Key::Command('2'), mods: ctrl });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.tab, QueryTab::Pinboard(first_pb));
    rt.key(KeyEvent { key: Key::Command('9'), mods: ctrl });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.tab, QueryTab::Stack);
    rt.key(KeyEvent { key: Key::Command('1'), mods: ctrl });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.app.tab, QueryTab::History);

    // Enter inside new-pinboard-input creates pinboard; Esc closes modal & emits FocusRoot.
    rt.key(KeyEvent { key: Key::Command('p'), mods: ctrl });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.pin_picker_open);
    rt.update(|s, tx| {
        s.pinboard_edit.replace_text("CLI");
        tx.focus("new-pinboard-input", true);
    });
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.pinboards.iter().any(|p| p.name == "CLI"));
    captured.lock().unwrap().clear();
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.pin_picker_open);
    assert!(captured.lock().unwrap().contains(&UiEffect::FocusRoot));

    // Enter inside shortcut-binding-input applies shortcut; Esc closes modal & emits FocusRoot.
    rt.key(KeyEvent { key: Key::Command(','), mods: ctrl });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.settings_open);
    rt.update(|s, tx| {
        s.shortcut_edit.replace_text("Ctrl+Alt+X");
        tx.focus("shortcut-binding-input", true);
    });
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.shortcut_binding, "<Control><Alt>x");
    captured.lock().unwrap().clear();
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.settings_open);
    assert!(captured.lock().unwrap().contains(&UiEffect::FocusRoot));
}

fn png_crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn png_adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let crc = png_crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn solid_png(width: u32, height: u32) -> Vec<u8> {
    let mut raw = Vec::with_capacity(height as usize * (width as usize + 1));
    for _ in 0..height {
        raw.push(0); // filter type None
        raw.resize(raw.len() + width as usize, 0x88);
    }
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, c) in chunks.iter().enumerate() {
        let is_last = i + 1 == chunks.len();
        zlib.push(u8::from(is_last));
        let len = c.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(c);
    }
    zlib.extend_from_slice(&png_adler32(&raw).to_be_bytes());

    let mut out = Vec::from(&b"\x89PNG\r\n\x1a\n"[..]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 0, 0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(&mut out, b"IDAT", &zlib);
    png_chunk(&mut out, b"IEND", &[]);
    out
}

fn rect_of(rt: &Runtime<UiModel>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element '{key}'"))
        .rect
}

fn assert_inside(inner: [f32; 4], outer: [f32; 4], label: &str) {
    let eps = 1.5;
    assert!(
        inner[0] >= outer[0] - eps
            && inner[1] >= outer[1] - eps
            && inner[0] + inner[2] <= outer[0] + outer[2] + eps
            && inner[1] + inner[3] <= outer[1] + outer[3] + eps,
        "{label} ({inner:?}) escaped container ({outer:?})"
    );
}

#[test]
fn large_and_odd_aspect_images_do_not_break_quick_look_or_card_layout() {
    use rune::ImageCache;
    use std::sync::Arc;

    let (_tmp, mut model) = make_model("img-aspect-ql");
    model.image_cache = Some(ImageCache::new(Arc::new(|| {})));

    let specs = [
        ("tall", 200u32, 900u32, 300i64),
        ("square", 900u32, 900u32, 200i64),
        ("wide", 1200u32, 200u32, 100i64),
    ];
    for (name, w, h, ts) in specs {
        let bytes = solid_png(w, h);
        model
            .app
            .on_ingest(
                NewClip {
                    hash: sha256_hex(name.as_bytes()),
                    kind: ClipKind::Image,
                    text_content: None,
                    html_content: None,
                    image_bytes: Some(bytes),
                    image_width: Some(w),
                    image_height: Some(h),
                    source_app: Some("Screenshot".into()),
                    source_app_id: None,
                    preview_meta: format!("PNG · {w}×{h}"),
                    copied_at: ts,
                },
                ts,
            )
            .unwrap();
    }
    let rels: Vec<String> = model
        .app
        .clips
        .iter()
        .filter_map(|c| c.image_path.clone())
        .collect();
    assert_eq!(rels.len(), 3);
    for rel in &rels {
        let img = model.load_image(rel).expect("image load handle");
        img.wait().expect("decoded synthetic PNG");
    }

    // Bottom Strip: cards stay bounded and Quick Look stays strictly inside 780x266.
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1920.0, 368.0), env);
    rt.frame(0.0);
    let card0 = rect_of(&rt, "clip-card-0");
    // Selected card uses a 1.015x lift scale (232 * 1.015 = 235.48).
    assert!(card0[3] <= 236.0, "clip-card-0 overflowed: {card0:?}");
    assert_inside(rect_of(&rt, "card-delete-0"), card0, "card-delete-0");

    rt.update(|_, tx| tx.focus("cliprune-root", true));
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Text(" ".into())));
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);

    for idx in 0..3 {
        rt.update(|s, _| s.app.selected_index = idx);
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);

        let drawer = rect_of(&rt, "quick-look-drawer");
        let close = rect_of(&rt, "quick-look-close");
        let body = rect_of(&rt, "preview-body-frame");
        let img_box = rect_of(&rt, "preview-image-box");
        let copy = rect_of(&rt, "preview-copy");
        let del = rect_of(&rt, "preview-delete");

        assert_inside(drawer, [0.0, 0.0, 1920.0, 368.0], "strip drawer");
        assert!((drawer[2] - 780.0).abs() <= 1.0, "drawer width: {drawer:?}");
        assert!((drawer[3] - 266.0).abs() <= 1.0, "drawer height: {drawer:?}");
        assert_inside(close, drawer, "quick-look-close");
        assert_inside(copy, drawer, "preview-copy");
        assert_inside(del, drawer, "preview-delete");
        assert_inside(img_box, body, "preview-image-box");
        assert!(
            close[1] + close[3] <= body[1] + 1.5,
            "header {close:?} overlaps body {body:?}"
        );
        assert!(
            body[1] + body[3] <= copy[1] + 1.5,
            "body {body:?} overlaps actions {copy:?}"
        );
        assert!(
            img_box[2] > 40.0 && img_box[3] > 40.0,
            "preview-image-box collapsed: {img_box:?}"
        );
    }

    // Floating Dock horizontal (Bottom and Top) with tall 200x900 image.
    for edge in [DockEdge::Bottom, DockEdge::Top] {
        rt.update(|s, _| {
            s.app.set_layout(LayoutKind::FloatingDock);
            s.app.set_dock_edge(edge);
            s.app.selected_index = 0;
            s.app.quick_look = true;
        });
        rt.set_viewport((1240.0, 660.0), 1.0);
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);

        let vp = [0.0, 0.0, 1240.0, 660.0];
        let drawer = rect_of(&rt, "quick-look-drawer");
        let copy = rect_of(&rt, "preview-copy");
        let scroll = rect_of(&rt, "dock-scroll");
        let card = rect_of(&rt, "clip-card-0");
        let img_box = rect_of(&rt, "preview-image-box");

        assert_inside(drawer, vp, &format!("dock {edge:?} drawer"));
        assert_inside(copy, drawer, &format!("dock {edge:?} preview-copy"));
        assert_inside(scroll, vp, &format!("dock {edge:?} dock-scroll"));
        assert_inside(card, vp, &format!("dock {edge:?} clip-card-0"));
        assert!(
            img_box[2] > 40.0 && img_box[3] > 40.0,
            "dock {edge:?} image box collapsed: {img_box:?}"
        );
    }

    // Spotlight with tall 200x900 image.
    rt.update(|s, _| {
        s.app.set_layout(LayoutKind::Spotlight);
        s.app.quick_look = false;
        s.app.selected_index = 0;
    });
    rt.set_viewport((1060.0, 640.0), 1.0);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);

    let vp = [0.0, 0.0, 1060.0, 640.0];
    let pane = rect_of(&rt, "preview-pane");
    let body = rect_of(&rt, "preview-body-frame");
    let img_box = rect_of(&rt, "preview-image-box");
    let copy = rect_of(&rt, "preview-copy");
    assert_inside(pane, vp, "spotlight preview-pane");
    assert_inside(img_box, body, "spotlight preview-image-box");
    assert_inside(copy, pane, "spotlight preview-copy");
    assert!(
        img_box[2] > 40.0 && img_box[3] > 40.0,
        "spotlight image box collapsed: {img_box:?}"
    );
}

#[test]
fn settings_update_controls_and_toolbar_badge_work() {
    use cliprune::updater::{UpdateInfo, UpdateMethod, UpdateStatus};
    use std::sync::{Arc, Mutex};

    let (_tmp, mut model) = make_model("update-ui");
    let checked = Arc::new(Mutex::new(0usize));
    let checked_cb = Arc::clone(&checked);
    model.update_check = Some(Arc::new(move || {
        *checked_cb.lock().unwrap() += 1;
    }));
    let applied = Arc::new(Mutex::new(Vec::<String>::new()));
    let applied_cb = Arc::clone(&applied);
    model.update_apply = Some(Arc::new(move |info: UpdateInfo| {
        applied_cb.lock().unwrap().push(info.latest_version);
    }));
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let opened_cb = Arc::clone(&opened);
    model.open_url = Some(Arc::new(move |url: String| {
        opened_cb.lock().unwrap().push(url);
    }));

    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(model, view, (1280.0, 620.0), env);
    rt.frame(0.0);
    assert!(rt.find("update-available-pill").is_none());
    assert!(!rt.state.app.settings.auto_update);

    // Open Settings, verify changelog link + opt-in auto-update toggle, and trigger manual check.
    rt.click("settings-btn");
    rt.frame(1.0 / 60.0);
    rt.click("update-changelog-btn");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        *opened.lock().unwrap(),
        vec!["https://github.com/colabhoangbui2110/cliprune/releases"]
    );

    rt.click("auto-update-toggle");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.settings.auto_update);
    assert!(rt.state.app.store.load_settings().unwrap().auto_update);
    rt.click("auto-update-toggle");
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.app.settings.auto_update);
    assert!(!rt.state.app.store.load_settings().unwrap().auto_update);

    rt.click("update-check-btn");
    rt.frame(1.0 / 60.0);
    assert_eq!(*checked.lock().unwrap(), 1);
    assert_eq!(rt.state.app.update_status, UpdateStatus::Checking);
    assert!(rt.find("update-busy-pill").is_some());

    // Simulate update available -> badge shows in toolbar, changelog opens tag URL, and apply works.
    let info = UpdateInfo {
        current_version: "0.1.6".into(),
        latest_version: "0.1.7".into(),
        tag: "v0.1.7".into(),
        release_url: "https://github.com/colabhoangbui2110/cliprune/releases/tag/v0.1.7".into(),
        notes_summary: "Delta patch test".into(),
        method: UpdateMethod::DeltaPatch,
        download_size: 42_000,
        extension_changed: false,
        manifest: None,
        fallback_tarball_url: None,
        fallback_tarball_sha256: None,
    };
    rt.update(|s, _| {
        s.app.settings_open = false;
        s.app.update_status = UpdateStatus::Available(info);
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.find("update-available-pill").is_some());

    rt.click("update-available-pill");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app.settings_open);
    assert!(rt.find("update-apply-btn").is_some());

    rt.click("update-changelog-btn");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        opened.lock().unwrap().last().map(String::as_str),
        Some("https://github.com/colabhoangbui2110/cliprune/releases/tag/v0.1.7")
    );

    rt.click("update-apply-btn");
    rt.frame(1.0 / 60.0);
    assert_eq!(*applied.lock().unwrap(), vec!["0.1.7"]);
    assert!(matches!(
        rt.state.app.update_status,
        UpdateStatus::Applying { .. }
    ));
}
