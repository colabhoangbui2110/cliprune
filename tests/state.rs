use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use cliprune::classify::{ClipKind, sha256_hex};
use cliprune::state::{ActionKey, AppState, BLUR_GRACE_MS, BridgeStatus, UiEffect};
use cliprune::store::{DockEdge, LayoutKind, NewClip, QueryTab, SecretFilter, Store, TimeFilter};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cliprune-state-{prefix}-{}-{n}",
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

fn new_text(text: &str, ts: i64) -> NewClip {
    NewClip {
        hash: sha256_hex(text.as_bytes()),
        kind: ClipKind::Text,
        text_content: Some(text.to_string()),
        html_content: Some(format!("<p>{text}</p>")),
        image_bytes: None,
        image_width: None,
        image_height: None,
        source_app: Some("Editor".into()),
        source_app_id: None,
        preview_meta: String::new(),
        copied_at: ts,
    }
}

fn make_state(prefix: &str) -> (TempDir, AppState) {
    let tmp = TempDir::new(prefix);
    let store = Store::open(&tmp.0).unwrap();
    let state = AppState::new(store, BridgeStatus::GnomeExtension, false).unwrap();
    (tmp, state)
}

#[test]
fn layout_a_c_and_b_arrow_navigation_clamps_bounds() {
    let (_tmp, mut st) = make_state("nav");
    st.on_ingest(new_text("one", 1), 1).unwrap();
    st.on_ingest(new_text("two", 2), 2).unwrap();
    st.on_ingest(new_text("three", 3), 3).unwrap();

    // BottomStrip uses Left/Right
    st.set_layout(LayoutKind::BottomStrip);
    assert_eq!(st.selected_index, 0);
    st.handle_key(ActionKey::Left, 10);
    assert_eq!(st.selected_index, 0);
    st.handle_key(ActionKey::Right, 11);
    st.handle_key(ActionKey::Right, 12);
    st.handle_key(ActionKey::Right, 13);
    assert_eq!(st.selected_index, 2);

    // Spotlight uses Up/Down
    st.set_layout(LayoutKind::Spotlight);
    st.handle_key(ActionKey::Up, 14);
    assert_eq!(st.selected_index, 1);
    st.handle_key(ActionKey::Down, 15);
    assert_eq!(st.selected_index, 2);
}

#[test]
fn stack_tab_enter_and_shift_enter_always_pop_fifo_head_and_alt_pops_slot() {
    let (_tmp, mut st) = make_state("stack");
    st.on_ingest(new_text("first", 1), 1).unwrap();
    st.on_ingest(new_text("second", 2), 2).unwrap();
    st.on_ingest(new_text("third", 3), 3).unwrap();
    let first_id = st.clips.iter().find(|c| c.text_content.as_deref() == Some("first")).unwrap().id;
    let second_id = st.clips.iter().find(|c| c.text_content.as_deref() == Some("second")).unwrap().id;
    let third_id = st.clips.iter().find(|c| c.text_content.as_deref() == Some("third")).unwrap().id;
    st.store.stack_push(first_id).unwrap();
    st.store.stack_push(second_id).unwrap();
    st.store.stack_push(third_id).unwrap();
    st.set_tab(QueryTab::Stack);
    st.selected_index = 2; // Highlight "third", Enter MUST still pop "first".

    let fx = st.handle_key(ActionKey::Enter, 100);
    assert!(matches!(
        &fx[0],
        UiEffect::CopyAndHide { clip, plain_text: false, pop_stack_pos: Some(_), .. }
            if clip.text_content.as_deref() == Some("first")
    ));

    st.selected_index = 1;
    let fx2 = st.handle_key(ActionKey::ShiftEnter, 101);
    assert!(matches!(
        &fx2[0],
        UiEffect::CopyAndHide { clip, plain_text: true, pop_stack_pos: Some(_), .. }
            if clip.text_content.as_deref() == Some("second")
    ));

    // Alt+1 pops the remaining slot ("third")
    let fx3 = st.handle_key(ActionKey::QuickSlot(1), 102);
    assert!(matches!(
        &fx3[0],
        UiEffect::CopyAndHide { clip, plain_text: false, pop_stack_pos: Some(_), .. }
            if clip.text_content.as_deref() == Some("third")
    ));
}

