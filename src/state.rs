use std::collections::HashSet;

use crate::classify::{ClipKind, sha256_hex};
use crate::store::{
    AutoPasteMode, Clip, ClipQuery, DockEdge, LayoutKind, NewClip, Pinboard, QueryTab,
    SecretFilter, Settings, Store, StoreError, ThemeMode, TimeFilter,
};
use crate::updater::UpdateStatus;

pub const BLUR_GRACE_MS: i64 = 250;
pub const AUTO_PASTE_TOGGLE_SUPPRESS_MS: i64 = 800;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeStatus {
    GnomeExtension,
    DataControl,
    Unavailable,
}

impl BridgeStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::GnomeExtension => "GNOME Extension connected",
            Self::DataControl => "Wayland data-control active",
            Self::Unavailable => "Not connected — run scripts/install-gnome-ext.sh",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergeSeparator {
    #[default]
    Newline,
    BlankLine,
    Comma,
    Space,
}

impl MergeSeparator {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Newline => "\n",
            Self::BlankLine => "\n\n",
            Self::Comma => ", ",
            Self::Space => " ",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Newline => "Xuống dòng",
            Self::BlankLine => "Dòng trống",
            Self::Comma => "Dấu phẩy",
            Self::Space => "Khoảng trắng",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            Self::Newline => Self::BlankLine,
            Self::BlankLine => Self::Comma,
            Self::Comma => Self::Space,
            Self::Space => Self::Newline,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEffect {
    CopyAndHide {
        clip: Clip,
        plain_text: bool,
        pop_stack_pos: Option<i64>,
        show_generation: u64,
    },
    CopyMergedAndHide {
        text: String,
        hash: String,
        show_generation: u64,
    },
    CopyText(String),
    FocusSearch,
    FocusRoot,
    HidePanel,
    SyncPlacement {
        layout: LayoutKind,
        dock_edge: DockEdge,
        quick_look: bool,
        modal_open: bool,
        visible: bool,
    },
    NotifyPaused(bool),
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKey {
    Left,
    Right,
    Up,
    Down,
    Enter,
    ShiftEnter,
    QuickSlot(usize),
    Space,
    CtrlSpace,
    Tab,
    ShiftTab,
    JumpTab(usize),
    Home,
    End,
    PageUp,
    PageDown,
    FocusSearch,
    ToggleSearchFocus,
    UnfocusSearch,
    CtrlP,
    CtrlS,
    CtrlShiftS,
    ToggleSecret,
    ToggleSecretFilter,
    TogglePause,
    ToggleMultiSelect,
    ToggleFilterPanel,
    OpenSettings,
    Delete,
    Escape,
    ShiftLeft,
    ShiftRight,
    ShiftUp,
    ShiftDown,
}

pub struct AppState {
    pub store: Store,
    pub settings: Settings,
    pub tab: QueryTab,
    pub type_filter: Option<ClipKind>,
    pub source_filter: Option<String>,
    pub tag_filter: Option<i64>,
    pub pinned_only: bool,
    pub secret_filter: SecretFilter,
    pub time_filter: TimeFilter,
    pub search: String,
    pub search_focused: bool,
    pub clips: Vec<Clip>,
    pub pinboards: Vec<Pinboard>,
    pub available_sources: Vec<String>,
    pub selected_index: usize,
    pub quick_look: bool,
    pub settings_open: bool,
    pub pin_picker_open: bool,
    pub filter_panel_open: bool,
    pub confirm_clear_history: bool,
    pub stack_recording: bool,
    pub selected_clip_ids: Vec<i64>,
    pub revealed_clip_ids: HashSet<i64>,
    pub merge_separator: MergeSeparator,
    pub new_pinboard_draft: String,
    pub bridge_status: BridgeStatus,
    pub ext_can_paste: bool,
    pub ydotool_ok: bool,
    pub last_shown_at_ms: i64,
    pub suppress_toggle_until_ms: i64,
    pub show_generation: u64,
    pub has_focused: bool,
    pub visible: bool,
    pub toast: Option<(String, i64)>,
    pub counts: (usize, usize, usize),
    pub update_status: UpdateStatus,
}

impl AppState {
    pub fn new(
        store: Store,
        bridge_status: BridgeStatus,
        ydotool_ok: bool,
    ) -> Result<Self, StoreError> {
        let settings = store.load_settings()?;
        let mut st = Self {
            store,
            settings,
            tab: QueryTab::History,
            type_filter: None,
            source_filter: None,
            tag_filter: None,
            pinned_only: false,
            secret_filter: SecretFilter::All,
            time_filter: TimeFilter::All,
            search: String::new(),
            search_focused: false,
            clips: Vec::new(),
            pinboards: Vec::new(),
            available_sources: Vec::new(),
            selected_index: 0,
            quick_look: false,
            settings_open: false,
            pin_picker_open: false,
            filter_panel_open: false,
            confirm_clear_history: false,
            stack_recording: false,
            selected_clip_ids: Vec::new(),
            revealed_clip_ids: HashSet::new(),
            merge_separator: MergeSeparator::default(),
            new_pinboard_draft: String::new(),
            bridge_status,
            ext_can_paste: false,
            ydotool_ok,
            last_shown_at_ms: 0,
            suppress_toggle_until_ms: 0,
            show_generation: 0,
            has_focused: false,
            visible: false,
            toast: None,
            counts: (0, 0, 0),
            update_status: UpdateStatus::Idle,
        };
        st.refresh()?;
        Ok(st)
    }

    pub fn refresh(&mut self) -> Result<(), StoreError> {
        self.pinboards = self.store.list_pinboards()?;
        if let QueryTab::Pinboard(id) = self.tab
            && !self.pinboards.iter().any(|p| p.id == id)
        {
            self.tab = QueryTab::History;
        }
        if let Some(tid) = self.tag_filter
            && !self.pinboards.iter().any(|p| p.id == tid)
        {
            self.tag_filter = None;
        }
        self.available_sources = self.store.list_source_apps()?;
        let since_ms = self.time_filter.duration_ms().map(|dur| {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            now_ms.saturating_sub(dur)
        });
        self.clips = self.store.list_clips(&ClipQuery {
            tab: self.tab.clone(),
            kind: self.type_filter,
            source_app: self.source_filter.clone(),
            pinboard_id: self.tag_filter,
            pinned_only: self.pinned_only,
            secret: self.secret_filter,
            since_ms,
            search: self.search.clone(),
        })?;
        self.counts = self.store.counts()?;
        if self.clips.is_empty() {
            self.selected_index = 0;
        } else if self.selected_index >= self.clips.len() {
            self.selected_index = self.clips.len() - 1;
        }
        Ok(())
    }

    pub fn active_pinboard_name(&self) -> Option<&str> {
        match self.tab {
            QueryTab::Pinboard(id) => self
                .pinboards
                .iter()
                .find(|pb| pb.id == id)
                .map(|pb| pb.name.as_str()),
            _ => None,
        }
    }

    pub fn has_open_modal(&self) -> bool {
        self.settings_open || self.pin_picker_open || self.filter_panel_open
    }

    pub fn advanced_filter_count(&self) -> usize {
        usize::from(self.source_filter.is_some())
            + usize::from(self.tag_filter.is_some())
            + usize::from(self.pinned_only)
            + usize::from(self.secret_filter != SecretFilter::All)
            + usize::from(self.time_filter != TimeFilter::All)
    }

    pub fn has_active_filters(&self) -> bool {
        !self.search.is_empty() || self.type_filter.is_some() || self.advanced_filter_count() > 0
    }

    pub fn clear_filters(&mut self) {
        self.search.clear();
        self.type_filter = None;
        self.source_filter = None;
        self.tag_filter = None;
        self.pinned_only = false;
        self.secret_filter = SecretFilter::All;
        self.time_filter = TimeFilter::All;
        self.selected_index = 0;
        let _ = self.refresh();
    }

    pub fn set_source_filter(&mut self, source: Option<String>) {
        self.source_filter = source;
        self.selected_index = 0;
        let _ = self.refresh();
    }

    pub fn set_tag_filter(&mut self, pinboard_id: Option<i64>) {
        self.tag_filter = pinboard_id;
        self.selected_index = 0;
        let _ = self.refresh();
    }

    pub fn toggle_pinned_only(&mut self) {
        self.pinned_only = !self.pinned_only;
        self.selected_index = 0;
        let _ = self.refresh();
    }

    pub fn set_secret_filter(&mut self, secret: SecretFilter) {
        self.secret_filter = secret;
        self.selected_index = 0;
        let _ = self.refresh();
    }

    pub fn toggle_secret_only(&mut self) {
        self.secret_filter = if self.secret_filter == SecretFilter::OnlySecret {
            SecretFilter::All
        } else {
            SecretFilter::OnlySecret
        };
        self.selected_index = 0;
        let _ = self.refresh();
    }

    pub fn set_time_filter(&mut self, time: TimeFilter) {
        self.time_filter = time;
        self.selected_index = 0;
        let _ = self.refresh();
    }

    pub fn toggle_filter_panel(&mut self) -> Vec<UiEffect> {
        self.filter_panel_open = !self.filter_panel_open;
        self.search_focused = false;
        if self.filter_panel_open {
            self.settings_open = false;
            self.pin_picker_open = false;
            self.confirm_clear_history = false;
            vec![self.placement_effect()]
        } else {
            vec![UiEffect::FocusRoot, self.placement_effect()]
        }
    }

    pub fn close_filter_panel(&mut self) -> Vec<UiEffect> {
        self.filter_panel_open = false;
        self.search_focused = false;
        vec![UiEffect::FocusRoot, self.placement_effect()]
    }

    pub fn close_settings(&mut self) -> Vec<UiEffect> {
        self.settings_open = false;
        self.confirm_clear_history = false;
        self.search_focused = false;
        vec![UiEffect::FocusRoot, self.placement_effect()]
    }

    pub fn open_pin_picker(&mut self) -> Vec<UiEffect> {
        self.pin_picker_open = true;
        self.settings_open = false;
        self.filter_panel_open = false;
        self.confirm_clear_history = false;
        self.search_focused = false;
        vec![self.placement_effect()]
    }

    pub fn clear_stack(&mut self, now_ms: i64) {
        if self.store.stack_clear().is_ok() {
            let _ = self.refresh();
            self.set_toast("Đã xóa toàn bộ Paste Stack", now_ms);
        }
    }

    pub fn pop_next_stack(&mut self, plain_text: bool, now_ms: i64) -> Vec<UiEffect> {
        if let Ok(Some(head)) = self.store.stack_pop_head() {
            let pos = head.stack_position;
            let _ = self.refresh();
            self.visible = false;
            self.quick_look = false;
            self.search_focused = false;
            return vec![UiEffect::CopyAndHide {
                clip: head,
                plain_text,
                pop_stack_pos: pos,
                show_generation: self.show_generation,
            }];
        }
        self.set_toast("Paste Stack đang trống", now_ms);
        Vec::new()
    }

    pub fn reorder_stack_at(&mut self, index: usize, delta: i32) {
        if self.tab != QueryTab::Stack || self.clips.is_empty() {
            return;
        }
        self.selected_index = index.min(self.clips.len() - 1);
        self.reorder_selected_stack(delta);
    }

    pub fn is_revealed(&self, clip_id: i64) -> bool {
        self.revealed_clip_ids.contains(&clip_id)
    }

    pub fn toggle_reveal(&mut self, clip_id: i64) {
        if !self.revealed_clip_ids.remove(&clip_id) {
            self.revealed_clip_ids.insert(clip_id);
        }
    }

    pub fn toggle_clip_secret(&mut self, clip_id: i64, now_ms: i64) {
        let clip_opt = self
            .clips
            .iter()
            .find(|c| c.id == clip_id)
            .cloned()
            .or_else(|| self.store.get_clip(clip_id).ok().flatten());
        let Some(clip) = clip_opt else {
            return;
        };
        if clip.kind == ClipKind::Image || clip.text_content.is_none() {
            return;
        }
        let next = !clip.is_secret();
        if self.store.set_clip_secret(clip_id, Some(next)).is_ok() {
            if next {
                self.revealed_clip_ids.remove(&clip_id);
            }
            let _ = self.refresh();
            self.set_toast(
                if next {
                    "Đã đánh dấu Secret"
                } else {
                    "Đã bỏ đánh dấu Secret"
                },
                now_ms,
            );
        }
    }

    pub fn set_auto_mask(&mut self, enabled: bool) {
        self.settings.auto_mask = enabled;
        self.revealed_clip_ids.clear();
        let _ = self.store.save_settings(&self.settings);
    }

    pub fn set_auto_update(&mut self, enabled: bool) {
        self.settings.auto_update = enabled;
        let _ = self.store.save_settings(&self.settings);
    }

    pub fn toggle_multi_select(&mut self, clip_id: i64, now_ms: i64) {
        if let Some(pos) = self.selected_clip_ids.iter().position(|&id| id == clip_id) {
            self.selected_clip_ids.remove(pos);
            return;
        }
        let clip_opt = self
            .clips
            .iter()
            .find(|c| c.id == clip_id)
            .cloned()
            .or_else(|| self.store.get_clip(clip_id).ok().flatten());
        let Some(clip) = clip_opt else {
            return;
        };
        if clip.kind == ClipKind::Image
            || clip
                .text_content
                .as_deref()
                .is_none_or(|t| t.is_empty())
        {
            self.set_toast("Chỉ gộp được thẻ văn bản/code/link/file", now_ms);
            return;
        }
        self.selected_clip_ids.push(clip_id);
    }

    pub fn toggle_multi_select_at(&mut self, index: usize, now_ms: i64) {
        if let Some(id) = self.clips.get(index).map(|c| c.id) {
            self.toggle_multi_select(id, now_ms);
        }
    }

    pub fn multi_select_order(&self, clip_id: i64) -> Option<usize> {
        self.selected_clip_ids
            .iter()
            .position(|&id| id == clip_id)
            .map(|p| p + 1)
    }

    pub fn clear_multi_select(&mut self) {
        self.selected_clip_ids.clear();
    }

    pub fn cycle_merge_separator(&mut self) {
        self.merge_separator = self.merge_separator.next();
    }

    pub fn copy_multi_selected(&mut self, now_ms: i64) -> Vec<UiEffect> {
        let mut parts = Vec::with_capacity(self.selected_clip_ids.len());
        for &id in &self.selected_clip_ids {
            if let Ok(Some(clip)) = self.store.get_clip(id)
                && clip.kind != ClipKind::Image
                && let Some(text) = clip.text_content
                && !text.is_empty()
            {
                parts.push(text);
            }
        }
        self.selected_clip_ids.clear();
        if parts.is_empty() {
            return Vec::new();
        }
        let count = parts.len();
        let merged = parts.join(self.merge_separator.as_str());
        let hash = sha256_hex(merged.as_bytes());
        self.visible = false;
        self.quick_look = false;
        self.search_focused = false;
        self.set_toast(format!("Đã copy gộp {count} thẻ"), now_ms);
        vec![UiEffect::CopyMergedAndHide {
            text: merged,
            hash,
            show_generation: self.show_generation,
        }]
    }

    pub fn delete_clip_at(&mut self, index: usize, now_ms: i64) {
        if index >= self.clips.len() {
            return;
        }
        self.selected_index = index;
        self.delete_selected(now_ms);
    }

    pub fn selected_clip(&self) -> Option<&Clip> {
        self.clips.get(self.selected_index)
    }

    pub fn set_tab(&mut self, tab: QueryTab) {
        self.tab = tab;
        self.selected_index = 0;
        self.pin_picker_open = false;
        self.search_focused = false;
        let _ = self.refresh();
    }

    pub fn set_type_filter(&mut self, kind: Option<ClipKind>) {
        self.type_filter = kind;
        self.selected_index = 0;
        let _ = self.refresh();
    }

    pub fn set_search(&mut self, query: String) {
        self.search = query;
        self.selected_index = 0;
        let _ = self.refresh();
    }

    pub fn set_toast(&mut self, msg: impl Into<String>, now_ms: i64) {
        self.toast = Some((msg.into(), now_ms + 2600));
    }

    fn placement_effect(&self) -> UiEffect {
        UiEffect::SyncPlacement {
            layout: self.settings.layout,
            dock_edge: self.settings.dock_edge,
            quick_look: self.quick_look,
            modal_open: self.has_open_modal(),
            visible: self.visible,
        }
    }

    pub fn uses_vertical_nav(&self) -> bool {
        self.settings.layout == LayoutKind::Spotlight
            || (self.settings.layout == LayoutKind::FloatingDock
                && self.settings.dock_edge.is_vertical())
    }

    pub fn should_apply_delayed_hide(&self, generation: u64) -> bool {
        !self.visible && self.show_generation == generation
    }

    pub fn mark_auto_paste(&mut self, now_ms: i64) {
        self.suppress_toggle_until_ms = now_ms + AUTO_PASTE_TOGGLE_SUPPRESS_MS;
    }

    pub fn should_suppress_toggle(&self, now_ms: i64) -> bool {
        !self.visible && now_ms < self.suppress_toggle_until_ms
    }

    pub fn on_show(&mut self, now_ms: i64, tab: Option<QueryTab>) -> Vec<UiEffect> {
        self.visible = true;
        self.has_focused = false;
        self.show_generation = self.show_generation.wrapping_add(1);
        self.last_shown_at_ms = now_ms;
        self.selected_index = 0;
        self.search_focused = false;
        self.pin_picker_open = false;
        self.filter_panel_open = false;
        self.confirm_clear_history = false;
        if let Some(t) = tab {
            self.tab = t;
        }
        let _ = self.refresh();
        vec![self.placement_effect()]
    }

    pub fn on_focus_gained(&mut self) {
        self.has_focused = true;
    }

    pub fn on_hide(&mut self) -> Vec<UiEffect> {
        self.visible = false;
        self.has_focused = false;
        self.settings_open = false;
        self.pin_picker_open = false;
        self.filter_panel_open = false;
        self.confirm_clear_history = false;
        self.quick_look = false;
        self.search_focused = false;
        self.selected_clip_ids.clear();
        self.revealed_clip_ids.clear();
        vec![self.placement_effect(), UiEffect::HidePanel]
    }

    fn cycle_tab(&mut self, forward: bool) {
        let mut order = Vec::with_capacity(self.pinboards.len() + 2);
        order.push(QueryTab::History);
        for pb in &self.pinboards {
            order.push(QueryTab::Pinboard(pb.id));
        }
        order.push(QueryTab::Stack);

        let cur = order.iter().position(|t| *t == self.tab).unwrap_or(0);
        let next = if forward {
            (cur + 1) % order.len()
        } else {
            (cur + order.len() - 1) % order.len()
        };
        self.set_tab(order[next].clone());
    }

    fn move_selection(&mut self, delta: isize) {
        if self.clips.is_empty() {
            self.selected_index = 0;
            return;
        }
        let max = self.clips.len() as isize - 1;
        let next = (self.selected_index as isize + delta).clamp(0, max);
        self.selected_index = next as usize;
    }

    pub fn handle_key(&mut self, key: ActionKey, now_ms: i64) -> Vec<UiEffect> {
        // When a modal is open, only allow Escape and that modal's own toggle chord.
        if self.pin_picker_open && !matches!(key, ActionKey::Escape | ActionKey::CtrlP) {
            return Vec::new();
        }
        if self.settings_open && !matches!(key, ActionKey::Escape | ActionKey::OpenSettings) {
            return Vec::new();
        }
        if self.filter_panel_open && !matches!(key, ActionKey::Escape | ActionKey::ToggleFilterPanel)
        {
            return Vec::new();
        }

        match key {
            ActionKey::Left => {
                if !self.uses_vertical_nav() {
                    self.move_selection(-1);
                }
                Vec::new()
            }
            ActionKey::Right => {
                if !self.uses_vertical_nav() {
                    self.move_selection(1);
                }
                Vec::new()
            }
            ActionKey::Up => {
                if self.uses_vertical_nav() {
                    self.move_selection(-1);
                }
                Vec::new()
            }
            ActionKey::Down => {
                if self.uses_vertical_nav() {
                    self.move_selection(1);
                }
                Vec::new()
            }
            ActionKey::Enter => self.activate_primary(false, now_ms),
            ActionKey::ShiftEnter => self.activate_primary(true, now_ms),
            ActionKey::QuickSlot(slot) => {
                if (1..=9).contains(&slot) {
                    self.copy_clip_at(slot - 1, false, now_ms)
                } else {
                    Vec::new()
                }
            }
            ActionKey::Space => {
                if !self.search_focused || self.search.trim().is_empty() {
                    self.quick_look = !self.quick_look;
                    return vec![self.placement_effect()];
                }
                Vec::new()
            }
            ActionKey::CtrlSpace => {
                self.quick_look = !self.quick_look;
                vec![self.placement_effect()]
            }
            ActionKey::Tab => {
                let was_focused = self.search_focused;
                self.cycle_tab(true);
                if was_focused {
                    vec![UiEffect::FocusRoot]
                } else {
                    Vec::new()
                }
            }
            ActionKey::ShiftTab => {
                let was_focused = self.search_focused;
                self.cycle_tab(false);
                if was_focused {
                    vec![UiEffect::FocusRoot]
                } else {
                    Vec::new()
                }
            }
            ActionKey::JumpTab(slot) => {
                let target = match slot {
                    1 => Some(QueryTab::History),
                    2..=8 => self
                        .pinboards
                        .get(slot - 2)
                        .map(|pb| QueryTab::Pinboard(pb.id)),
                    9 => Some(QueryTab::Stack),
                    _ => None,
                };
                if let Some(tab) = target {
                    let was_focused = self.search_focused;
                    self.set_tab(tab);
                    if was_focused {
                        return vec![UiEffect::FocusRoot];
                    }
                }
                Vec::new()
            }
            ActionKey::Home => {
                if !self.search_focused {
                    self.selected_index = 0;
                }
                Vec::new()
            }
            ActionKey::End => {
                if !self.search_focused && !self.clips.is_empty() {
                    self.selected_index = self.clips.len() - 1;
                }
                Vec::new()
            }
            ActionKey::PageUp => {
                if !self.search_focused {
                    self.move_selection(-5);
                }
                Vec::new()
            }
            ActionKey::PageDown => {
                if !self.search_focused {
                    self.move_selection(5);
                }
                Vec::new()
            }
            ActionKey::FocusSearch => {
                self.search_focused = true;
                vec![UiEffect::FocusSearch]
            }
            ActionKey::ToggleSearchFocus => {
                if self.search_focused {
                    self.search_focused = false;
                    vec![UiEffect::FocusRoot]
                } else {
                    self.search_focused = true;
                    vec![UiEffect::FocusSearch]
                }
            }
            ActionKey::UnfocusSearch => {
                if self.search_focused {
                    self.search_focused = false;
                    vec![UiEffect::FocusRoot]
                } else {
                    Vec::new()
                }
            }
            ActionKey::CtrlP => {
                if self.selected_clip().is_some() || self.pin_picker_open {
                    self.pin_picker_open = !self.pin_picker_open;
                    self.search_focused = false;
                    if self.pin_picker_open {
                        self.filter_panel_open = false;
                        return vec![self.placement_effect()];
                    }
                    return vec![UiEffect::FocusRoot, self.placement_effect()];
                }
                Vec::new()
            }
            ActionKey::CtrlS => {
                self.push_selected_to_stack(now_ms);
                Vec::new()
            }
            ActionKey::CtrlShiftS => {
                self.toggle_stack_recording(now_ms);
                Vec::new()
            }
            ActionKey::ToggleSecret => {
                if let Some(clip_id) = self.selected_clip().map(|c| c.id) {
                    self.toggle_clip_secret(clip_id, now_ms);
                }
                Vec::new()
            }
            ActionKey::ToggleSecretFilter => {
                self.toggle_secret_only();
                let msg = if self.secret_filter == SecretFilter::OnlySecret {
                    "Đang lọc: Chỉ Secret"
                } else {
                    "Đã tắt lọc Secret"
                };
                self.set_toast(msg, now_ms);
                Vec::new()
            }
            ActionKey::TogglePause => {
                let fx = self.toggle_paused();
                let msg = if self.settings.paused {
                    "Đã tạm dừng lưu clipboard"
                } else {
                    "Đã tiếp tục lưu clipboard"
                };
                self.set_toast(msg, now_ms);
                fx
            }
            ActionKey::ToggleMultiSelect => {
                self.toggle_multi_select_at(self.selected_index, now_ms);
                Vec::new()
            }
            ActionKey::ToggleFilterPanel => self.toggle_filter_panel(),
            ActionKey::OpenSettings => {
                self.settings_open = !self.settings_open;
                self.confirm_clear_history = false;
                self.search_focused = false;
                if self.settings_open {
                    self.pin_picker_open = false;
                    self.filter_panel_open = false;
                    vec![self.placement_effect()]
                } else {
                    vec![UiEffect::FocusRoot, self.placement_effect()]
                }
            }
            ActionKey::Delete => {
                if !self.search_focused {
                    self.delete_selected(now_ms);
                }
                Vec::new()
            }
            ActionKey::ShiftLeft => {
                if self.tab == QueryTab::Stack && !self.uses_vertical_nav() {
                    self.reorder_selected_stack(-1);
                }
                Vec::new()
            }
            ActionKey::ShiftRight => {
                if self.tab == QueryTab::Stack && !self.uses_vertical_nav() {
                    self.reorder_selected_stack(1);
                }
                Vec::new()
            }
            ActionKey::ShiftUp => {
                if self.tab == QueryTab::Stack && self.uses_vertical_nav() {
                    self.reorder_selected_stack(-1);
                }
                Vec::new()
            }
            ActionKey::ShiftDown => {
                if self.tab == QueryTab::Stack && self.uses_vertical_nav() {
                    self.reorder_selected_stack(1);
                }
                Vec::new()
            }
            ActionKey::Escape => {
                if self.pin_picker_open {
                    self.pin_picker_open = false;
                    self.search_focused = false;
                    return vec![UiEffect::FocusRoot, self.placement_effect()];
                }
                if self.settings_open {
                    self.settings_open = false;
                    self.confirm_clear_history = false;
                    self.search_focused = false;
                    return vec![UiEffect::FocusRoot, self.placement_effect()];
                }
                if self.filter_panel_open {
                    self.filter_panel_open = false;
                    self.search_focused = false;
                    return vec![UiEffect::FocusRoot, self.placement_effect()];
                }
                if self.quick_look {
                    self.quick_look = false;
                    self.search_focused = false;
                    return vec![UiEffect::FocusRoot, self.placement_effect()];
                }
                if !self.selected_clip_ids.is_empty() {
                    self.clear_multi_select();
                    return Vec::new();
                }
                if !self.search.is_empty() {
                    let was_focused = self.search_focused;
                    self.search_focused = false;
                    self.set_search(String::new());
                    return if was_focused {
                        vec![UiEffect::FocusRoot]
                    } else {
                        Vec::new()
                    };
                }
                if self.search_focused {
                    self.search_focused = false;
                    return vec![UiEffect::FocusRoot];
                }
                self.on_hide()
            }
        }
    }

    fn activate_primary(&mut self, plain_text: bool, now_ms: i64) -> Vec<UiEffect> {
        if !self.selected_clip_ids.is_empty() {
            return self.copy_multi_selected(now_ms);
        }
        if self.tab == QueryTab::Stack {
            // In Stack tab, Enter / Shift+Enter always pop the FIFO head (#1).
            return self.pop_next_stack(plain_text, now_ms);
        }
        self.copy_clip_at(self.selected_index, plain_text, now_ms)
    }

    pub fn copy_clip_at(&mut self, index: usize, plain_text: bool, now_ms: i64) -> Vec<UiEffect> {
        let Some(clip) = self.clips.get(index).cloned() else {
            return Vec::new();
        };
        let pop_stack_pos = if self.tab == QueryTab::Stack {
            if let Some(pos) = clip.stack_position {
                let _ = self.store.stack_pop_position(pos);
                Some(pos)
            } else {
                None
            }
        } else {
            let _ = self.store.bump_clip(clip.id, now_ms);
            None
        };
        let _ = self.refresh();
        self.visible = false;
        self.quick_look = false;
        self.search_focused = false;
        vec![
            UiEffect::CopyAndHide {
                clip,
                plain_text,
                pop_stack_pos,
                show_generation: self.show_generation,
            },
        ]
    }

    pub fn handle_blur(&mut self, now_ms: i64) -> Vec<UiEffect> {
        if !self.visible
            || !self.has_focused
            || self.has_open_modal()
            || now_ms.saturating_sub(self.last_shown_at_ms) < BLUR_GRACE_MS
        {
            return Vec::new();
        }
        self.on_hide()
    }

    pub fn on_ingest(&mut self, clip: NewClip, _now_ms: i64) -> Result<bool, StoreError> {
        if self.settings.paused {
            return Ok(false);
        }
        let (stored, _) = self.store.insert_or_bump_clip(clip)?;
        if self.stack_recording {
            self.store.stack_push(stored.id)?;
        }
        self.refresh()?;
        Ok(true)
    }

    pub fn set_layout(&mut self, layout: LayoutKind) -> Vec<UiEffect> {
        self.settings.layout = layout;
        let _ = self.store.save_settings(&self.settings);
        vec![self.placement_effect()]
    }

    pub fn set_dock_edge(&mut self, edge: DockEdge) -> Vec<UiEffect> {
        self.settings.dock_edge = edge;
        let _ = self.store.save_settings(&self.settings);
        vec![self.placement_effect()]
    }

    pub fn set_theme(&mut self, theme: ThemeMode) {
        self.settings.theme = theme;
        let _ = self.store.save_settings(&self.settings);
    }

    pub fn set_max_history(&mut self, max_history: usize) {
        self.settings.max_history = max_history;
        let _ = self.store.save_settings(&self.settings);
    }

    pub fn set_auto_paste(&mut self, mode: AutoPasteMode) {
        self.settings.auto_paste = mode;
        let _ = self.store.save_settings(&self.settings);
    }

    pub fn toggle_paused(&mut self) -> Vec<UiEffect> {
        self.settings.paused = !self.settings.paused;
        let _ = self.store.save_settings(&self.settings);
        vec![UiEffect::NotifyPaused(self.settings.paused)]
    }

    pub fn toggle_stack_recording(&mut self, now_ms: i64) {
        self.stack_recording = !self.stack_recording;
        let msg = if self.stack_recording {
            "Paste Stack: đang tự gom mục copy mới"
        } else {
            "Paste Stack: đã tắt tự gom"
        };
        self.set_toast(msg, now_ms);
    }

    pub fn push_selected_to_stack(&mut self, now_ms: i64) {
        let Some(clip_id) = self.selected_clip().map(|c| c.id) else {
            return;
        };
        if self.store.stack_push(clip_id).is_ok() {
            let _ = self.refresh();
            self.set_toast("Đã thêm vào Paste Stack", now_ms);
        }
    }

    pub fn create_pinboard(&mut self, name: &str, color: &str) -> Result<Pinboard, StoreError> {
        let pb = self.store.create_pinboard(name, color)?;
        self.new_pinboard_draft.clear();
        self.refresh()?;
        Ok(pb)
    }

    pub fn rename_pinboard(&mut self, id: i64, name: &str, color: &str) -> Result<(), StoreError> {
        self.store.rename_pinboard(id, name, color)?;
        self.refresh()?;
        Ok(())
    }

    pub fn delete_pinboard(&mut self, id: i64) -> Result<(), StoreError> {
        self.store.delete_pinboard(id)?;
        self.refresh()?;
        Ok(())
    }

    pub fn toggle_pin(
        &mut self,
        clip_id: i64,
        pinboard_id: i64,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let currently_pinned = self
            .clips
            .iter()
            .find(|c| c.id == clip_id)
            .is_some_and(|c| c.pinboard_ids.contains(&pinboard_id));
        self.store
            .set_clip_pinboard(clip_id, pinboard_id, !currently_pinned, now_ms)?;
        self.refresh()?;
        Ok(())
    }

    pub fn reorder_selected_stack(&mut self, delta: i32) {
        if self.tab != QueryTab::Stack {
            return;
        }
        let Some(pos) = self.selected_clip().and_then(|c| c.stack_position) else {
            return;
        };
        if self.store.stack_reorder(pos, delta).is_ok() {
            let _ = self.refresh();
            self.move_selection(delta as isize);
        }
    }

    pub fn clear_history_step(&mut self, now_ms: i64) {
        if !self.confirm_clear_history {
            self.confirm_clear_history = true;
            return;
        }
        self.confirm_clear_history = false;
        if let Ok(removed) = self.store.clear_unpinned_history() {
            let _ = self.refresh();
            self.set_toast(format!("Đã xóa {removed} mục chưa ghim"), now_ms);
        }
    }

    pub fn delete_selected(&mut self, now_ms: i64) {
        let Some(clip) = self.selected_clip().cloned() else {
            return;
        };
        match self.tab {
            QueryTab::Stack => {
                if let Some(pos) = clip.stack_position {
                    let _ = self.store.stack_pop_position(pos);
                    let _ = self.refresh();
                    self.set_toast("Đã bỏ khỏi Paste Stack", now_ms);
                }
            }
            QueryTab::Pinboard(board_id) => {
                let _ = self.store.set_clip_pinboard(clip.id, board_id, false, now_ms);
                let _ = self.refresh();
                self.set_toast("Đã bỏ ghim", now_ms);
            }
            QueryTab::History => {
                self.selected_clip_ids.retain(|&id| id != clip.id);
                let _ = self.store.delete_clip(clip.id);
                let _ = self.refresh();
                self.set_toast("Đã xóa clip", now_ms);
            }
        }
    }
}