#[test]
fn ctrl_s_pushes_selected_and_ctrl_shift_s_toggles_recording_auto_push() {
    let (_tmp, mut st) = make_state("stack-rec");
    st.on_ingest(new_text("manual", 1), 1).unwrap();
    st.handle_key(ActionKey::CtrlS, 10);
    assert_eq!(st.store.stack_list().unwrap().len(), 1);

    st.handle_key(ActionKey::CtrlShiftS, 11);
    assert!(st.stack_recording);
    st.on_ingest(new_text("auto-queued", 12), 12).unwrap();
    let list = st.store.stack_list().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].text_content.as_deref(), Some("auto-queued"));

    // Paused ignores ingest completely
    st.toggle_paused();
    assert!(!st.on_ingest(new_text("ignored", 13), 13).unwrap());
}

#[test]
fn shift_arrows_reorder_stack_and_delete_is_tab_aware() {
    let (_tmp, mut st) = make_state("del");
    st.on_ingest(new_text("alpha", 1), 1).unwrap();
    st.on_ingest(new_text("beta", 2), 2).unwrap();
    let alpha_id = st.clips.iter().find(|c| c.text_content.as_deref() == Some("alpha")).unwrap().id;
    let beta_id = st.clips.iter().find(|c| c.text_content.as_deref() == Some("beta")).unwrap().id;
    let board_id = st.pinboards[0].id;
    st.toggle_pin(alpha_id, board_id, 5).unwrap();
    st.store.stack_push(alpha_id).unwrap();
    st.store.stack_push(beta_id).unwrap();

    // Stack tab reorder & delete removes slot only
    st.set_tab(QueryTab::Stack);
    st.selected_index = 1;
    st.handle_key(ActionKey::ShiftLeft, 10);
    assert_eq!(st.clips[0].text_content.as_deref(), Some("beta"));
    st.selected_index = 0;
    st.handle_key(ActionKey::Delete, 11);
    assert_eq!(st.store.stack_list().unwrap().len(), 1);
    assert_eq!(st.store.counts().unwrap().0, 2); // Both clips still exist in History!

    // Pinboard tab delete only unpins
    st.set_tab(QueryTab::Pinboard(board_id));
    st.handle_key(ActionKey::Delete, 12);
    assert!(st.clips.is_empty());
    assert_eq!(st.store.counts().unwrap().0, 2);

    // History tab delete actually deletes the clip
    st.set_tab(QueryTab::History);
    st.handle_key(ActionKey::Delete, 13);
    assert_eq!(st.store.counts().unwrap().0, 1);
}

#[test]
fn space_toggles_quick_look_only_when_search_unfocused_or_empty_ctrl_space_always() {
    let (_tmp, mut st) = make_state("ql");
    st.set_layout(LayoutKind::FloatingDock);
    st.search = "abc".into();
    st.search_focused = true;

    st.handle_key(ActionKey::Space, 10);
    assert!(!st.quick_look);

    let fx = st.handle_key(ActionKey::CtrlSpace, 11);
    assert!(st.quick_look);
    assert!(fx.iter().any(|e| matches!(e, UiEffect::SyncPlacement { quick_look: true, .. })));

    st.search.clear();
    st.handle_key(ActionKey::Space, 12);
    assert!(!st.quick_look);
}

#[test]
fn esc_unwinds_pin_picker_then_settings_then_quick_look_then_search_then_hide() {
    let (_tmp, mut st) = make_state("esc");
    st.pin_picker_open = true;
    st.settings_open = true;
    st.quick_look = true;
    st.search = "query".into();

    let fx1 = st.handle_key(ActionKey::Escape, 1);
    assert!(!fx1.iter().any(|e| matches!(e, UiEffect::HidePanel)));
    assert!(!st.pin_picker_open && st.settings_open);

    let fx2 = st.handle_key(ActionKey::Escape, 2);
    assert!(!fx2.iter().any(|e| matches!(e, UiEffect::HidePanel)));
    assert!(!st.settings_open && st.quick_look);

    let _ = st.handle_key(ActionKey::Escape, 3);
    assert!(!st.quick_look && !st.search.is_empty());

    assert!(st.handle_key(ActionKey::Escape, 4).is_empty());
    assert!(st.search.is_empty());

    let fx = st.handle_key(ActionKey::Escape, 5);
    assert!(fx.iter().any(|e| matches!(e, UiEffect::HidePanel)));
}

#[test]
fn blur_respects_250ms_grace_and_open_modals() {
    let (_tmp, mut st) = make_state("blur");
    st.on_show(1000, None);
    // Spurious blur before gaining focus must not hide even after grace window
    assert!(st.handle_blur(1000 + BLUR_GRACE_MS + 500).is_empty());
    assert!(st.visible);

    st.on_focus_gained();
    assert!(st.handle_blur(1000 + BLUR_GRACE_MS - 1).is_empty());

    st.settings_open = true;
    assert!(st.handle_blur(1000 + BLUR_GRACE_MS + 500).is_empty());

    st.settings_open = false;
    st.pin_picker_open = true;
    assert!(st.handle_blur(1000 + BLUR_GRACE_MS + 500).is_empty());

    st.pin_picker_open = false;
    let fx = st.handle_blur(1000 + BLUR_GRACE_MS + 1);
    assert!(fx.iter().any(|e| matches!(e, UiEffect::HidePanel)));
}

#[test]
fn two_step_clear_history_preserves_pinboards() {
    let (_tmp, mut st) = make_state("clear");
    st.on_ingest(new_text("pinned", 1), 1).unwrap();
    st.on_ingest(new_text("temp", 2), 2).unwrap();
    let pinned_id = st.clips.iter().find(|c| c.text_content.as_deref() == Some("pinned")).unwrap().id;
    let board_id = st.pinboards[0].id;
    st.toggle_pin(pinned_id, board_id, 5).unwrap();

    st.clear_history_step(10);
    assert!(st.confirm_clear_history);
    assert_eq!(st.store.counts().unwrap().0, 2);

    st.clear_history_step(11);
    assert!(!st.confirm_clear_history);
    assert_eq!(st.store.counts().unwrap().0, 1);
}

#[test]
fn open_modal_blocks_background_shortcuts_and_focus_search_emits_effect() {
    let (_tmp, mut st) = make_state("modal-guard");
    st.on_ingest(new_text("keep-me", 1), 1).unwrap();
    st.on_ingest(new_text("keep-two", 2), 2).unwrap();

    // FocusSearch emits UiEffect::FocusSearch
    let fx = st.handle_key(ActionKey::FocusSearch, 10);
    assert!(st.search_focused);
    assert!(fx.iter().any(|e| matches!(e, UiEffect::FocusSearch)));

    // Open settings emits SyncPlacement with modal_open: true and blocks clip actions
    let fx_open = st.handle_key(ActionKey::OpenSettings, 11);
    assert!(st.settings_open);
    assert!(fx_open.iter().any(|e| matches!(e, UiEffect::SyncPlacement { modal_open: true, .. })));

    assert!(st.handle_key(ActionKey::Delete, 12).is_empty());
    assert!(st.handle_key(ActionKey::Enter, 13).is_empty());
    assert!(st.handle_key(ActionKey::CtrlS, 14).is_empty());
    assert!(st.handle_key(ActionKey::QuickSlot(1), 15).is_empty());
    assert!(st.handle_key(ActionKey::Right, 16).is_empty());
    assert_eq!(st.selected_index, 0);
    assert_eq!(st.store.counts().unwrap(), (2, 0, 0));

    // Closing settings emits modal_open: false
    let fx_close = st.handle_key(ActionKey::Escape, 17);
    assert!(!st.settings_open);
    assert!(fx_close.iter().any(|e| matches!(e, UiEffect::SyncPlacement { modal_open: false, .. })));
}

#[test]
fn rename_pinboard_updates_name_and_color() {
    let (_tmp, mut st) = make_state("rename-pb");
    let id = st.pinboards[0].id;
    st.rename_pinboard(id, "Rust Snippets", "#ec4899").unwrap();
    let updated = st.pinboards.iter().find(|p| p.id == id).unwrap();
    assert_eq!(updated.name, "Rust Snippets");
    assert_eq!(updated.color, "#ec4899");
}

#[test]
fn toggle_visibility_uses_serialized_state_and_generation_counter() {
    let (_tmp, mut st) = make_state("gen");
    assert!(!st.visible);
    assert_eq!(st.show_generation, 0);

    let fx1 = st.on_show(100, None);
    assert!(st.visible);
    let g1 = st.show_generation;
    assert_eq!(g1, 1);
    assert!(fx1.iter().any(|e| matches!(e, UiEffect::SyncPlacement { visible: true, .. })));

    let fx2 = st.on_hide();
    assert!(!st.visible);
    assert!(fx2.iter().any(|e| matches!(e, UiEffect::HidePanel)));

    // Re-opening bumps generation so a stale delayed hide from g1 cannot hide g2
    st.on_show(120, None);
    assert_eq!(st.show_generation, 2);
    assert!(!st.should_apply_delayed_hide(g1));
    assert!(!st.should_apply_delayed_hide(2));
    st.on_hide();
    assert!(!st.should_apply_delayed_hide(g1));
    assert!(st.should_apply_delayed_hide(2));
}

#[test]
fn close_settings_emits_sync_placement_modal_false() {
    let (_tmp, mut st) = make_state("close-settings");
    st.settings_open = true;
    st.confirm_clear_history = true;
    let fx = st.close_settings();
    assert!(!st.settings_open);
    assert!(!st.confirm_clear_history);
    assert!(fx.iter().any(|e| matches!(e, UiEffect::SyncPlacement { modal_open: false, .. })));
}

#[test]
fn clear_stack_and_pop_next_stack_work_and_keep_history() {
    let (_tmp, mut st) = make_state("clear-stack");
    st.on_ingest(new_text("one", 1), 1).unwrap();
    st.on_ingest(new_text("two", 2), 2).unwrap();
    let id1 = st.clips.iter().find(|c| c.text_content.as_deref() == Some("one")).unwrap().id;
    let id2 = st.clips.iter().find(|c| c.text_content.as_deref() == Some("two")).unwrap().id;
    st.store.stack_push(id1).unwrap();
    st.store.stack_push(id2).unwrap();
    st.set_tab(QueryTab::Stack);

    let fx = st.pop_next_stack(false, 100);
    assert!(matches!(
        &fx[0],
        UiEffect::CopyAndHide { clip, .. } if clip.id == id1
    ));
    assert_eq!(st.counts.2, 1);

    st.clear_stack(101);
    assert_eq!(st.counts.2, 0);
    assert_eq!(st.counts.0, 2); // History intact
}

#[test]
fn open_pin_picker_works_when_clips_empty() {
    let (_tmp, mut st) = make_state("pin-empty-open");
    assert!(st.clips.is_empty());
    let fx = st.open_pin_picker();
    assert!(st.pin_picker_open);
    assert!(fx.iter().any(|e| matches!(e, UiEffect::SyncPlacement { modal_open: true, .. })));
}

#[test]
fn vertical_floating_dock_uses_up_down_navigation_and_emits_dock_edge() {
    let (_tmp, mut st) = make_state("dock-edge");
    st.on_ingest(new_text("one", 1), 1).unwrap();
    st.on_ingest(new_text("two", 2), 2).unwrap();
    st.set_layout(LayoutKind::FloatingDock);
    let fx = st.set_dock_edge(DockEdge::Left);
    assert_eq!(st.settings.dock_edge, DockEdge::Left);
    assert!(fx.iter().any(|e| matches!(
        e,
        UiEffect::SyncPlacement { dock_edge: DockEdge::Left, .. }
    )));

    assert_eq!(st.selected_index, 0);
    st.handle_key(ActionKey::Right, 10);
    assert_eq!(st.selected_index, 0);
    st.handle_key(ActionKey::Down, 11);
    assert_eq!(st.selected_index, 1);
    st.handle_key(ActionKey::Up, 12);
    assert_eq!(st.selected_index, 0);
}

#[test]
fn multi_select_preserves_order_cycles_separator_merges_and_esc_clears() {
    let (_tmp, mut st) = make_state("multi");
    st.on_ingest(new_text("alpha", 1), 1).unwrap();
    st.on_ingest(new_text("beta", 2), 2).unwrap();
    st.on_ingest(
        NewClip {
            hash: sha256_hex(b"img-bytes"),
            kind: ClipKind::Image,
            text_content: None,
            html_content: None,
            image_bytes: Some(vec![0x89, 0x50, 0x4e, 0x47, 1, 2, 3, 4]),
            image_width: Some(10),
            image_height: Some(10),
            source_app: Some("Flameshot".into()),
            source_app_id: None,
            preview_meta: "10×10".into(),
            copied_at: 3,
        },
        3,
    )
    .unwrap();

    let id_img = st.clips.iter().find(|c| c.kind == ClipKind::Image).unwrap().id;
    let id_alpha = st.clips.iter().find(|c| c.text_content.as_deref() == Some("alpha")).unwrap().id;
    let id_beta = st.clips.iter().find(|c| c.text_content.as_deref() == Some("beta")).unwrap().id;

    // Images cannot be merged into text.
    st.toggle_multi_select(id_img, 10);
    assert!(st.selected_clip_ids.is_empty());
    assert!(st.toast.is_some());

    // Selection order is preserved (beta first, then alpha).
    st.toggle_multi_select(id_beta, 11);
    st.toggle_multi_select(id_alpha, 12);
    assert_eq!(st.multi_select_order(id_beta), Some(1));
    assert_eq!(st.multi_select_order(id_alpha), Some(2));

    // Escape clears selection before hiding.
    let fx_esc = st.handle_key(ActionKey::Escape, 13);
    assert!(fx_esc.is_empty());
    assert!(st.selected_clip_ids.is_empty());

    // Re-select, cycle separator to Comma, merge via Enter.
    st.toggle_multi_select(id_beta, 14);
    st.toggle_multi_select(id_alpha, 15);
    st.cycle_merge_separator(); // BlankLine
    st.cycle_merge_separator(); // Comma
    let fx = st.handle_key(ActionKey::Enter, 16);
    assert!(matches!(
        &fx[0],
        UiEffect::CopyMergedAndHide { text, .. } if text == "beta, alpha"
    ));
    assert!(st.selected_clip_ids.is_empty());
}

#[test]
fn auto_mask_and_reveal_reset_on_hide() {
    let (_tmp, mut st) = make_state("mask-reveal");
    assert!(st.settings.auto_mask);
    st.toggle_reveal(42);
    assert!(st.is_revealed(42));
    st.on_hide();
    assert!(!st.is_revealed(42));
    st.set_auto_mask(false);
    assert!(!st.settings.auto_mask);
}

#[test]
fn filter_panel_modal_shortcuts_escape_and_clear_filters() {
    let (_tmp, mut st) = make_state("filter-panel");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;

    st.on_ingest(
        NewClip {
            hash: sha256_hex(b"sk-proj-secret1234567890abcdef"),
            kind: ClipKind::Text,
            text_content: Some("OPENAI_API_KEY=sk-proj-secret1234567890abcdef".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("Terminal".into()),
            source_app_id: None,
            preview_meta: String::new(),
            copied_at: now_ms - 60_000,
        },
        now_ms,
    )
    .unwrap();
    st.on_ingest(new_text("old-item", now_ms - 3 * 86_400_000), now_ms)
        .unwrap();
    let old_id = st
        .clips
        .iter()
        .find(|c| c.text_content.as_deref() == Some("old-item"))
        .unwrap()
        .id;
    let board_id = st.pinboards[0].id;
    st.toggle_pin(old_id, board_id, now_ms).unwrap();

    // Open filter panel via shortcut -> modal_open: true and blocks background keys.
    st.on_show(now_ms, None);
    st.on_focus_gained();
    let fx_open = st.handle_key(ActionKey::ToggleFilterPanel, now_ms + 300);
    assert!(st.filter_panel_open);
    assert!(fx_open.iter().any(|e| matches!(
        e,
        UiEffect::SyncPlacement {
            modal_open: true,
            ..
        }
    )));
    assert!(st.handle_key(ActionKey::Delete, now_ms + 301).is_empty());
    assert!(st.handle_key(ActionKey::Enter, now_ms + 302).is_empty());
    assert!(st.handle_blur(now_ms + BLUR_GRACE_MS + 500).is_empty());
    assert_eq!(st.store.counts().unwrap().0, 2);

    // Escape closes filter panel before hiding.
    let fx_esc = st.handle_key(ActionKey::Escape, now_ms + 303);
    assert!(!st.filter_panel_open);
    assert!(fx_esc.iter().any(|e| matches!(
        e,
        UiEffect::SyncPlacement {
            modal_open: false,
            ..
        }
    )));

    // Secret, source, tag, pinned-only, and time filters work & count properly.
    st.toggle_secret_only();
    assert_eq!(st.secret_filter, SecretFilter::OnlySecret);
    assert_eq!(st.clips.len(), 1);
    assert_eq!(st.advanced_filter_count(), 1);

    st.set_source_filter(Some("Terminal".into()));
    assert_eq!(st.clips.len(), 1);
    assert_eq!(st.advanced_filter_count(), 2);

    st.set_secret_filter(SecretFilter::All);
    st.set_source_filter(None);
    st.set_tag_filter(Some(board_id));
    assert_eq!(st.clips.len(), 1);
    assert_eq!(st.clips[0].id, old_id);

    st.toggle_pinned_only();
    assert!(st.pinned_only);
    assert_eq!(st.clips.len(), 1);

    st.set_time_filter(TimeFilter::Today);
    assert_eq!(st.clips.len(), 0);
    assert!(st.has_active_filters());
    assert_eq!(st.advanced_filter_count(), 3);

    st.clear_filters();
    assert!(!st.has_active_filters());
    assert_eq!(st.advanced_filter_count(), 0);
    assert_eq!(st.clips.len(), 2);
}

#[test]
fn auto_paste_suppresses_toggle_within_window_and_allows_after() {
    use cliprune::state::AUTO_PASTE_TOGGLE_SUPPRESS_MS;

    let (_tmp, mut st) = make_state("paste-suppress");
    st.visible = false;
    assert!(!st.should_suppress_toggle(1000));

    st.mark_auto_paste(1000);
    assert!(st.should_suppress_toggle(1000));
    assert!(st.should_suppress_toggle(1000 + AUTO_PASTE_TOGGLE_SUPPRESS_MS - 1));
    assert!(!st.should_suppress_toggle(1000 + AUTO_PASTE_TOGGLE_SUPPRESS_MS));

    // When already visible, Toggle must still be allowed to hide immediately.
    st.visible = true;
    assert!(!st.should_suppress_toggle(1100));
}

#[test]
fn toggle_clip_secret_updates_filter_clears_reveal_and_sets_toast() {
    let (_tmp, mut st) = make_state("toggle-secret");
    st.on_ingest(new_text("my-passphrase-clip", 100), 100)
        .unwrap();
    let id = st.clips[0].id;
    assert!(!st.clips[0].is_secret());

    // Simulate revealed state, then mark as Secret -> reveal cleared and filter matches.
    st.toggle_reveal(id);
    assert!(st.is_revealed(id));

    st.toggle_clip_secret(id, 200);
    assert!(!st.is_revealed(id));
    assert!(st.clips[0].is_secret());
    assert_eq!(st.clips[0].secret_override, Some(true));
    assert_eq!(
        st.toast.as_ref().map(|(m, _)| m.as_str()),
        Some("Đã đánh dấu Secret")
    );

    st.toggle_secret_only();
    assert_eq!(st.clips.len(), 1);
    assert_eq!(st.clips[0].id, id);

    // Toggle off -> removed from OnlySecret filter immediately.
    st.toggle_clip_secret(id, 300);
    assert!(st.clips.is_empty());
    assert_eq!(
        st.toast.as_ref().map(|(m, _)| m.as_str()),
        Some("Đã bỏ đánh dấu Secret")
    );
}

#[test]
fn ctrl_f_toggles_search_focus_preserving_query_and_esc_unfocuses_empty_search() {
    let (_tmp, mut st) = make_state("ctrl-f-toggle");
    st.on_ingest(new_text("alpha", 1), 1).unwrap();
    st.on_ingest(new_text("beta", 2), 2).unwrap();
    st.on_show(10, None);

    // 1st Ctrl+F focuses search.
    let fx1 = st.handle_key(ActionKey::ToggleSearchFocus, 11);
    assert!(st.search_focused);
    assert_eq!(fx1, vec![UiEffect::FocusSearch]);

    // Typing filters clips; 2nd Ctrl+F unfocuses to root while preserving query.
    st.set_search("alpha".into());
    assert_eq!(st.clips.len(), 1);
    let fx2 = st.handle_key(ActionKey::ToggleSearchFocus, 12);
    assert!(!st.search_focused);
    assert_eq!(st.search, "alpha");
    assert_eq!(st.clips.len(), 1);
    assert_eq!(fx2, vec![UiEffect::FocusRoot]);

    // Focused non-empty search: Esc clears search AND restores focus to root.
    st.search_focused = true;
    let fx3 = st.handle_key(ActionKey::Escape, 13);
    assert!(!st.search_focused);
    assert!(st.search.is_empty());
    assert_eq!(fx3, vec![UiEffect::FocusRoot]);

    // Focused empty search: 1st Esc only unfocuses, 2nd Esc hides ClipRune.
    st.search_focused = true;
    let fx4 = st.handle_key(ActionKey::Escape, 14);
    assert!(!st.search_focused);
    assert!(st.visible);
    assert_eq!(fx4, vec![UiEffect::FocusRoot]);

    let fx5 = st.handle_key(ActionKey::Escape, 15);
    assert!(!st.visible);
    assert!(fx5.iter().any(|e| matches!(e, UiEffect::HidePanel)));
}

#[test]
fn delete_and_fast_nav_are_guarded_while_search_focused() {
    let (_tmp, mut st) = make_state("search-guard-nav");
    for i in 0..10 {
        st.on_ingest(new_text(&format!("item-{i}"), i + 1), i + 1)
            .unwrap();
    }
    st.selected_index = 2;
    st.search_focused = true;

    st.handle_key(ActionKey::Delete, 50);
    st.handle_key(ActionKey::Home, 51);
    st.handle_key(ActionKey::End, 52);
    st.handle_key(ActionKey::PageUp, 53);
    st.handle_key(ActionKey::PageDown, 54);
    assert_eq!(st.clips.len(), 10);
    assert_eq!(st.selected_index, 2);

    // Once unfocused, fast navigation and delete work.
    st.search_focused = false;
    st.handle_key(ActionKey::End, 60);
    assert_eq!(st.selected_index, 9);
    st.handle_key(ActionKey::PageUp, 61);
    assert_eq!(st.selected_index, 4);
    st.handle_key(ActionKey::PageDown, 62);
    assert_eq!(st.selected_index, 9);
    st.handle_key(ActionKey::Home, 63);
    assert_eq!(st.selected_index, 0);
    st.handle_key(ActionKey::Delete, 64);
    assert_eq!(st.clips.len(), 9);
}

#[test]
fn shortcut_toggles_secret_secret_filter_pause_and_jump_tab() {
    let (_tmp, mut st) = make_state("shortcut-toggles");
    st.on_ingest(new_text("regular-note", 10), 10).unwrap();
    let first_pb = st.pinboards[0].id;

    // Ctrl+H toggles secret flag on selected clip.
    assert!(!st.clips[0].is_secret());
    st.handle_key(ActionKey::ToggleSecret, 20);
    assert!(st.clips[0].is_secret());
    assert_eq!(
        st.toast.as_ref().map(|(m, _)| m.as_str()),
        Some("Đã đánh dấu Secret")
    );

    // Ctrl+Shift+L toggles OnlySecret filter.
    st.on_ingest(new_text("public-note", 21), 21).unwrap();
    assert_eq!(st.clips.len(), 2);
    st.handle_key(ActionKey::ToggleSecretFilter, 22);
    assert_eq!(st.clips.len(), 1);
    assert_eq!(st.toast.as_ref().map(|(m, _)| m.as_str()), Some("Đang lọc: Chỉ Secret"));
    st.handle_key(ActionKey::ToggleSecretFilter, 23);
    assert_eq!(st.clips.len(), 2);
    assert_eq!(st.toast.as_ref().map(|(m, _)| m.as_str()), Some("Đã tắt lọc Secret"));

    // Ctrl+Shift+P toggles pause and emits NotifyPaused.
    let fx_pause = st.handle_key(ActionKey::TogglePause, 24);
    assert!(st.settings.paused);
    assert_eq!(fx_pause, vec![UiEffect::NotifyPaused(true)]);
    assert_eq!(
        st.toast.as_ref().map(|(m, _)| m.as_str()),
        Some("Đã tạm dừng lưu clipboard")
    );
    let fx_resume = st.handle_key(ActionKey::TogglePause, 25);
    assert!(!st.settings.paused);
    assert_eq!(fx_resume, vec![UiEffect::NotifyPaused(false)]);

    // Ctrl+1..9 jump tabs and unfocus search if needed.
    st.search_focused = true;
    let fx_pb = st.handle_key(ActionKey::JumpTab(2), 26);
    assert_eq!(st.tab, QueryTab::Pinboard(first_pb));
    assert!(!st.search_focused);
    assert_eq!(fx_pb, vec![UiEffect::FocusRoot]);

    st.handle_key(ActionKey::JumpTab(9), 27);
    assert_eq!(st.tab, QueryTab::Stack);
    st.handle_key(ActionKey::JumpTab(8), 28); // out-of-range slot is a no-op
    assert_eq!(st.tab, QueryTab::Stack);
    st.handle_key(ActionKey::JumpTab(1), 29);
    assert_eq!(st.tab, QueryTab::History);

    // UnfocusSearch emits FocusRoot only when focused.
    assert!(st.handle_key(ActionKey::UnfocusSearch, 30).is_empty());
    st.search_focused = true;
    assert_eq!(
        st.handle_key(ActionKey::UnfocusSearch, 31),
        vec![UiEffect::FocusRoot]
    );
    assert!(!st.search_focused);
}
