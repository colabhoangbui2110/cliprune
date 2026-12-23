use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::sync::Arc;

use rune::tok::{self, TextStyle, motion, radius};
use rune::{
    Color, Curve, Cx, Easing, El, Image, ImageCache, Key, KeyEvent, ScrollSpec, Shadow,
    SurfaceFit, TextEdit, Transition, Tx, col, el, row, text, text_input,
};

use crate::classify::{
    ClipKind, format_bytes, is_sensitive_text, mask_sensitive_text, parse_color_rgba,
    parse_file_uris, sha256_hex, source_display_name, truncate_chars,
};
use crate::clipboard::ydotool_socket_ready;
use crate::shortcut::{
    DEFAULT_BINDING, PRESET_BINDINGS, format_binding_display, parse_to_gsettings_binding,
};
use crate::state::{ActionKey, AppState, UiEffect};
use crate::store::{
    AutoPasteMode, Clip, DockEdge, LayoutKind, NewClip, QueryTab, SecretFilter, ThemeMode,
    TimeFilter,
};
use crate::updater::{CURRENT_VERSION, DEFAULT_REPO, UpdateInfo, UpdateStatus};

const PINBOARD_COLORS: [&str; 6] = [
    "#8b5cf6", "#10b981", "#3b82f6", "#f97316", "#ec4899", "#eab308",
];

const MAX_HISTORY_CHOICES: [usize; 4] = [100, 500, 1000, 5000];

pub struct UiModel {
    pub app: AppState,
    pub search_edit: TextEdit,
    pub pinboard_edit: TextEdit,
    pub new_pinboard_color: String,
    pub editing_pinboard_id: Option<i64>,
    pub image_cache: Option<ImageCache>,
    pub images: RefCell<HashMap<String, Image>>,
    pub effect_sink: Option<Arc<dyn Fn(UiEffect) + Send + Sync>>,
    pub copy_sink: Option<Arc<dyn Fn(&Clip, bool, &mut Tx) + Send + Sync>>,
    pub copy_merged_sink: Option<Arc<dyn Fn(&str, &str, &mut Tx) + Send + Sync>>,
    pub autostart_enabled: bool,
    pub autostart_toggle: Option<Arc<dyn Fn(bool) -> Result<bool, String> + Send + Sync>>,
    pub update_check: Option<Arc<dyn Fn() + Send + Sync>>,
    pub update_apply: Option<Arc<dyn Fn(UpdateInfo) + Send + Sync>>,
    pub open_url: Option<Arc<dyn Fn(String) + Send + Sync>>,
    pub shortcut_cmd: String,
    pub shortcut_binding: String,
    pub shortcut_edit: TextEdit,
    pub shortcut_apply: Option<Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>>,
    pub last_error: Option<String>,
    pub ydotool_status: String,
    pub last_window_size: Cell<(f32, f32)>,
    pub bottom_strip_width: Cell<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CardMode {
    Wide,
    Compact,
    Sidebar,
}

pub fn target_size_for_placement(
    layout: LayoutKind,
    dock_edge: DockEdge,
    quick_look: bool,
    modal_open: bool,
) -> (f32, f32) {
    match layout {
        LayoutKind::Spotlight => (1060.0, 640.0),
        LayoutKind::FloatingDock if dock_edge.is_vertical() => {
            if modal_open {
                (720.0, 620.0)
            } else if quick_look {
                (900.0, 760.0)
            } else {
                (400.0, 760.0)
            }
        }
        LayoutKind::FloatingDock => (
            1240.0,
            if quick_look || modal_open {
                660.0
            } else {
                356.0
            },
        ),
        LayoutKind::BottomStrip => (1440.0, if modal_open { 620.0 } else { 368.0 }),
    }
}

fn reveal_axis_offset(
    cur: f32,
    start: f32,
    extent: f32,
    viewport: f32,
    margin: f32,
    max: f32,
) -> Option<f32> {
    if !viewport.is_finite() || viewport <= 0.0 || !max.is_finite() || max <= 0.0 {
        return None;
    }
    let eff_margin = margin.min(((viewport - extent) * 0.5).max(0.0));
    let min_visible = cur + eff_margin;
    let max_visible = cur + viewport - eff_margin;
    let target = if start < min_visible {
        start - eff_margin
    } else if start + extent > max_visible {
        start + extent + eff_margin - viewport
    } else {
        return None;
    };
    let clamped = target.clamp(0.0, max);
    ((clamped - cur).abs() > 0.5).then_some(clamped)
}

impl UiModel {
    pub fn new(app: AppState, shortcut_cmd: String) -> Self {
        let ydotool_status = if app.ydotool_ok {
            "Installed".to_string()
        } else {
            "Not installed".to_string()
        };
        let search_edit = TextEdit::new(&app.search);
        let pinboard_edit = TextEdit::new("");
        let shortcut_binding = DEFAULT_BINDING.to_string();
        let shortcut_edit = TextEdit::new(&format_binding_display(&shortcut_binding));
        Self {
            app,
            search_edit,
            pinboard_edit,
            new_pinboard_color: PINBOARD_COLORS[0].to_string(),
            editing_pinboard_id: None,
            image_cache: None,
            images: RefCell::new(HashMap::new()),
            effect_sink: None,
            copy_sink: None,
            copy_merged_sink: None,
            autostart_enabled: false,
            autostart_toggle: None,
            update_check: None,
            update_apply: None,
            open_url: None,
            shortcut_cmd,
            shortcut_binding,
            shortcut_edit,
            shortcut_apply: None,
            last_error: None,
            ydotool_status,
            last_window_size: Cell::new((0.0, 0.0)),
            bottom_strip_width: Cell::new(0.0),
        }
    }

    pub fn placement_target_size(
        &self,
        layout: LayoutKind,
        dock_edge: DockEdge,
        quick_look: bool,
        modal_open: bool,
    ) -> (f32, f32) {
        let (w, h) = target_size_for_placement(layout, dock_edge, quick_look, modal_open);
        let strip_w = self.bottom_strip_width.get();
        if layout == LayoutKind::BottomStrip && strip_w >= 420.0 {
            (strip_w, h)
        } else {
            (w, h)
        }
    }

    pub fn scroll_selected_into_view(&self, tx: &mut Tx) {
        if self.app.clips.is_empty() {
            return;
        }
        let idx = self.app.selected_index.min(self.app.clips.len() - 1);
        let (scope, key, horizontal, pad, extent, gap, margin) = match self.app.settings.layout {
            LayoutKind::BottomStrip => (
                "strip-scroll",
                format!("clip-card-{idx}"),
                true,
                4.0,
                276.0,
                12.0,
                44.0,
            ),
            LayoutKind::Spotlight => (
                "spotlight-list",
                format!("sp-row-{idx}"),
                false,
                8.0,
                42.0,
                4.0,
                16.0,
            ),
            LayoutKind::FloatingDock if self.app.settings.dock_edge.is_vertical() => (
                "dock-scroll",
                format!("clip-card-{idx}"),
                false,
                4.0,
                166.0,
                8.0,
                16.0,
            ),
            LayoutKind::FloatingDock => (
                "dock-scroll",
                format!("clip-card-{idx}"),
                true,
                4.0,
                248.0,
                10.0,
                44.0,
            ),
        };
        tx.read_scroll_offset(scope, move |_s: &mut UiModel, pos, tx| {
            if let Some(pos) = pos {
                let axis = usize::from(!horizontal);
                let start = pad + (idx as f32) * (extent + gap);
                if let Some(target) = reveal_axis_offset(
                    pos.offset[axis],
                    start,
                    extent,
                    pos.viewport[axis],
                    margin,
                    pos.max[axis],
                ) {
                    if horizontal {
                        tx.scroll_to_with(scope, target, 0.0, motion::SNAPPY);
                    } else {
                        tx.scroll_to_with(scope, 0.0, target, motion::SNAPPY);
                    }
                }
                tx.live_only();
            } else {
                tx.scroll_into_view_in(scope, key);
            }
        });
    }

    pub fn set_shortcut_binding(&mut self, binding: String) {
        self.shortcut_edit
            .replace_text(&format_binding_display(&binding));
        self.shortcut_binding = binding;
    }

    pub fn apply_shortcut_input(&mut self, raw: &str, now: i64) {
        let result = if let Some(ref apply_fn) = self.shortcut_apply {
            apply_fn(raw)
        } else {
            parse_to_gsettings_binding(raw)
        };
        match result {
            Ok(canonical) => {
                let display = format_binding_display(&canonical);
                self.set_shortcut_binding(canonical.clone());
                let msg = if canonical.eq_ignore_ascii_case("<Control>v")
                    && self.app.settings.auto_paste == AutoPasteMode::Ydotool
                {
                    format!("Đã đổi sang {display} (lưu ý: dễ xung đột Auto-paste!)")
                } else {
                    format!("Đã đổi phím mở nhanh thành {display}")
                };
                self.app.set_toast(msg, now);
            }
            Err(err) => {
                self.app.set_toast(format!("Lỗi phím tắt: {err}"), now);
            }
        }
    }

    pub fn submit_pinboard_form(&mut self, now: i64) {
        let name = self.pinboard_edit.text.trim().to_string();
        if name.is_empty() {
            return;
        }
        let color = self.new_pinboard_color.clone();
        if let Some(edit_id) = self.editing_pinboard_id {
            match self.app.rename_pinboard(edit_id, &name, &color) {
                Ok(()) => {
                    self.editing_pinboard_id = None;
                    self.pinboard_edit.replace_text("");
                    self.app.set_toast(format!("Đã cập nhật '{name}'"), now);
                }
                Err(err) => {
                    self.app.set_toast(format!("Không thể đổi tên: {err}"), now);
                }
            }
        } else {
            match self.app.create_pinboard(&name, &color) {
                Ok(_) => {
                    self.pinboard_edit.replace_text("");
                    self.app.set_toast(format!("Đã tạo '{name}'"), now);
                }
                Err(err) => {
                    self.app.set_toast(format!("Không thể tạo: {err}"), now);
                }
            }
        }
    }

    pub fn sync_search_edit(&mut self) {
        if self.search_edit.text != self.app.search {
            self.search_edit.replace_text(&self.app.search);
        }
    }

    pub fn emit_effects(&mut self, effects: Vec<UiEffect>, tx: &mut Tx) {
        for effect in effects {
            if let UiEffect::CopyAndHide {
                ref clip,
                plain_text,
                ..
            } = effect
                && let Some(ref copy_fn) = self.copy_sink
            {
                copy_fn(clip, plain_text, tx);
            } else if let UiEffect::CopyMergedAndHide {
                ref text,
                ref hash,
                ..
            } = effect
            {
                if let Some(ref copy_fn) = self.copy_merged_sink {
                    copy_fn(text, hash, tx);
                } else {
                    tx.copy(text.clone());
                }
            } else if let UiEffect::CopyText(ref value) = effect {
                tx.copy(value.clone());
            } else if matches!(effect, UiEffect::FocusSearch) {
                self.search_edit
                    .set_selection(0, self.search_edit.text.len());
                tx.focus("search-input", true);
            } else if matches!(effect, UiEffect::FocusRoot) {
                tx.focus("cliprune-root", true);
            } else if let UiEffect::SyncPlacement {
                layout,
                dock_edge,
                quick_look,
                modal_open,
                visible: true,
            } = effect
            {
                let target = self.placement_target_size(layout, dock_edge, quick_look, modal_open);
                let (cur_w, cur_h) = self.last_window_size.get();
                if (target.0 - cur_w).abs() > 1.0 || (target.1 - cur_h).abs() > 1.0 {
                    tx.resize_window_instant(target);
                }
                self.scroll_selected_into_view(tx);
            }
            if let Some(ref sink) = self.effect_sink {
                sink(effect);
            }
        }
    }

    pub fn load_image(&self, rel: &str) -> Option<Image> {
        if let Some(img) = self.images.borrow().get(rel) {
            return Some(img.clone());
        }
        let cache = self.image_cache.as_ref()?;
        let path = self.app.store.images_dir().join(rel);
        let bytes = fs::read(path).ok()?;
        let img = cache.load_scaled(bytes, 180.0, 2.0);
        self.images.borrow_mut().insert(rel.to_string(), img.clone());
        Some(img)
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Clone, Copy)]
struct Palette {
    dark: bool,
    surface: Color,
    card: Color,
    card_alt: Color,
    border: Color,
    border_strong: Color,
    text: Color,
    muted: Color,
    accent: Color,
    accent_soft: Color,
    pill: Color,
    pill_hover: Color,
    danger: Color,
    success: Color,
    code_fg: Color,
}

fn palette(s: &UiModel, system_dark: bool) -> Palette {
    let dark = match s.app.settings.theme {
        ThemeMode::System => system_dark,
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    };
    let t = tok::theme(dark);
    if dark {
        Palette {
            dark,
            surface: rgba(0.098, 0.114, 0.160, 0.98),
            card: rgba(0.132, 0.153, 0.212, 1.0),
            card_alt: rgba(0.105, 0.122, 0.172, 1.0),
            border: rgba(1.0, 1.0, 1.0, 0.09),
            border_strong: rgba(1.0, 1.0, 1.0, 0.18),
            text: rgba(0.95, 0.96, 0.98, 1.0),
            muted: rgba(0.58, 0.64, 0.74, 1.0),
            accent: hex_or("#3b82f6", t.indicator),
            accent_soft: rgba(0.23, 0.51, 0.96, 0.22),
            pill: rgba(1.0, 1.0, 1.0, 0.065),
            pill_hover: rgba(1.0, 1.0, 1.0, 0.12),
            danger: hex_or("#ef4444", Color::WHITE),
            success: hex_or("#10b981", Color::WHITE),
            code_fg: hex_or("#c4b5fd", t.text),
        }
    } else {
        Palette {
            dark,
            surface: rgba(0.98, 0.985, 0.995, 0.99),
            card: Color::WHITE,
            card_alt: rgba(0.945, 0.955, 0.975, 1.0),
            border: rgba(0.06, 0.09, 0.16, 0.09),
            border_strong: rgba(0.06, 0.09, 0.16, 0.18),
            text: rgba(0.06, 0.09, 0.16, 1.0),
            muted: rgba(0.39, 0.45, 0.55, 1.0),
            accent: hex_or("#2563eb", t.indicator),
            accent_soft: rgba(0.15, 0.39, 0.92, 0.12),
            pill: rgba(0.06, 0.09, 0.16, 0.055),
            pill_hover: rgba(0.06, 0.09, 0.16, 0.10),
            danger: hex_or("#dc2626", Color::WHITE),
            success: hex_or("#059669", Color::WHITE),
            code_fg: hex_or("#5b21b6", t.text),
        }
    }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color::srgba_u8(
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (a.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

fn hex_or(s: &str, fallback: Color) -> Color {
    rune::color::hex(s).unwrap_or(fallback)
}

fn kind_color(kind: ClipKind) -> Color {
    match kind {
        ClipKind::Code => hex_or("#7c3aed", Color::WHITE),
        ClipKind::Link => hex_or("#059669", Color::WHITE),
        ClipKind::Image => hex_or("#db2777", Color::WHITE),
        ClipKind::Color => hex_or("#ea580c", Color::WHITE),
        ClipKind::File => hex_or("#d97706", Color::WHITE),
        ClipKind::Text => hex_or("#0284c7", Color::WHITE),
    }
}

fn relative_time(copied_at_ms: i64, now: i64) -> String {
    let diff = (now - copied_at_ms).max(0) / 1000;
    if diff < 60 {
        "vừa xong".to_string()
    } else if diff < 3600 {
        format!("{}p trước", diff / 60)
    } else if diff < 86_400 {
        format!("{}g trước", diff / 3600)
    } else {
        format!("{}n trước", diff / 86_400)
    }
}

fn display_text_for_clip(s: &UiModel, clip: &Clip) -> (String, bool) {
    let raw = clip.text_content.as_deref().unwrap_or("");
    if s.app.settings.auto_mask && clip.is_secret() {
        if s.app.is_revealed(clip.id) {
            return (raw.to_string(), false);
        }
        let masked = if is_sensitive_text(raw) {
            mask_sensitive_text(raw)
        } else {
            "••••••••••••".to_string()
        };
        return (masked, true);
    }
    (raw.to_string(), false)
}

fn preview_snippet(raw: &str, max_lines: usize, max_chars: usize) -> String {
    let lines: Vec<&str> = raw.lines().collect();
    let line_truncated = lines.len() > max_lines;
    let joined = lines
        .into_iter()
        .take(max_lines)
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = truncate_chars(&joined, max_chars);
    if line_truncated && !out.ends_with('…') && !out.ends_with("...") {
        out.push('…');
    }
    out
}

fn card_body_preview(s: &UiModel, clip: &Clip, p: Palette, compact: bool) -> El {
    let body_font = TextStyle::new(if compact { 12.0 } else { 13.0 }, 400.0)
        .lh(if compact { 16.5 } else { 18.5 });
    let mono_font = TextStyle::new(if compact { 11.0 } else { 11.5 }, 400.0)
        .mono()
        .lh(if compact { 15.5 } else { 16.5 });

    match clip.kind {
        ClipKind::Color => {
            let raw = clip.text_content.as_deref().unwrap_or("#000000").trim();
            let swatch = parse_color_rgba(raw)
                .map(|[r, g, b, a]| {
                    rgba(
                        r as f32 / 255.0,
                        g as f32 / 255.0,
                        b as f32 / 255.0,
                        a as f32 / 255.0,
                    )
                })
                .unwrap_or_else(|| kind_color(ClipKind::Color));
            col()
                .w_full()
                .grow(1.0)
                .gap(6.0)
                .child(
                    el().w_full()
                        .h(if compact { 52.0 } else { 72.0 })
                        .radius(radius::SM)
                        .fill(swatch)
                        .border(1.0, p.border_strong),
                )
                .child(text(raw).font(mono_font).color(p.text))
        }
        ClipKind::Image => {
            let img_opt = clip.image_path.as_deref().and_then(|rel| s.load_image(rel));
            let mut box_el = el()
                .w_full()
                .h_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .radius(radius::SM)
                .clip_rounded(radius::SM)
                .fill(p.card_alt)
                .border(1.0, p.border)
                .center();
            if let Some(img) = img_opt {
                box_el = box_el.pixels_fit(img.pixels(), SurfaceFit::Fit);
            } else {
                box_el = box_el.child(
                    text(format_bytes(clip.byte_size))
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.muted),
                );
            }
            col()
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(box_el)
        }
        ClipKind::File => {
            let names = parse_file_uris(clip.text_content.as_deref().unwrap_or(""));
            let lines: Vec<El> = names
                .iter()
                .take(if compact { 3 } else { 4 })
                .map(|n| {
                    text(format!("📄 {}", truncate_chars(n, 24)))
                        .font(body_font)
                        .color(p.text)
                })
                .collect();
            col().w_full().grow(1.0).gap(6.0).children(lines)
        }
        ClipKind::Link => {
            let url = clip.text_content.as_deref().unwrap_or("");
            col()
                .w_full()
                .grow(1.0)
                .gap(4.0)
                .child(
                    text(truncate_chars(&clip.preview_meta, 26))
                        .font(TextStyle::new(13.0, 600.0))
                        .color(kind_color(ClipKind::Link)),
                )
                .child(
                    text(preview_snippet(url, 3, if compact { 64 } else { 104 }))
                        .font(body_font)
                        .wrap()
                        .color(p.muted),
                )
        }
        ClipKind::Code => {
            let (shown, is_masked) = display_text_for_clip(s, clip);
            let snippet = preview_snippet(
                &shown,
                if compact { 4 } else { 7 },
                if compact { 92 } else { 170 },
            );
            text(snippet)
                .font(mono_font)
                .wrap()
                .color(if is_masked { p.muted } else { p.code_fg })
                .grow(1.0)
        }
        ClipKind::Text => {
            let (shown, is_masked) = display_text_for_clip(s, clip);
            let snippet = preview_snippet(
                &shown,
                if compact { 4 } else { 7 },
                if compact { 86 } else { 155 },
            );
            text(snippet)
                .font(body_font)
                .wrap()
                .color(if is_masked { p.muted } else { p.text })
                .grow(1.0)
        }
    }
}

fn pill_button_h(
    key: impl Into<String>,
    label: impl Into<String>,
    active: bool,
    accent: Color,
    p: Palette,
    height: f32,
    font_size: f32,
) -> El {
    let label_str = label.into();
    row()
        .key(key.into())
        .role("button")
        .label(label_str.clone())
        .h(height)
        .px(if height < 24.0 { 8.0 } else { 10.0 })
        .center()
        .radius(999.0)
        .fill(if active { accent } else { p.pill })
        .hover_fill(if active { accent } else { p.pill_hover })
        .border(1.0, if active { accent } else { p.border })
        .motion(motion::SNAPPY)
        .child(
            text(label_str)
                .font(TextStyle::new(font_size, if active { 600.0 } else { 500.0 }))
                .color(if active { Color::WHITE } else { p.text }),
        )
}

fn pill_button(
    key: impl Into<String>,
    label: impl Into<String>,
    active: bool,
    accent: Color,
    p: Palette,
) -> El {
    pill_button_h(key, label, active, accent, p, 26.0, 11.5)
}

fn dot_pill_button(
    key: impl Into<String>,
    label: impl Into<String>,
    dot_color: Color,
    active: bool,
    accent: Color,
    bg_override: Option<Color>,
    border_override: Option<Color>,
    p: Palette,
) -> El {
    let label_str = label.into();
    row()
        .key(key.into())
        .role("button")
        .label(label_str.clone())
        .h(30.0)
        .px(11.0)
        .gap(6.0)
        .center_y()
        .radius(999.0)
        .fill(if active {
            accent
        } else {
            bg_override.unwrap_or(p.pill)
        })
        .hover_fill(if active { accent } else { p.pill_hover })
        .border(
            1.0,
            if active {
                accent
            } else {
                border_override.unwrap_or(p.border)
            },
        )
        .motion(motion::SNAPPY)
        .child(
            el().size(7.0, 7.0)
                .radius(3.5)
                .fill(if active { Color::WHITE } else { dot_color }),
        )
        .child(
            text(label_str)
                .font(TextStyle::new(12.0, if active { 600.0 } else { 500.0 }))
                .color(if active { Color::WHITE } else { p.text }),
        )
}

fn action_btn(key: impl Into<String>, label: &'static str, p: Palette, danger: bool) -> El {
    action_btn_primary(key, label, p, danger, false)
}

fn action_btn_primary(
    key: impl Into<String>,
    label: &'static str,
    p: Palette,
    danger: bool,
    primary: bool,
) -> El {
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .h(30.0)
        .px(12.0)
        .center()
        .radius(radius::SM)
        .fill(if primary {
            p.accent
        } else if danger {
            rgba(0.94, 0.27, 0.27, 0.16)
        } else {
            p.pill
        })
        .hover_fill(if primary {
            p.accent
        } else if danger {
            rgba(0.94, 0.27, 0.27, 0.28)
        } else {
            p.pill_hover
        })
        .border(
            1.0,
            if primary {
                p.accent
            } else if danger {
                rgba(0.94, 0.27, 0.27, 0.35)
            } else {
                p.border
            },
        )
        .child(
            text(label)
                .font(TextStyle::new(12.0, if primary { 600.0 } else { 500.0 }))
                .color(if primary {
                    Color::WHITE
                } else if danger {
                    p.danger
                } else {
                    p.text
                }),
        )
}

fn card_mini_btn(key: impl Into<String>, label: &'static str, p: Palette, danger: bool) -> El {
    el().key(key.into())
        .role("button")
        .label(label)
        .px(6.0)
        .py(2.0)
        .radius(4.0)
        .fill(if danger {
            rgba(0.94, 0.27, 0.27, 0.10)
        } else {
            p.pill
        })
        .hover_fill(if danger {
            rgba(0.94, 0.27, 0.27, 0.26)
        } else {
            p.pill_hover
        })
        .child(
            text(label)
                .font(TextStyle::new(10.5, 600.0))
                .color(if danger { p.danger } else { p.muted }),
        )
}

fn search_bar(s: &UiModel, p: Palette, width: Option<f32>, compact: bool) -> El {
    let mut box_el = row()
        .h(if compact { 32.0 } else { 34.0 })
        .px(11.0)
        .gap(7.0)
        .center_y()
        .radius(radius::MD)
        .fill(p.card_alt)
        .border(1.0, p.border_strong)
        .child(text("⌕").font(TextStyle::new(13.5, 600.0)).color(p.muted))
        .child(
            text_input(&s.search_edit, TextStyle::new(13.0, 400.0))
                .key("search-input")
                .label("Search clipboard history")
                .placeholder("Tìm lịch sử, app nguồn...", p.muted)
                .color(p.text)
                .grow(1.0)
                .on_edit(|m: &mut UiModel| &mut m.search_edit)
                .on_focus_change(|m: &mut UiModel, focused, _| {
                    m.app.search_focused = focused;
                })
                .on_input_change(|m: &mut UiModel, _| {
                    let q = m.search_edit.text.clone();
                    m.app.set_search(q);
                    m.app.search_focused = true;
                })
                .on_submit(|m: &mut UiModel, tx: &mut Tx| {
                    dispatch_action_key(m, ActionKey::Enter, tx);
                }),
        );
    if !s.app.search.is_empty() {
        box_el = box_el.child(
            el().key("search-clear")
                .role("button")
                .label("Clear search")
                .px(4.0)
                .child(text("×").font(TextStyle::new(13.0, 600.0)).color(p.muted))
                .on_press(|m: &mut UiModel, tx: &mut Tx| {
                    m.app.set_search(String::new());
                    m.sync_search_edit();
                    m.app.search_focused = false;
                    tx.focus("cliprune-root", true);
                }),
        );
    }
    match width {
        Some(w) => box_el.w(w),
        None => box_el.grow(1.0),
    }
}

fn top_toolbar(s: &UiModel, p: Palette, compact: bool) -> El {
    let mut tabs = row()
        .grow(1.0)
        .gap(5.0)
        .center_y()
        .scroll_x()
        .scroll_x_wheel(true)
        .child(
            pill_button_h(
                "tab-history",
                "History",
                s.app.tab == QueryTab::History,
                p.accent,
                p,
                30.0,
                12.0,
            )
            .on_press(|m: &mut UiModel| m.app.set_tab(QueryTab::History)),
        )
        .child(el().w(1.0).h(18.0).mx(2.0).fill(p.border_strong));

    for pb in &s.app.pinboards {
        let id = pb.id;
        let active = s.app.tab == QueryTab::Pinboard(id);
        let accent = hex_or(&pb.color, p.accent);
        let label = if pb.count > 0 {
            format!("{} ({})", pb.name, pb.count)
        } else {
            pb.name.clone()
        };
        tabs = tabs.child(
            dot_pill_button(
                format!("tab-pinboard-{id}"),
                label,
                accent,
                active,
                accent,
                None,
                None,
                p,
            )
            .on_press(move |m: &mut UiModel| m.app.set_tab(QueryTab::Pinboard(id))),
        );
    }

    tabs = tabs.child(
        row()
            .key("pinboard-add-btn")
            .role("button")
            .label("Tạo hoặc quản lý Pinboard")
            .size(28.0, 28.0)
            .center()
            .radius(999.0)
            .fill(p.pill)
            .hover_fill(p.pill_hover)
            .border(1.0, p.border)
            .on_press(|m: &mut UiModel, tx: &mut Tx| {
                let fx = m.app.open_pin_picker();
                m.emit_effects(fx, tx);
            })
            .child(text("+").font(TextStyle::new(15.0, 600.0)).color(p.muted)),
    );

    let stack_label = if s.app.stack_recording {
        format!("● Stack ({})", s.app.counts.2)
    } else {
        format!("Stack ({})", s.app.counts.2)
    };
    let stack_accent = if s.app.stack_recording {
        p.danger
    } else {
        hex_or("#6366f1", p.accent)
    };

    let pause_btn = if s.app.settings.paused {
        pill_button_h("pause-btn", "⏸ Tạm dừng", true, p.danger, p, 30.0, 12.0)
    } else {
        dot_pill_button(
            "pause-btn",
            "Đang ghi",
            p.success,
            false,
            p.success,
            Some(rgba(0.06, 0.72, 0.51, if p.dark { 0.14 } else { 0.10 })),
            Some(rgba(0.06, 0.72, 0.51, if p.dark { 0.35 } else { 0.28 })),
            p,
        )
    }
    .on_press(|m: &mut UiModel, tx: &mut Tx| {
        let fx = m.app.toggle_paused();
        m.emit_effects(fx, tx);
    });

    let mut right_controls = row()
        .gap(6.0)
        .center_y()
        .child(
            pill_button_h(
                "tab-stack",
                stack_label,
                s.app.tab == QueryTab::Stack,
                stack_accent,
                p,
                30.0,
                12.0,
            )
            .on_press(|m: &mut UiModel| m.app.set_tab(QueryTab::Stack)),
        )
        .child(pause_btn);
    if let UpdateStatus::Available(ref info) = s.app.update_status {
        right_controls = right_controls.child(
            pill_button_h(
                "update-available-pill",
                format!("↑ v{}", info.latest_version),
                true,
                p.success,
                p,
                30.0,
                11.5,
            )
            .on_press(|m: &mut UiModel, tx: &mut Tx| {
                if !m.app.settings_open {
                    let fx = m.app.handle_key(ActionKey::OpenSettings, now_ms());
                    m.emit_effects(fx, tx);
                }
            }),
        );
    }
    let right_controls = right_controls.child(
        row()
            .key("settings-btn")
            .role("button")
            .label("Settings")
            .size(30.0, 30.0)
            .center()
            .radius(999.0)
            .fill(if s.app.settings_open {
                p.accent
            } else {
                p.pill
            })
            .hover_fill(if s.app.settings_open {
                p.accent
            } else {
                p.pill_hover
            })
            .border(1.0, p.border)
            .on_press(|m: &mut UiModel, tx: &mut Tx| {
                let fx = m.app.handle_key(ActionKey::OpenSettings, now_ms());
                m.emit_effects(fx, tx);
            })
            .child(
                text("⚙")
                    .font(TextStyle::new(15.0, 500.0))
                    .color(if s.app.settings_open {
                        Color::WHITE
                    } else {
                        p.text
                    }),
            ),
    );

    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(search_bar(
            s,
            p,
            Some(if compact { 215.0 } else { 260.0 }),
            compact,
        ))
        .child(tabs)
        .child(right_controls)
}

fn filter_chips(s: &UiModel, p: Palette) -> El {
    let options: [(&str, &str, Option<ClipKind>); 7] = [
        ("filter-all", "All", None),
        ("filter-text", "Text", Some(ClipKind::Text)),
        ("filter-code", "Code", Some(ClipKind::Code)),
        ("filter-link", "Link", Some(ClipKind::Link)),
        ("filter-color", "Color", Some(ClipKind::Color)),
        ("filter-image", "Image", Some(ClipKind::Image)),
        ("filter-file", "File", Some(ClipKind::File)),
    ];
    let mut r = row()
        .gap(5.0)
        .center_y()
        .child(text("Lọc:").font(TextStyle::new(11.5, 600.0)).color(p.muted));
    for (key, label, kind) in options {
        let active = s.app.type_filter == kind;
        let accent = kind.map_or(p.accent, kind_color);
        r = r.child(
            pill_button_h(key, label, active, accent, p, 24.0, 11.5)
                .on_press(move |m: &mut UiModel| m.app.set_type_filter(kind)),
        );
    }
    let secret_accent = hex_or("#f59e0b", p.accent);
    r.child(el().w(1.0).h(14.0).mx(2.0).fill(p.border_strong))
        .child(
            pill_button_h(
                "filter-secret-quick",
                "🔒 Secret",
                s.app.secret_filter == SecretFilter::OnlySecret,
                secret_accent,
                p,
                24.0,
                11.5,
            )
            .on_press(|m: &mut UiModel| m.app.toggle_secret_only()),
        )
}

fn context_subbar(s: &UiModel, p: Palette, compact: bool) -> El {
    if !s.app.selected_clip_ids.is_empty() {
        let n = s.app.selected_clip_ids.len();
        let left = row()
            .gap(6.0)
            .center_y()
            .child(
                row()
                    .key("multi-copy-btn")
                    .role("button")
                    .label(format!("Copy gộp {n} thẻ"))
                    .h(24.0)
                    .px(10.0)
                    .center()
                    .radius(999.0)
                    .fill(p.success)
                    .hover_fill(p.success)
                    .on_press(|m: &mut UiModel, tx: &mut Tx| {
                        let fx = m.app.copy_multi_selected(now_ms());
                        m.emit_effects(fx, tx);
                    })
                    .child(
                        text(format!("Copy gộp {n} thẻ ↵"))
                            .font(TextStyle::new(11.5, 600.0))
                            .color(Color::WHITE),
                    ),
            )
            .child(
                pill_button_h(
                    "multi-sep-btn",
                    format!("Ngăn: {}", s.app.merge_separator.label()),
                    false,
                    p.accent,
                    p,
                    24.0,
                    11.0,
                )
                .on_press(|m: &mut UiModel| m.app.cycle_merge_separator()),
            )
            .child(
                pill_button_h("multi-clear-btn", "Bỏ chọn", false, p.danger, p, 24.0, 11.0)
                    .on_press(|m: &mut UiModel| m.app.clear_multi_select()),
            );
        let hint = if compact {
            "Enter: Gộp · Esc: Hủy"
        } else {
            "Chọn nhiều thẻ theo thứ tự · Enter: Copy gộp · Ctrl+M: Chọn/bỏ · Esc: Hủy"
        };
        return row()
            .w_full()
            .h(26.0)
            .justify_between()
            .center_y()
            .child(left)
            .child(text(hint).font(TextStyle::new(11.0, 400.0)).color(p.muted));
    }

    if s.app.tab == QueryTab::Stack {
        let rec_label = if s.app.stack_recording {
            "● Đang tự gom"
        } else {
            "○ Tự gom copy"
        };
        let mut left = row()
            .gap(6.0)
            .center_y()
            .child(
                pill_button_h(
                    "stack-rec-toggle",
                    rec_label,
                    s.app.stack_recording,
                    p.danger,
                    p,
                    24.0,
                    11.5,
                )
                .on_press(|m: &mut UiModel| m.app.toggle_stack_recording(now_ms())),
            );
        if s.app.counts.2 > 0 {
            left = left
                .child(
                    row()
                        .key("stack-paste-next")
                        .role("button")
                        .label("Dán mục đầu tiên trong Stack")
                        .h(24.0)
                        .px(10.0)
                        .center()
                        .radius(999.0)
                        .fill(p.accent)
                        .hover_fill(p.accent)
                        .on_press(|m: &mut UiModel, tx: &mut Tx| {
                            let fx = m.app.pop_next_stack(false, now_ms());
                            m.emit_effects(fx, tx);
                        })
                        .child(
                            text("Dán #1 ↵")
                                .font(TextStyle::new(11.5, 600.0))
                                .color(Color::WHITE),
                        ),
                )
                .child(
                    row()
                        .key("stack-clear-btn")
                        .role("button")
                        .label("Xóa toàn bộ Stack")
                        .h(24.0)
                        .px(10.0)
                        .center()
                        .radius(999.0)
                        .fill(rgba(0.94, 0.27, 0.27, 0.14))
                        .hover_fill(rgba(0.94, 0.27, 0.27, 0.28))
                        .border(1.0, rgba(0.94, 0.27, 0.27, 0.35))
                        .on_press(|m: &mut UiModel| m.app.clear_stack(now_ms()))
                        .child(
                            text("Xóa Stack")
                                .font(TextStyle::new(11.5, 500.0))
                                .color(p.danger),
                        ),
                );
        }
        let hint = if compact {
            "FIFO · Enter lấy #1"
        } else {
            "FIFO · Enter lấy #1 · Shift+←/→ đổi thứ tự"
        };
        return row()
            .w_full()
            .h(26.0)
            .justify_between()
            .center_y()
            .child(left)
            .child(text(hint).font(TextStyle::new(11.0, 400.0)).color(p.muted));
    }

    let has_filter = s.app.has_active_filters();
    let adv = s.app.advanced_filter_count();
    let filter_btn_label = if adv > 0 {
        format!("● Bộ lọc ({adv})")
    } else {
        "Bộ lọc ▾".to_string()
    };
    let mut right = row().gap(6.0).center_y();
    if !has_filter && !compact && s.app.active_pinboard_name().is_some() {
        right = right.child(
            text("Pinboard · ghim cố định")
                .font(TextStyle::new(11.0, 400.0))
                .color(p.muted),
        );
    }
    right = right.child(
        pill_button_h(
            "filter-panel-btn",
            filter_btn_label,
            adv > 0 || s.app.filter_panel_open,
            p.accent,
            p,
            24.0,
            11.5,
        )
        .on_press(|m: &mut UiModel, tx: &mut Tx| {
            let fx = m.app.toggle_filter_panel();
            m.emit_effects(fx, tx);
        }),
    );
    if has_filter {
        right = right.child(
            el().key("clear-filters-btn")
                .role("button")
                .label("Bỏ lọc")
                .px(8.0)
                .py(2.0)
                .radius(999.0)
                .fill(p.pill)
                .hover_fill(p.pill_hover)
                .on_press(|m: &mut UiModel| {
                    m.app.clear_filters();
                    m.sync_search_edit();
                })
                .child(
                    text("× Bỏ lọc")
                        .font(TextStyle::new(11.0, 500.0))
                        .color(p.muted),
                ),
        );
    }

    row()
        .w_full()
        .h(26.0)
        .justify_between()
        .center_y()
        .child(filter_chips(s, p))
        .child(right)
}

fn clip_card(s: &UiModel, idx: usize, clip: &Clip, p: Palette, mode: CardMode, now: i64) -> El {
    let selected = idx == s.app.selected_index;
    let multi_order = s.app.multi_select_order(clip.id);
    let clip_id = clip.id;
    let compact = mode != CardMode::Wide;
    let hc = kind_color(clip.kind);
    let slot_badge = if idx < 9 {
        format!("Alt+{}", idx + 1)
    } else {
        String::new()
    };
    let src_name =
        source_display_name(clip.source_app.as_deref(), clip.source_app_id.as_deref());
    let is_sensitive = clip.is_secret();
    let is_masked =
        s.app.settings.auto_mask && is_sensitive && !s.app.is_revealed(clip.id);
    let base_title = if is_masked {
        format!("🔒 {}", clip.kind.label())
    } else {
        clip.kind.label().to_string()
    };
    let header_title = if s.app.tab == QueryTab::Stack {
        format!("#{} · {}", idx + 1, base_title)
    } else {
        base_title
    };

    let footer_actions = if s.app.tab == QueryTab::Stack {
        row()
            .gap(3.0)
            .center_y()
            .child(
                card_mini_btn(format!("card-stack-left-{idx}"), "◀", p, false)
                    .on_press(move |m: &mut UiModel| m.app.reorder_stack_at(idx, -1)),
            )
            .child(
                card_mini_btn(format!("card-stack-right-{idx}"), "▶", p, false)
                    .on_press(move |m: &mut UiModel| m.app.reorder_stack_at(idx, 1)),
            )
            .child(
                card_mini_btn(format!("card-stack-remove-{idx}"), "×", p, true)
                    .on_press(move |m: &mut UiModel| m.app.delete_clip_at(idx, now_ms())),
            )
    } else {
        let mut actions = row().gap(3.0).center_y();
        if clip.kind != ClipKind::Image {
            let secret_amber = hex_or("#f59e0b", p.accent);
            actions = actions.child(
                el().key(format!("card-secret-{idx}"))
                    .role("button")
                    .label(if is_sensitive {
                        "Bỏ đánh dấu Secret"
                    } else {
                        "Đánh dấu Secret"
                    })
                    .px(5.0)
                    .py(2.0)
                    .radius(4.0)
                    .fill(if is_sensitive {
                        rgba(0.96, 0.62, 0.04, 0.18)
                    } else {
                        p.pill
                    })
                    .border(
                        1.0,
                        if is_sensitive {
                            secret_amber
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover_fill(if is_sensitive {
                        rgba(0.96, 0.62, 0.04, 0.30)
                    } else {
                        p.pill_hover
                    })
                    .on_press(move |m: &mut UiModel| {
                        m.app.toggle_clip_secret(clip_id, now_ms());
                    })
                    .child(
                        text(if is_sensitive { "🔒" } else { "🔓" })
                            .font(TextStyle::new(10.0, 600.0))
                            .color(if is_sensitive { secret_amber } else { p.muted }),
                    ),
            );
        }
        actions
            .child(
                card_mini_btn(format!("card-pin-{idx}"), "Pin", p, false).on_press(
                    move |m: &mut UiModel, tx: &mut Tx| {
                        m.app.selected_index = idx;
                        let fx = m.app.open_pin_picker();
                        m.emit_effects(fx, tx);
                    },
                ),
            )
            .child(
                card_mini_btn(format!("card-stack-{idx}"), "+Stack", p, false).on_press(
                    move |m: &mut UiModel| {
                        m.app.selected_index = idx;
                        m.app.push_selected_to_stack(now_ms());
                    },
                ),
            )
            .child(
                card_mini_btn(format!("card-delete-{idx}"), "×", p, true)
                    .on_press(move |m: &mut UiModel| m.app.delete_clip_at(idx, now_ms())),
            )
    };

    let footer_left = if s.app.tab == QueryTab::Stack {
        truncate_chars(&clip.preview_meta, 14)
    } else {
        relative_time(clip.copied_at, now)
    };

    let pin_dots = row().gap(3.5).center_y().children(
        clip.pinboard_ids
            .iter()
            .take(3)
            .filter_map(|pid| s.app.pinboards.iter().find(|pb| pb.id == *pid))
            .map(|pb| {
                el().size(7.0, 7.0)
                    .radius(3.5)
                    .fill(hex_or(&pb.color, p.accent))
            }),
    );

    let select_badge = row()
        .key(format!("card-select-{idx}"))
        .role("button")
        .label(if let Some(n) = multi_order {
            format!("Bỏ chọn thẻ {n}")
        } else {
            "Chọn để copy gộp".to_string()
        })
        .size(18.0, 18.0)
        .center()
        .radius(4.5)
        .fill(if multi_order.is_some() {
            Color::WHITE
        } else {
            rgba(0.0, 0.0, 0.0, 0.18)
        })
        .border(
            1.0,
            if multi_order.is_some() {
                Color::WHITE
            } else {
                rgba(1.0, 1.0, 1.0, 0.55)
            },
        )
        .on_press(move |m: &mut UiModel| {
            m.app.toggle_multi_select(clip_id, now_ms());
        })
        .child(
            text(
                multi_order
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
            )
            .font(TextStyle::new(10.5, 700.0))
            .color(hc),
        );

    let header = row()
        .w_full()
        .h(if compact { 28.0 } else { 30.0 })
        .px(9.0)
        .justify_between()
        .center_y()
        .fill(hc)
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(select_badge)
                .child(
                    text(header_title)
                        .font(TextStyle::new(if compact { 11.5 } else { 12.0 }, 600.0))
                        .color(Color::WHITE),
                ),
        )
        .child(
            text(slot_badge)
                .font(TextStyle::new(if compact { 10.5 } else { 11.0 }, 500.0))
                .color(rgba(1.0, 1.0, 1.0, 0.88)),
        );

    let mut body = col()
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .px(10.0)
        .py(7.0)
        .gap(5.0)
        .role("button")
        .label(format!("Copy clip {}", idx + 1))
        .on_press(move |m: &mut UiModel, tx: &mut Tx| {
            let fx = m.app.copy_clip_at(idx, false, now_ms());
            m.emit_effects(fx, tx);
        })
        .child(card_body_preview(s, clip, p, compact));
    if let Some(ref src) = src_name {
        body = body.child(
            row()
                .w_full()
                .center_y()
                .gap(4.0)
                .child(
                    text(format!("Nguồn: {}", truncate_chars(src, 22)))
                        .font(TextStyle::new(if compact { 9.5 } else { 10.0 }, 500.0))
                        .color(p.muted),
                ),
        );
    }

    let footer = row()
        .w_full()
        .h(if compact { 28.0 } else { 30.0 })
        .px(9.0)
        .justify_between()
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
        .child(
            row()
                .gap(5.0)
                .center_y()
                .child(pin_dots)
                .child(
                    text(footer_left)
                        .font(TextStyle::new(if compact { 10.5 } else { 11.0 }, 400.0))
                        .color(p.muted),
                ),
        )
        .child(footer_actions);

    let card_shadow = if selected {
        Shadow {
            x: 0.0,
            y: 6.0,
            blur: 16.0,
            spread: 0.0,
            color: rgba(0.0, 0.0, 0.0, if p.dark { 0.42 } else { 0.16 }),
            inset: false,
        }
    } else {
        Shadow {
            x: 0.0,
            y: 2.0,
            blur: 6.0,
            spread: 0.0,
            color: rgba(0.0, 0.0, 0.0, 0.0),
            inset: false,
        }
    };

    let card = col()
        .key(format!("clip-card-{idx}"))
        .radius(radius::LG)
        .clip_rounded(radius::LG)
        .fill(p.card)
        .border(
            if multi_order.is_some() || selected {
                2.0
            } else {
                1.0
            },
            if multi_order.is_some() {
                p.success
            } else if selected {
                p.accent
            } else {
                p.border
            },
        )
        .box_shadow(card_shadow)
        .paint_order(if selected { 2 } else { 0 })
        .motion(motion::SNAPPY)
        .child(header)
        .child(body)
        .child(footer);

    match mode {
        CardMode::Wide => {
            let sized = card.w(276.0).h_full().max_h(232.0);
            if selected {
                sized.offset(0.0, -3.0).scale(1.015)
            } else {
                sized
                    .offset(0.0, 0.0)
                    .scale(1.0)
                    .hover_scale(1.008)
                    .press_scale(0.988)
            }
        }
        CardMode::Compact => {
            let sized = card.w(248.0).h_full().max_h(220.0);
            if selected {
                sized.offset(0.0, -3.0).scale(1.015)
            } else {
                sized
                    .offset(0.0, 0.0)
                    .scale(1.0)
                    .hover_scale(1.008)
                    .press_scale(0.988)
            }
        }
        CardMode::Sidebar => {
            let sized = card.w_full().h(166.0);
            if selected {
                sized.scale(1.008)
            } else {
                sized.scale(1.0).hover_scale(1.005).press_scale(0.99)
            }
        }
    }
}

fn empty_state(s: &UiModel, p: Palette) -> El {
    let has_filter = s.app.has_active_filters();
    if has_filter {
        return col()
            .key("empty-state")
            .w_full()
            .grow(1.0)
            .center()
            .gap(8.0)
            .child(
                text("Không tìm thấy mục nào khớp bộ lọc hiện tại.")
                    .font(TextStyle::new(13.0, 500.0))
                    .color(p.muted),
            )
            .child(
                action_btn("empty-clear-filters", "Xóa bộ lọc", p, false).on_press(
                    |m: &mut UiModel| {
                        m.app.clear_filters();
                        m.sync_search_edit();
                    },
                ),
            );
    }

    let (msg, sub) = if let Some(name) = s.app.active_pinboard_name() {
        (
            format!("Pinboard '{name}' đang trống."),
            "Nhấn nút Pin (hoặc Ctrl+P) trên thẻ trong History để ghim cố định vào đây — không bị xóa khi dọn lịch sử.".to_string(),
        )
    } else if s.app.tab == QueryTab::Stack {
        (
            "Paste Stack đang trống.".to_string(),
            "Nhấn +Stack (Ctrl+S) trên thẻ hoặc bật 'Tự gom copy' (Ctrl+Shift+S) để xếp hàng dán tuần tự (FIFO).".to_string(),
        )
    } else {
        (
            "Chưa có mục clipboard nào. Copy nội dung bất kỳ để bắt đầu lưu.".to_string(),
            s.app.bridge_status.label().to_string(),
        )
    };
    col()
        .key("empty-state")
        .w_full()
        .grow(1.0)
        .center()
        .gap(6.0)
        .px(20.0)
        .child(
            text(msg)
                .font(TextStyle::new(13.0, 500.0))
                .color(p.text),
        )
        .child(
            text(sub)
                .font(TextStyle::new(11.0, 400.0))
                .color(p.muted),
        )
}

fn layout_bottom_strip(s: &UiModel, p: Palette, now: i64) -> El {
    let strip_content = if s.app.clips.is_empty() {
        empty_state(s, p)
    } else {
        row()
            .key("strip-scroll")
            .w_full()
            .grow(1.0)
            .gap(12.0)
            .px(4.0)
            .py(6.0)
            .center_y()
            .scroll_x()
            .scroll_x_wheel(true)
            .scroll_edge_fade(20.0)
            .scroll_margin(44.0)
            .children(
                s.app
                    .clips
                    .iter()
                    .enumerate()
                    .map(|(i, c)| clip_card(s, i, c, p, CardMode::Wide, now)),
            )
    };

    col()
        .key("layout-bottom-strip")
        .w_full()
        .h_full()
        .fill(p.surface)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border_strong)
        .px(16.0)
        .py(8.0)
        .gap(6.0)
        .child(top_toolbar(s, p, false))
        .child(context_subbar(s, p, false))
        .child(strip_content)
        .child(
            row()
                .w_full()
                .h(18.0)
                .justify_between()
                .center_y()
                .child(
                    text("←/→ Chọn · Enter Copy · Ctrl+F Tìm · Space Quick Look · Ctrl+L Lọc · Ctrl+H Secret · Ctrl+1..9 Tab · Ctrl+Shift+P Tạm dừng")
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.muted),
                )
                .child(
                    text(format!("{} mục", s.app.clips.len()))
                        .font(TextStyle::new(11.0, 500.0))
                        .color(p.muted),
                ),
        )
}

fn preview_pane(s: &UiModel, p: Palette, now: i64, is_quick_look: bool) -> El {
    let Some(clip) = s.app.selected_clip() else {
        return col()
            .grow(1.0)
            .h_full()
            .center()
            .fill(p.card_alt)
            .child(text("Chọn một mục để xem trước").color(p.muted));
    };

    let idx = s.app.selected_index;
    let clip_id = clip.id;
    let hc = kind_color(clip.kind);
    let is_sensitive = clip.is_secret();
    let (display_text, is_masked) = display_text_for_clip(s, clip);
    let full_body: El = match clip.kind {
        ClipKind::Image => {
            let mut box_el = el()
                .key("preview-image-box")
                .w_full()
                .h_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .radius(radius::MD)
                .clip_rounded(radius::MD)
                .fill(p.card_alt)
                .border(1.0, p.border)
                .center();
            if let Some(img) = clip.image_path.as_deref().and_then(|r| s.load_image(r)) {
                box_el = box_el.pixels_fit(img.pixels(), SurfaceFit::Fit);
            } else {
                box_el = box_el.child(text(&clip.preview_meta).color(p.muted));
            }
            box_el
        }
        ClipKind::Color => {
            let raw = clip.text_content.as_deref().unwrap_or("");
            let swatch = parse_color_rgba(raw)
                .map(|[r, g, b, a]| {
                    rgba(
                        r as f32 / 255.0,
                        g as f32 / 255.0,
                        b as f32 / 255.0,
                        a as f32 / 255.0,
                    )
                })
                .unwrap_or(hc);
            col()
                .grow(1.0)
                .gap(12.0)
                .child(
                    el().w_full()
                        .h(if is_quick_look { 96.0 } else { 128.0 })
                        .radius(radius::MD)
                        .fill(swatch)
                        .border(1.0, p.border_strong),
                )
                .child(text(raw).font(TextStyle::new(18.0, 600.0).mono()).color(p.text))
        }
        ClipKind::Code => col()
            .grow(1.0)
            .w_full()
            .min_w(0.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(
                text(display_text)
                    .font(TextStyle::new(12.5, 400.0).mono().lh(18.5))
                    .wrap()
                    .color(if is_masked { p.muted } else { p.code_fg }),
            ),
        _ => col()
            .grow(1.0)
            .w_full()
            .min_w(0.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(
                text(display_text)
                    .font(TextStyle::new(13.5, 400.0).lh(20.5))
                    .wrap()
                    .color(if is_masked { p.muted } else { p.text }),
            ),
    };

    let body_frame = col()
        .key("preview-body-frame")
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .padding(if is_quick_look { 10.0 } else { 12.0 })
        .radius(radius::MD)
        .clip_rounded(radius::MD)
        .fill(p.card)
        .border(1.0, p.border)
        .child(full_body);

    let src_name =
        source_display_name(clip.source_app.as_deref(), clip.source_app_id.as_deref());
    let meta_line = match (&src_name, clip.source_app_id.as_deref()) {
        (Some(app), Some(id)) if !id.trim().is_empty() && !id.eq_ignore_ascii_case(app) => {
            format!(
                "{} · Nguồn: {} ({}) · {}",
                clip.kind.label(),
                app,
                id,
                relative_time(clip.copied_at, now)
            )
        }
        (Some(app), _) => format!(
            "{} · Nguồn: {} · {}",
            clip.kind.label(),
            app,
            relative_time(clip.copied_at, now)
        ),
        (None, _) => format!(
            "{} · Nguồn: không rõ · {}",
            clip.kind.label(),
            relative_time(clip.copied_at, now)
        ),
    };

    let mut left_actions = row()
        .gap(6.0)
        .center_y()
        .child(
            action_btn_primary(
                "preview-copy",
                if s.app.tab == QueryTab::Stack {
                    "Dán #1 ↵"
                } else {
                    "Copy ↵"
                },
                p,
                false,
                true,
            )
            .on_press(move |m: &mut UiModel, tx: &mut Tx| {
                let fx = if m.app.tab == QueryTab::Stack {
                    m.app.pop_next_stack(false, now_ms())
                } else {
                    m.app.copy_clip_at(idx, false, now_ms())
                };
                m.emit_effects(fx, tx);
            }),
        )
        .child(
            action_btn("preview-plain", "Plain", p, false).on_press(
                move |m: &mut UiModel, tx: &mut Tx| {
                    let fx = if m.app.tab == QueryTab::Stack {
                        m.app.pop_next_stack(true, now_ms())
                    } else {
                        m.app.copy_clip_at(idx, true, now_ms())
                    };
                    m.emit_effects(fx, tx);
                },
            ),
        )
        .child(
            action_btn("preview-pin", "Pin", p, false).on_press(|m: &mut UiModel, tx: &mut Tx| {
                let fx = m.app.open_pin_picker();
                m.emit_effects(fx, tx);
            }),
        );

    if s.app.tab == QueryTab::Stack {
        left_actions = left_actions
            .child(
                action_btn("stack-up", "▲", p, false)
                    .on_press(|m: &mut UiModel| m.app.reorder_selected_stack(-1)),
            )
            .child(
                action_btn("stack-down", "▼", p, false)
                    .on_press(|m: &mut UiModel| m.app.reorder_selected_stack(1)),
            );
    } else {
        left_actions = left_actions.child(
            action_btn("preview-add-stack", "+Stack", p, false).on_press(|m: &mut UiModel| {
                m.app.push_selected_to_stack(now_ms());
            }),
        );
    }

    let delete_label = match s.app.tab {
        QueryTab::Stack => "Gỡ",
        QueryTab::Pinboard(_) => "Bỏ ghim",
        QueryTab::History => "Del",
    };

    let actions = row()
        .w_full()
        .pt(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
        .justify_between()
        .center_y()
        .child(left_actions)
        .child(
            action_btn("preview-delete", delete_label, p, true)
                .on_press(|m: &mut UiModel| m.app.delete_selected(now_ms())),
        );

    let mut header_right = row()
        .gap(6.0)
        .center_y();
    if clip.kind != ClipKind::Image {
        let secret_amber = hex_or("#f59e0b", p.accent);
        header_right = header_right.child(
            pill_button_h(
                "preview-secret-toggle",
                if is_sensitive { "🔒 Secret" } else { "🔓 Secret" },
                is_sensitive,
                secret_amber,
                p,
                22.0,
                10.5,
            )
            .on_press(move |m: &mut UiModel| m.app.toggle_clip_secret(clip_id, now_ms())),
        );
    }
    if is_sensitive && s.app.settings.auto_mask {
        header_right = header_right.child(
            pill_button_h(
                "preview-reveal-toggle",
                if is_masked { "🔒 Hiện" } else { "Che lại" },
                !is_masked,
                p.accent,
                p,
                22.0,
                10.5,
            )
            .on_press(move |m: &mut UiModel| m.app.toggle_reveal(clip_id)),
        );
    }
    header_right = header_right.child(
        text(&clip.preview_meta)
            .font(TextStyle::new(10.5, 400.0))
            .color(p.muted),
    );
    if is_quick_look {
        header_right = header_right.child(
            el().key("quick-look-close")
                .role("button")
                .label("Đóng Quick Look")
                .size(22.0, 22.0)
                .center()
                .radius(999.0)
                .fill(p.pill)
                .hover_fill(p.pill_hover)
                .on_press(|m: &mut UiModel, tx: &mut Tx| {
                    let fx = m.app.handle_key(ActionKey::Escape, now_ms());
                    m.emit_effects(fx, tx);
                })
                .child(text("×").font(TextStyle::new(13.0, 600.0)).color(p.muted)),
        );
    }

    col()
        .key("preview-pane")
        .w_full()
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.card_alt)
        .px(14.0)
        .py(if is_quick_look { 10.0 } else { 12.0 })
        .gap(8.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(el().size(9.0, 9.0).radius(4.5).fill(hc))
                        .child(text(meta_line).font(TextStyle::new(12.0, 600.0)).color(p.muted)),
                )
                .child(header_right),
        )
        .child(body_frame)
        .child(actions)
}

fn layout_spotlight(s: &UiModel, p: Palette, now: i64) -> El {
    let list_col = if s.app.clips.is_empty() {
        empty_state(s, p)
    } else {
        col()
            .key("spotlight-list")
            .w_full()
            .grow(1.0)
            .gap(4.0)
            .padding(8.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(14.0)
            .scroll_margin(16.0)
            .children(s.app.clips.iter().enumerate().map(|(i, c)| {
                let selected = i == s.app.selected_index;
                let multi_order = s.app.multi_select_order(c.id);
                let clip_id = c.id;
                let (shown, is_masked) = display_text_for_clip(s, c);
                let title = match c.kind {
                    ClipKind::Image | ClipKind::File => c.preview_meta.clone(),
                    _ => {
                        let line = truncate_chars(&shown.replace('\n', " "), 28);
                        if is_masked {
                            format!("🔒 {line}")
                        } else {
                            line
                        }
                    }
                };
                let pin_dots = row().gap(2.5).center_y().children(
                    c.pinboard_ids
                        .iter()
                        .take(3)
                        .filter_map(|pid| s.app.pinboards.iter().find(|pb| pb.id == *pid))
                        .map(|pb| {
                            el().size(5.5, 5.5)
                                .radius(3.0)
                                .fill(hex_or(&pb.color, p.accent))
                        }),
                );
                let src_short = source_display_name(
                    c.source_app.as_deref(),
                    c.source_app_id.as_deref(),
                )
                .map(|a| truncate_chars(&a, 10));
                let right_meta = if s.app.tab == QueryTab::Stack {
                    format!("#{}", i + 1)
                } else if i < 9 {
                    match src_short {
                        Some(src) => format!("{src} · Alt+{}", i + 1),
                        None => format!("Alt+{}", i + 1),
                    }
                } else {
                    src_short.unwrap_or_else(|| relative_time(c.copied_at, now))
                };
                row()
                    .key(format!("sp-row-{i}"))
                    .w_full()
                    .h(42.0)
                    .px(12.0)
                    .gap(8.0)
                    .center_y()
                    .justify_between()
                    .radius(radius::MD)
                    .fill(if selected {
                        p.accent_soft
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover_fill(if selected { p.accent_soft } else { p.pill })
                    .border(
                        1.0,
                        if multi_order.is_some() {
                            p.success
                        } else if selected {
                            p.accent
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .role("button")
                    .label(title.clone())
                    .motion(motion::SNAPPY)
                    .press_scale(0.992)
                    .on_press(move |m: &mut UiModel, tx: &mut Tx| {
                        if m.app.selected_index == i {
                            let fx = m.app.copy_clip_at(i, false, now_ms());
                            m.emit_effects(fx, tx);
                        } else {
                            m.app.selected_index = i;
                            m.scroll_selected_into_view(tx);
                        }
                    })
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .grow(1.0)
                            .child(
                                row()
                                    .key(format!("sp-select-{i}"))
                                    .role("button")
                                    .label(if let Some(n) = multi_order {
                                        format!("Bỏ chọn mục {n}")
                                    } else {
                                        "Chọn để copy gộp".to_string()
                                    })
                                    .size(18.0, 18.0)
                                    .center()
                                    .radius(4.5)
                                    .fill(if multi_order.is_some() {
                                        p.success
                                    } else {
                                        Color::TRANSPARENT
                                    })
                                    .border(
                                        1.0,
                                        if multi_order.is_some() {
                                            p.success
                                        } else {
                                            p.border_strong
                                        },
                                    )
                                    .on_press(move |m: &mut UiModel| {
                                        m.app.toggle_multi_select(clip_id, now_ms());
                                    })
                                    .child(
                                        text(
                                            multi_order
                                                .map(|n| n.to_string())
                                                .unwrap_or_default(),
                                        )
                                        .font(TextStyle::new(10.0, 700.0))
                                        .color(Color::WHITE),
                                    ),
                            )
                            .child(el().size(9.0, 9.0).radius(4.5).fill(kind_color(c.kind)))
                            .child(
                                text(title)
                                    .font(TextStyle::new(
                                        13.0,
                                        if selected { 600.0 } else { 400.0 },
                                    ))
                                    .color(p.text),
                            ),
                    )
                    .child(
                        row()
                            .gap(5.0)
                            .center_y()
                            .child(pin_dots)
                            .child(
                                text(right_meta)
                                    .font(TextStyle::new(11.0, 500.0))
                                    .color(p.muted),
                            ),
                    )
            }))
    };

    col()
        .key("layout-spotlight")
        .w_full()
        .h_full()
        .fill(p.surface)
        .radius(14.0)
        .clip_rounded(14.0)
        .border(1.0, p.border_strong)
        .child(
            col()
                .w_full()
                .px(14.0)
                .py(8.0)
                .gap(6.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], p.border)
                .child(top_toolbar(s, p, true))
                .child(context_subbar(s, p, true)),
        )
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(
                    col()
                        .w(380.0)
                        .h_full()
                        .min_h(0.0)
                        .border_sides([0.0, 1.0, 0.0, 0.0], p.border)
                        .child(list_col),
                )
                .child(preview_pane(s, p, now, false)),
        )
        .child(
            row()
                .w_full()
                .h(26.0)
                .px(14.0)
                .justify_between()
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
                .child(
                    text("↑/↓ Chọn · Enter Copy · Ctrl+F Tìm · Alt+1..9 Nhanh · Ctrl+H Secret · Ctrl+1..9 Tab · Ctrl+Shift+L Lọc Secret")
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.muted),
                )
                .child(
                    text(format!("{} mục", s.app.clips.len()))
                        .font(TextStyle::new(11.0, 500.0))
                        .color(p.muted),
                ),
        )
}

fn quick_look_drawer(
    s: &UiModel,
    p: Palette,
    now: i64,
    width: Option<f32>,
    height: Option<f32>,
    fill_row: bool,
) -> El {
    let inner = preview_pane(s, p, now, true);
    let mut drawer = col()
        .key("quick-look-drawer")
        .min_w(0.0)
        .min_h(0.0)
        .radius(radius::LG)
        .clip_rounded(radius::LG)
        .border(1.0, p.accent)
        .fill(p.surface)
        .box_shadow(Shadow {
            x: 0.0,
            y: 12.0,
            blur: 28.0,
            spread: 0.0,
            color: rgba(0.0, 0.0, 0.0, if p.dark { 0.45 } else { 0.18 }),
            inset: false,
        })
        .motion(motion::SNAPPY)
        .transition(
            Transition::scale(0.96)
                .combined(Transition::offset(0.0, 8.0))
                .combined(Transition::opacity()),
        )
        .transition_motion(
            Curve::tween(0.16, Easing::EASE_OUT),
            Curve::tween(0.11, Easing::EASE_IN),
        )
        .child(inner);
    if fill_row {
        return drawer.grow(1.0).h_full();
    }
    drawer = match width {
        Some(w) => drawer.w(w),
        None => drawer.w_full(),
    };
    match height {
        Some(h) => drawer.h(h),
        None => drawer.grow(1.0),
    }
}

fn sidebar_toolbar(s: &UiModel, p: Palette) -> El {
    let mut tabs = row()
        .w_full()
        .gap(5.0)
        .center_y()
        .scroll_x()
        .scroll_x_wheel(true)
        .child(
            pill_button_h(
                "tab-history",
                "History",
                s.app.tab == QueryTab::History,
                p.accent,
                p,
                26.0,
                11.0,
            )
            .on_press(|m: &mut UiModel| m.app.set_tab(QueryTab::History)),
        )
        .child(el().w(1.0).h(16.0).mx(1.0).fill(p.border_strong));

    for pb in &s.app.pinboards {
        let id = pb.id;
        let active = s.app.tab == QueryTab::Pinboard(id);
        let accent = hex_or(&pb.color, p.accent);
        let label = if pb.count > 0 {
            format!("{} ({})", pb.name, pb.count)
        } else {
            pb.name.clone()
        };
        tabs = tabs.child(
            dot_pill_button(
                format!("tab-pinboard-{id}"),
                label,
                accent,
                active,
                accent,
                None,
                None,
                p,
            )
            .on_press(move |m: &mut UiModel| m.app.set_tab(QueryTab::Pinboard(id))),
        );
    }

    let stack_label = if s.app.stack_recording {
        format!("● Stack ({})", s.app.counts.2)
    } else {
        format!("Stack ({})", s.app.counts.2)
    };
    let stack_accent = if s.app.stack_recording {
        p.danger
    } else {
        hex_or("#6366f1", p.accent)
    };

    tabs = tabs
        .child(
            row()
                .key("pinboard-add-btn")
                .role("button")
                .label("Tạo hoặc quản lý Pinboard")
                .size(26.0, 26.0)
                .center()
                .radius(999.0)
                .fill(p.pill)
                .hover_fill(p.pill_hover)
                .border(1.0, p.border)
                .on_press(|m: &mut UiModel, tx: &mut Tx| {
                    let fx = m.app.open_pin_picker();
                    m.emit_effects(fx, tx);
                })
                .child(text("+").font(TextStyle::new(14.0, 600.0)).color(p.muted)),
        )
        .child(
            pill_button_h(
                "tab-stack",
                stack_label,
                s.app.tab == QueryTab::Stack,
                stack_accent,
                p,
                26.0,
                11.0,
            )
            .on_press(|m: &mut UiModel| m.app.set_tab(QueryTab::Stack)),
        );

    let pause_btn = if s.app.settings.paused {
        pill_button_h("pause-btn", "⏸", true, p.danger, p, 30.0, 12.0)
    } else {
        dot_pill_button(
            "pause-btn",
            "Ghi",
            p.success,
            false,
            p.success,
            Some(rgba(0.06, 0.72, 0.51, if p.dark { 0.14 } else { 0.10 })),
            Some(rgba(0.06, 0.72, 0.51, if p.dark { 0.35 } else { 0.28 })),
            p,
        )
    }
    .on_press(|m: &mut UiModel, tx: &mut Tx| {
        let fx = m.app.toggle_paused();
        m.emit_effects(fx, tx);
    });

    let mut top_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(search_bar(s, p, None, true))
        .child(pause_btn);
    if let UpdateStatus::Available(ref info) = s.app.update_status {
        top_row = top_row.child(
            pill_button_h(
                "update-available-pill",
                format!("↑ v{}", info.latest_version),
                true,
                p.success,
                p,
                28.0,
                11.0,
            )
            .on_press(|m: &mut UiModel, tx: &mut Tx| {
                if !m.app.settings_open {
                    let fx = m.app.handle_key(ActionKey::OpenSettings, now_ms());
                    m.emit_effects(fx, tx);
                }
            }),
        );
    }
    let top_row = top_row.child(
        row()
            .key("settings-btn")
            .role("button")
            .label("Settings")
            .size(30.0, 30.0)
            .center()
            .radius(999.0)
            .fill(if s.app.settings_open {
                p.accent
            } else {
                p.pill
            })
            .hover_fill(if s.app.settings_open {
                p.accent
            } else {
                p.pill_hover
            })
            .border(1.0, p.border)
            .on_press(|m: &mut UiModel, tx: &mut Tx| {
                let fx = m.app.handle_key(ActionKey::OpenSettings, now_ms());
                m.emit_effects(fx, tx);
            })
            .child(
                text("⚙")
                    .font(TextStyle::new(15.0, 500.0))
                    .color(if s.app.settings_open {
                        Color::WHITE
                    } else {
                        p.text
                    }),
            ),
    );

    let subbar_row = row()
        .w_full()
        .scroll_x()
        .scroll_x_wheel(true)
        .child(context_subbar(s, p, true));

    col()
        .w_full()
        .gap(6.0)
        .child(top_row)
        .child(tabs)
        .child(subbar_row)
}

fn layout_floating_dock(s: &UiModel, p: Palette, now: i64) -> El {
    let edge = s.app.settings.dock_edge;

    if edge.is_vertical() {
        let cards = if s.app.clips.is_empty() {
            empty_state(s, p)
        } else {
            col()
                .key("dock-scroll")
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .gap(8.0)
                .px(4.0)
                .py(4.0)
                .scroll(ScrollSpec::default())
                .scroll_edge_fade(14.0)
                .scroll_margin(16.0)
                .children(
                    s.app
                        .clips
                        .iter()
                        .enumerate()
                        .map(|(i, c)| clip_card(s, i, c, p, CardMode::Sidebar, now)),
                )
        };

        let mut dock = col()
            .h_full()
            .min_h(0.0)
            .px(12.0)
            .py(10.0)
            .gap(8.0)
            .radius(18.0)
            .clip_rounded(18.0)
            .fill(p.surface)
            .border(1.0, p.border_strong)
            .child(sidebar_toolbar(s, p))
            .child(cards)
            .child(
                row()
                    .w_full()
                    .h(18.0)
                    .justify_between()
                    .center_y()
                    .child(
                        text("↑/↓ Chọn · Enter Copy · Space Xem")
                            .font(TextStyle::new(11.0, 400.0))
                            .color(p.muted),
                    )
                    .child(
                        text(format!("{} mục", s.app.clips.len()))
                            .font(TextStyle::new(11.0, 500.0))
                            .color(p.muted),
                    ),
            );
        dock = if s.app.quick_look {
            dock.w(388.0)
        } else {
            dock.w_full()
        };

        let root = row()
            .key("layout-floating-dock")
            .w_full()
            .h_full()
            .fill(Color::TRANSPARENT)
            .px(6.0)
            .py(4.0)
            .gap(8.0);
        return if edge == DockEdge::Left {
            let mut r = root.child(dock);
            if s.app.quick_look {
                r = r.child(quick_look_drawer(s, p, now, None, None, true));
            }
            r
        } else {
            let mut r = root;
            if s.app.quick_look {
                r = r.child(quick_look_drawer(s, p, now, None, None, true));
            }
            r.child(dock)
        };
    }

    let cards = if s.app.clips.is_empty() {
        empty_state(s, p)
    } else {
        row()
            .key("dock-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(10.0)
            .px(4.0)
            .py(6.0)
            .center_y()
            .scroll_x()
            .scroll_x_wheel(true)
            .scroll_edge_fade(20.0)
            .scroll_margin(44.0)
            .children(
                s.app
                    .clips
                    .iter()
                    .enumerate()
                    .map(|(i, c)| clip_card(s, i, c, p, CardMode::Compact, now)),
            )
    };

    let dock_grow = if s.app.quick_look { 1.15 } else { 1.0 };
    let dock = col()
        .w_full()
        .grow(dock_grow)
        .min_w(0.0)
        .min_h(0.0)
        .px(14.0)
        .py(8.0)
        .gap(6.0)
        .radius(18.0)
        .clip_rounded(18.0)
        .fill(p.surface)
        .border(1.0, p.border_strong)
        .child(top_toolbar(s, p, true))
        .child(context_subbar(s, p, true))
        .child(cards)
        .child(
            row()
                .w_full()
                .h(18.0)
                .justify_between()
                .center_y()
                .child(
                    text("Space: Quick Look · Enter: Copy · Ctrl+F: Tìm · Ctrl+H: Secret · Ctrl+1..9: Tab")
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.muted),
                )
                .child(
                    text(format!("{} mục", s.app.clips.len()))
                        .font(TextStyle::new(11.0, 500.0))
                        .color(p.muted),
                ),
        );

    let mut root = col()
        .key("layout-floating-dock")
        .w_full()
        .h_full()
        .fill(Color::TRANSPARENT)
        .px(6.0)
        .py(4.0)
        .gap(8.0)
        .items_center();
    if edge == DockEdge::Top {
        root = root.justify_start().child(dock);
        if s.app.quick_look {
            root = root.child(quick_look_drawer(s, p, now, None, None, false));
        }
        root
    } else {
        root = root.justify_end();
        if s.app.quick_look {
            root = root.child(quick_look_drawer(s, p, now, None, None, false));
        }
        root.child(dock)
    }
}

fn modal_radius(layout: LayoutKind) -> f32 {
    match layout {
        LayoutKind::BottomStrip => 0.0,
        LayoutKind::Spotlight => 14.0,
        LayoutKind::FloatingDock => 18.0,
    }
}

fn settings_modal(s: &UiModel, p: Palette) -> El {
    let layout_cards = row().gap(8.0).children(
        [
            (LayoutKind::BottomStrip, "Bottom Strip", "Paste macOS style"),
            (LayoutKind::Spotlight, "Spotlight", "List + live preview"),
            (
                LayoutKind::FloatingDock,
                "Floating Dock",
                "Compact + Quick Look",
            ),
        ]
        .into_iter()
        .map(|(layout, title, desc)| {
            let active = s.app.settings.layout == layout;
            col()
                .key(format!("pick-layout-{}", layout.as_str()))
                .role("button")
                .hit()
                .label(title)
                .grow(1.0)
                .padding(10.0)
                .gap(4.0)
                .radius(radius::MD)
                .fill(if active { p.accent_soft } else { p.card_alt })
                .border(
                    if active { 2.0 } else { 1.0 },
                    if active { p.accent } else { p.border },
                )
                .on_press(move |m: &mut UiModel, tx: &mut Tx| {
                    let fx = m.app.set_layout(layout);
                    m.emit_effects(fx, tx);
                })
                .child(text(title).font(TextStyle::new(13.0, 600.0)).color(p.text))
                .child(text(desc).font(TextStyle::new(11.5, 400.0)).color(p.muted))
        }),
    );

    let dock_edge_row = row().gap(6.0).children(
        [
            DockEdge::Bottom,
            DockEdge::Top,
            DockEdge::Left,
            DockEdge::Right,
        ]
        .into_iter()
        .map(|edge| {
            pill_button(
                format!("dock-edge-{}", edge.as_str()),
                edge.label(),
                s.app.settings.dock_edge == edge,
                p.accent,
                p,
            )
            .on_press(move |m: &mut UiModel, tx: &mut Tx| {
                let fx = m.app.set_dock_edge(edge);
                m.emit_effects(fx, tx);
            })
        }),
    );

    let theme_row = row().gap(6.0).children(
        [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light]
            .into_iter()
            .map(|mode| {
                pill_button(
                    format!("pick-theme-{}", mode.as_str()),
                    mode.label(),
                    s.app.settings.theme == mode,
                    p.accent,
                    p,
                )
                .on_press(move |m: &mut UiModel| m.app.set_theme(mode))
            }),
    );

    let history_row = row().gap(6.0).children(MAX_HISTORY_CHOICES.into_iter().map(|n| {
        pill_button(
            format!("pick-max-{n}"),
            n.to_string(),
            s.app.settings.max_history == n,
            p.accent,
            p,
        )
        .on_press(move |m: &mut UiModel| m.app.set_max_history(n))
    }));

    let auto_paste_label = if s.app.ext_can_paste {
        "Tự động dán (GNOME)".to_string()
    } else if s.app.ydotool_ok && ydotool_socket_ready() {
        "Tự động dán (ydotool)".to_string()
    } else if s.app.ydotool_ok {
        "Tự động dán (chờ đăng nhập lại)".to_string()
    } else {
        "Tự động dán (Not installed)".to_string()
    };
    let auto_paste_row = row()
        .gap(6.0)
        .center_y()
        .child(
            pill_button(
                "autopaste-off",
                "Tắt (Chỉ copy)",
                s.app.settings.auto_paste == AutoPasteMode::Off,
                p.accent,
                p,
            )
            .on_press(|m: &mut UiModel| m.app.set_auto_paste(AutoPasteMode::Off)),
        )
        .child(
            pill_button(
                "autopaste-ydotool",
                auto_paste_label,
                s.app.settings.auto_paste == AutoPasteMode::Ydotool,
                p.accent,
                p,
            )
            .on_press(|m: &mut UiModel| m.app.set_auto_paste(AutoPasteMode::Ydotool)),
        );

    let clear_label = if s.app.confirm_clear_history {
        "Confirm clear unpinned?"
    } else {
        "Clear unpinned history"
    };
    let (total, pinned, stack_n) = s.app.counts;
    let bridge_color = match s.app.bridge_status {
        crate::state::BridgeStatus::Unavailable => p.danger,
        _ => p.success,
    };

    let body = col()
        .w_full()
        .grow(1.0)
        .scroll(ScrollSpec::default())
        .gap(9.0)
        .child(
            col()
                .gap(5.0)
                .child(text("Layout").font(TextStyle::new(12.5, 600.0)).color(p.muted))
                .child(layout_cards),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    text("Vị trí Floating Dock")
                        .font(TextStyle::new(12.5, 600.0))
                        .color(p.muted),
                )
                .child(dock_edge_row),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(text("Theme").font(TextStyle::new(12.5, 600.0)).color(p.muted))
                .child(theme_row),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    text("Max history (unpinned)")
                        .font(TextStyle::new(12.5, 600.0))
                        .color(p.muted),
                )
                .child(history_row),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    text("Auto-paste")
                        .font(TextStyle::new(12.5, 600.0))
                        .color(p.muted),
                )
                .child(auto_paste_row),
        )
        .child(
            col()
                .gap(6.0)
                .child(
                    row()
                        .justify_between()
                        .center_y()
                        .child(
                            text("Phím tắt mở nhanh")
                                .font(TextStyle::new(12.5, 600.0))
                                .color(p.muted),
                        )
                        .child(row().gap(6.0).children(PRESET_BINDINGS.iter().map(
                            |(id, label, binding)| {
                                let binding_owned = (*binding).to_string();
                                pill_button(
                                    format!("shortcut-preset-{id}"),
                                    *label,
                                    s.shortcut_binding.eq_ignore_ascii_case(binding),
                                    p.accent,
                                    p,
                                )
                                .on_press(move |m: &mut UiModel| {
                                    m.apply_shortcut_input(&binding_owned, now_ms());
                                })
                            },
                        ))),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text_input(&s.shortcut_edit, TextStyle::new(11.5, 400.0))
                                .key("shortcut-binding-input")
                                .label("Global shortcut binding")
                                .placeholder("Tùy chỉnh (vd: Alt+V, Ctrl+Alt+C)...", p.muted)
                                .color(p.text)
                                .grow(1.0)
                                .h(30.0)
                                .px(9.0)
                                .py(6.0)
                                .radius(radius::SM)
                                .fill(p.card_alt)
                                .border(1.0, p.border)
                                .on_edit(|m: &mut UiModel| &mut m.shortcut_edit)
                                .on_submit(|m: &mut UiModel, _| {
                                    let raw = m.shortcut_edit.text.clone();
                                    m.apply_shortcut_input(&raw, now_ms());
                                }),
                        )
                        .child(
                            action_btn("shortcut-apply-btn", "Áp dụng", p, false).on_press(
                                |m: &mut UiModel| {
                                    let raw = m.shortcut_edit.text.clone();
                                    m.apply_shortcut_input(&raw, now_ms());
                                },
                            ),
                        ),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(16.0)
                .justify_between()
                .center_y()
                .child(
                    row()
                        .grow(1.0)
                        .justify_between()
                        .center_y()
                        .child(
                            text("Khởi động cùng máy")
                                .font(TextStyle::new(12.0, 600.0))
                                .color(p.muted),
                        )
                        .child(
                            pill_button(
                                "autostart-toggle",
                                if s.autostart_enabled {
                                    "Đang bật"
                                } else {
                                    "Đang tắt"
                                },
                                s.autostart_enabled,
                                p.success,
                                p,
                            )
                            .on_press(|m: &mut UiModel| {
                                let target = !m.autostart_enabled;
                                if let Some(ref toggle_fn) = m.autostart_toggle {
                                    match toggle_fn(target) {
                                        Ok(actual) => {
                                            m.autostart_enabled = actual;
                                            m.app.set_toast(
                                                if actual {
                                                    "Đã bật tự khởi động cùng máy"
                                                } else {
                                                    "Đã tắt tự khởi động cùng máy"
                                                },
                                                now_ms(),
                                            );
                                        }
                                        Err(err) => {
                                            m.app.set_toast(
                                                format!("Lỗi autostart: {err}"),
                                                now_ms(),
                                            );
                                        }
                                    }
                                } else {
                                    m.autostart_enabled = target;
                                }
                            }),
                        ),
                )
                .child(
                    row()
                        .grow(1.0)
                        .justify_between()
                        .center_y()
                        .child(
                            text("Tự động che nhạy cảm")
                                .font(TextStyle::new(12.0, 600.0))
                                .color(p.muted),
                        )
                        .child(
                            pill_button(
                                "auto-mask-toggle",
                                if s.app.settings.auto_mask {
                                    "Đang bật"
                                } else {
                                    "Đang tắt"
                                },
                                s.app.settings.auto_mask,
                                p.success,
                                p,
                            )
                            .on_press(|m: &mut UiModel| {
                                let next = !m.app.settings.auto_mask;
                                m.app.set_auto_mask(next);
                            }),
                        ),
                ),
        )
        .child({
            let (status_text, status_color) = match &s.app.update_status {
                UpdateStatus::Idle => (format!("ClipRune v{CURRENT_VERSION}"), p.muted),
                UpdateStatus::Checking => ("Đang kiểm tra bản cập nhật...".to_string(), p.muted),
                UpdateStatus::UpToDate { .. } => (
                    format!("ClipRune v{CURRENT_VERSION} · Đã mới nhất"),
                    p.success,
                ),
                UpdateStatus::Available(info) => (
                    format!(
                        "Có bản v{} ({} · {})",
                        info.latest_version,
                        info.method.label(),
                        format_bytes(info.download_size as usize)
                    ),
                    p.success,
                ),
                UpdateStatus::Applying { version, stage } => {
                    (format!("Đang cập nhật v{version}: {stage}"), p.accent)
                }
                UpdateStatus::Restarting { version, .. } => (
                    format!("Đã cập nhật v{version} · Đang khởi động lại..."),
                    p.success,
                ),
                UpdateStatus::Error(msg) => (
                    format!("Lỗi cập nhật: {}", truncate_chars(msg, 44)),
                    p.danger,
                ),
            };
            let action_el = match s.app.update_status.clone() {
                UpdateStatus::Available(info) => {
                    action_btn_primary("update-apply-btn", "Cập nhật ngay", p, false, true)
                        .on_press(move |m: &mut UiModel| {
                            if let Some(ref apply_fn) = m.update_apply {
                                m.app.update_status = UpdateStatus::Applying {
                                    version: info.latest_version.clone(),
                                    stage: "Chuẩn bị...".to_string(),
                                };
                                apply_fn(info.clone());
                            }
                        })
                }
                UpdateStatus::Checking
                | UpdateStatus::Applying { .. }
                | UpdateStatus::Restarting { .. } => {
                    pill_button("update-busy-pill", "Đang xử lý...", false, p.accent, p)
                }
                _ => pill_button("update-check-btn", "Kiểm tra", false, p.accent, p).on_press(
                    |m: &mut UiModel| {
                        m.app.update_status = UpdateStatus::Checking;
                        if let Some(ref check_fn) = m.update_check {
                            check_fn();
                        }
                    },
                ),
            };
            col()
                .gap(8.0)
                .padding(10.0)
                .radius(radius::MD)
                .fill(p.card_alt)
                .border(1.0, p.border)
                .child(
                    row()
                        .justify_between()
                        .center_y()
                        .gap(8.0)
                        .child(
                            col()
                                .gap(2.0)
                                .grow(1.0)
                                .min_w(0.0)
                                .child(
                                    text("Phiên bản & Cập nhật")
                                        .font(TextStyle::new(12.0, 600.0))
                                        .color(p.muted),
                                )
                                .child(
                                    text(status_text)
                                        .font(TextStyle::new(11.0, 500.0))
                                        .color(status_color),
                                ),
                        )
                        .child(
                            row()
                                .gap(6.0)
                                .center_y()
                                .child(
                                    pill_button(
                                        "update-changelog-btn",
                                        "Changelog ↗",
                                        false,
                                        p.accent,
                                        p,
                                    )
                                    .on_press(|m: &mut UiModel| {
                                        let url = m.app.update_status.changelog_url(DEFAULT_REPO);
                                        if let Some(ref open_fn) = m.open_url {
                                            open_fn(url);
                                        }
                                    }),
                                )
                                .child(action_el),
                        ),
                )
                .child(
                    row()
                        .justify_between()
                        .center_y()
                        .pt(6.0)
                        .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
                        .child(
                            text("Tự động cập nhật (opt-in)")
                                .font(TextStyle::new(11.5, 500.0))
                                .color(p.muted),
                        )
                        .child(
                            pill_button(
                                "auto-update-toggle",
                                if s.app.settings.auto_update {
                                    "Đang bật"
                                } else {
                                    "Đang tắt"
                                },
                                s.app.settings.auto_update,
                                p.success,
                                p,
                            )
                            .on_press(|m: &mut UiModel| {
                                let next = !m.app.settings.auto_update;
                                m.app.set_auto_update(next);
                                m.app.set_toast(
                                    if next {
                                        "Đã bật tự động cập nhật ngầm"
                                    } else {
                                        "Đã tắt tự động cập nhật ngầm"
                                    },
                                    now_ms(),
                                );
                            }),
                        ),
                )
        })
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    text(format!("Bridge: {}", s.app.bridge_status.label()))
                        .font(TextStyle::new(11.0, 500.0))
                        .color(bridge_color),
                )
                .child(
                    pill_button(
                        "settings-pause-toggle",
                        if s.app.settings.paused {
                            "Resume recording"
                        } else {
                            "Pause recording"
                        },
                        s.app.settings.paused,
                        p.danger,
                        p,
                    )
                    .on_press(|m: &mut UiModel, tx: &mut Tx| {
                        let fx = m.app.toggle_paused();
                        m.emit_effects(fx, tx);
                    }),
                ),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .padding(8.0)
                .radius(radius::MD)
                .fill(p.card_alt)
                .border(1.0, p.border)
                .child(
                    text(truncate_chars(&s.shortcut_cmd, 48))
                        .font(TextStyle::new(10.5, 400.0).mono())
                        .color(p.text),
                )
                .child(
                    action_btn("copy-shortcut-btn", "Copy Shortcut", p, false).on_press(
                        |m: &mut UiModel, tx: &mut Tx| {
                            let cmd = m.shortcut_cmd.clone();
                            m.app.set_toast("Đã copy lệnh shortcut", now_ms());
                            m.emit_effects(vec![UiEffect::CopyText(cmd)], tx);
                        },
                    ),
                ),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    text(format!("Lưu {total} mục · {pinned} pinned · {stack_n} in Stack"))
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.muted),
                )
                .child(
                    action_btn("clear-history-btn", clear_label, p, true)
                        .on_press(|m: &mut UiModel| m.app.clear_history_step(now_ms())),
                ),
        );

    let sheet = col()
        .key("settings-modal")
        .w(640.0)
        .h_full()
        .max_h(576.0)
        .padding(16.0)
        .gap(12.0)
        .radius(16.0)
        .clip_rounded(16.0)
        .fill(p.surface)
        .border(1.0, p.border_strong)
        .motion(motion::SNAPPY)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text("Settings — ClipRune")
                        .font(TextStyle::new(15.5, 600.0))
                        .color(p.text),
                )
                .child(
                    action_btn("settings-close", "Close", p, false).on_press(
                        |m: &mut UiModel, tx: &mut Tx| {
                            let fx = m.app.close_settings();
                            m.emit_effects(fx, tx);
                        },
                    ),
                ),
        )
        .child(body);

    el().key("settings-backdrop")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .hit()
        .py(12.0)
        .px(16.0)
        .radius(modal_radius(s.app.settings.layout))
        .fill(rgba(0.0, 0.0, 0.0, if p.dark { 0.72 } else { 0.42 }))
        .center()
        .child(sheet)
}

fn pin_picker_modal(s: &UiModel, p: Palette) -> El {
    let selected_id = s.app.selected_clip().map(|c| c.id);
    let current_pins = s
        .app
        .selected_clip()
        .map(|c| c.pinboard_ids.clone())
        .unwrap_or_default();

    let board_rows = col()
        .max_h(190.0)
        .scroll(ScrollSpec::default())
        .gap(5.0)
        .children(s.app.pinboards.iter().map(|pb| {
            let pb_id = pb.id;
            let pb_name = pb.name.clone();
            let pb_color = pb.color.clone();
            let pinned = current_pins.contains(&pb_id);
            let accent = hex_or(&pb.color, p.accent);
            row()
                .key(format!("pin-row-{pb_id}"))
                .w_full()
                .h(38.0)
                .px(10.0)
                .gap(6.0)
                .justify_between()
                .center_y()
                .radius(radius::MD)
                .fill(if pinned { p.accent_soft } else { p.card_alt })
                .border(1.0, if pinned { accent } else { p.border })
                .child(
                    row()
                        .key(format!("pin-toggle-{pb_id}"))
                        .role("button")
                        .label(pb.name.clone())
                        .grow(1.0)
                        .gap(8.0)
                        .center_y()
                        .on_press(move |m: &mut UiModel| {
                            if let Some(cid) = selected_id {
                                let _ = m.app.toggle_pin(cid, pb_id, now_ms());
                            }
                        })
                        .child(el().size(9.0, 9.0).radius(4.5).fill(accent))
                        .child(text(&pb.name).font(TextStyle::new(13.0, 500.0)).color(p.text))
                        .children(selected_id.map(|_| {
                            text(if pinned { "Pinned" } else { "+ Pin" })
                                .font(TextStyle::new(10.5, 600.0))
                                .color(if pinned { accent } else { p.muted })
                        })),
                )
                .child(
                    row()
                        .gap(4.0)
                        .center_y()
                        .child(
                            action_btn(format!("pin-rename-start-{pb_id}"), "Edit", p, false)
                                .on_press(move |m: &mut UiModel| {
                                    m.editing_pinboard_id = Some(pb_id);
                                    m.pinboard_edit.replace_text(&pb_name);
                                    m.new_pinboard_color = pb_color.clone();
                                }),
                        )
                        .child(
                            action_btn(format!("pin-delete-{pb_id}"), "Del", p, true)
                                .on_press(move |m: &mut UiModel| {
                                    if m.editing_pinboard_id == Some(pb_id) {
                                        m.editing_pinboard_id = None;
                                    }
                                    if let Err(err) = m.app.delete_pinboard(pb_id) {
                                        m.app.set_toast(format!("Lỗi xóa: {err}"), now_ms());
                                    }
                                }),
                        ),
                )
        }));

    let color_swatches = row().gap(5.0).children(PINBOARD_COLORS.into_iter().map(|hex| {
        let active = s.new_pinboard_color == hex;
        el().key(format!("pb-color-{hex}"))
            .size(18.0, 18.0)
            .radius(9.0)
            .fill(hex_or(hex, p.accent))
            .border(
                if active { 2.0 } else { 1.0 },
                if active { Color::WHITE } else { p.border },
            )
            .on_press(move |m: &mut UiModel| {
                m.new_pinboard_color = hex.to_string();
            })
    }));

    let editing_id = s.editing_pinboard_id;
    let form_title = if editing_id.is_some() {
        "Đổi tên / màu Pinboard"
    } else {
        "Tạo Pinboard mới"
    };
    let submit_btn = if editing_id.is_some() {
        action_btn("pin-rename-save", "Lưu", p, false)
            .on_press(|m: &mut UiModel| m.submit_pinboard_form(now_ms()))
    } else {
        action_btn("create-pinboard-btn", "Tạo", p, false)
            .on_press(|m: &mut UiModel| m.submit_pinboard_form(now_ms()))
    };

    let picker_body = col()
        .w_full()
        .grow(1.0)
        .scroll(ScrollSpec::default())
        .gap(10.0)
        .child(board_rows)
        .child(
            col()
                .gap(6.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
                .pt(8.0)
                .child(
                    row()
                        .justify_between()
                        .center_y()
                        .child(
                            text(form_title)
                                .font(TextStyle::new(11.0, 600.0))
                                .color(p.muted),
                        )
                        .children(editing_id.map(|_| {
                            action_btn("pin-rename-cancel", "Hủy", p, false).on_press(
                                |m: &mut UiModel| {
                                    m.editing_pinboard_id = None;
                                    m.pinboard_edit.replace_text("");
                                },
                            )
                        })),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text_input(&s.pinboard_edit, TextStyle::new(12.0, 400.0))
                                .key("new-pinboard-input")
                                .label("New pinboard name")
                                .placeholder("Tên Pinboard...", p.muted)
                                .color(p.text)
                                .grow(1.0)
                                .h(32.0)
                                .px(9.0)
                                .py(7.0)
                                .radius(radius::SM)
                                .fill(p.card_alt)
                                .border(1.0, p.border)
                                .on_edit(|m: &mut UiModel| &mut m.pinboard_edit)
                                .on_submit(|m: &mut UiModel, _| {
                                    m.submit_pinboard_form(now_ms());
                                }),
                        )
                        .child(submit_btn),
                )
                .child(color_swatches),
        );

    let sheet = col()
        .key("pin-picker-modal")
        .w(460.0)
        .h_full()
        .max_h(410.0)
        .padding(16.0)
        .gap(10.0)
        .radius(14.0)
        .clip_rounded(14.0)
        .fill(p.surface)
        .border(1.0, p.border_strong)
        .motion(motion::SNAPPY)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(if selected_id.is_some() {
                        "Ghim vào Pinboard"
                    } else {
                        "Quản lý Pinboard"
                    })
                    .font(TextStyle::new(14.5, 600.0))
                    .color(p.text),
                )
                .child(
                    action_btn("pin-picker-close", "Close", p, false).on_press(
                        |m: &mut UiModel, tx: &mut Tx| {
                            m.editing_pinboard_id = None;
                            let fx = m.app.handle_key(ActionKey::Escape, now_ms());
                            m.emit_effects(fx, tx);
                        },
                    ),
                ),
        )
        .child(picker_body);

    el().key("pin-picker-backdrop")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .hit()
        .py(12.0)
        .px(16.0)
        .radius(modal_radius(s.app.settings.layout))
        .fill(rgba(0.0, 0.0, 0.0, if p.dark { 0.72 } else { 0.42 }))
        .center()
        .child(sheet)
}

fn filter_panel_modal(s: &UiModel, p: Palette) -> El {
    let type_options: [(&str, &str, Option<ClipKind>); 7] = [
        ("fm-type-all", "All", None),
        ("fm-type-text", "Text", Some(ClipKind::Text)),
        ("fm-type-code", "Code", Some(ClipKind::Code)),
        ("fm-type-link", "Link", Some(ClipKind::Link)),
        ("fm-type-color", "Color", Some(ClipKind::Color)),
        ("fm-type-image", "Image", Some(ClipKind::Image)),
        ("fm-type-file", "File", Some(ClipKind::File)),
    ];
    let type_row = row().gap(6.0).center_y().children(type_options.into_iter().map(
        |(key, label, kind)| {
            let active = s.app.type_filter == kind;
            let accent = kind.map_or(p.accent, kind_color);
            pill_button(key, label, active, accent, p)
                .on_press(move |m: &mut UiModel| m.app.set_type_filter(kind))
        },
    ));

    let secret_amber = hex_or("#f59e0b", p.accent);
    let secret_row = row().gap(6.0).center_y().children(
        [
            ("filter-secret-all", SecretFilter::All, p.accent),
            ("filter-secret-only", SecretFilter::OnlySecret, secret_amber),
            ("filter-secret-hide", SecretFilter::HideSecret, p.success),
        ]
        .into_iter()
        .map(|(key, mode, accent)| {
            pill_button(key, mode.label(), s.app.secret_filter == mode, accent, p)
                .on_press(move |m: &mut UiModel| m.app.set_secret_filter(mode))
        }),
    );

    let source_section = if s.app.available_sources.is_empty() {
        col().gap(6.0).child(
            text("Chưa có metadata nguồn ứng dụng.")
                .font(TextStyle::new(11.5, 400.0))
                .color(p.muted),
        )
    } else {
        let mut pills = Vec::with_capacity(s.app.available_sources.len() + 1);
        pills.push(
            pill_button(
                "filter-source-all",
                "Tất cả",
                s.app.source_filter.is_none(),
                p.accent,
                p,
            )
            .on_press(|m: &mut UiModel| m.app.set_source_filter(None)),
        );
        for (i, src) in s.app.available_sources.iter().enumerate() {
            let src_owned = src.clone();
            let active = s
                .app
                .source_filter
                .as_deref()
                .is_some_and(|cur| cur.eq_ignore_ascii_case(&src_owned));
            pills.push(
                pill_button(
                    format!("filter-source-{i}"),
                    truncate_chars(src, 18),
                    active,
                    p.accent,
                    p,
                )
                .on_press(move |m: &mut UiModel| {
                    let next = if m
                        .app
                        .source_filter
                        .as_deref()
                        .is_some_and(|cur| cur.eq_ignore_ascii_case(&src_owned))
                    {
                        None
                    } else {
                        Some(src_owned.clone())
                    };
                    m.app.set_source_filter(next);
                }),
            );
        }
        let mut rows_col = col().gap(6.0);
        let mut iter = pills.into_iter();
        loop {
            let chunk: Vec<El> = iter.by_ref().take(5).collect();
            if chunk.is_empty() {
                break;
            }
            rows_col = rows_col.child(row().gap(6.0).center_y().children(chunk));
        }
        rows_col
    };

    let mut tag_section = col().gap(6.0).child(
        row()
            .gap(6.0)
            .center_y()
            .child(
                pill_button(
                    "filter-pinned-only",
                    "Chỉ mục đã ghim",
                    s.app.pinned_only,
                    p.accent,
                    p,
                )
                .on_press(|m: &mut UiModel| m.app.toggle_pinned_only()),
            )
            .child(
                pill_button(
                    "filter-tag-all",
                    "Tất cả nhãn",
                    s.app.tag_filter.is_none(),
                    p.accent,
                    p,
                )
                .on_press(|m: &mut UiModel| m.app.set_tag_filter(None)),
            ),
    );
    if !s.app.pinboards.is_empty() {
        let mut pb_iter = s.app.pinboards.iter();
        loop {
            let chunk: Vec<El> = pb_iter
                .by_ref()
                .take(4)
                .map(|pb| {
                    let pb_id = pb.id;
                    let accent = hex_or(&pb.color, p.accent);
                    let active = s.app.tag_filter == Some(pb_id);
                    dot_pill_button(
                        format!("filter-tag-{pb_id}"),
                        pb.name.clone(),
                        accent,
                        active,
                        accent,
                        None,
                        None,
                        p,
                    )
                    .on_press(move |m: &mut UiModel| {
                        let next = if m.app.tag_filter == Some(pb_id) {
                            None
                        } else {
                            Some(pb_id)
                        };
                        m.app.set_tag_filter(next);
                    })
                })
                .collect();
            if chunk.is_empty() {
                break;
            }
            tag_section = tag_section.child(row().gap(6.0).center_y().children(chunk));
        }
    }

    let time_row = row().gap(6.0).center_y().children(
        [
            ("filter-time-all", TimeFilter::All),
            ("filter-time-today", TimeFilter::Today),
            ("filter-time-week", TimeFilter::Week),
        ]
        .into_iter()
        .map(|(key, tf)| {
            pill_button(key, tf.label(), s.app.time_filter == tf, p.accent, p)
                .on_press(move |m: &mut UiModel| m.app.set_time_filter(tf))
        }),
    );

    let body = col()
        .w_full()
        .grow(1.0)
        .scroll(ScrollSpec::default())
        .gap(12.0)
        .child(
            col()
                .gap(6.0)
                .child(
                    text("Loại nội dung")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.muted),
                )
                .child(type_row),
        )
        .child(
            col()
                .gap(6.0)
                .child(
                    text("Dữ liệu nhạy cảm (Secret / Token / Mật khẩu)")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.muted),
                )
                .child(secret_row),
        )
        .child(
            col()
                .gap(6.0)
                .child(
                    text("Nguồn ứng dụng")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.muted),
                )
                .child(source_section),
        )
        .child(
            col()
                .gap(6.0)
                .child(
                    text("Nhãn / Pinboard & Trạng thái ghim")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.muted),
                )
                .child(tag_section),
        )
        .child(
            col()
                .gap(6.0)
                .child(
                    text("Thời gian copy")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.muted),
                )
                .child(time_row),
        );

    let mut header_actions = row().gap(6.0).center_y();
    if s.app.has_active_filters() {
        header_actions = header_actions.child(
            action_btn("filter-modal-clear", "Xóa bộ lọc", p, false).on_press(
                |m: &mut UiModel| {
                    m.app.clear_filters();
                    m.sync_search_edit();
                },
            ),
        );
    }
    header_actions = header_actions.child(
        action_btn("filter-modal-close", "Đóng", p, false).on_press(
            |m: &mut UiModel, tx: &mut Tx| {
                let fx = m.app.close_filter_panel();
                m.emit_effects(fx, tx);
            },
        ),
    );

    let sheet = col()
        .key("filter-modal")
        .w(580.0)
        .h_full()
        .max_h(480.0)
        .padding(16.0)
        .gap(12.0)
        .radius(16.0)
        .clip_rounded(16.0)
        .fill(p.surface)
        .border(1.0, p.border_strong)
        .motion(motion::SNAPPY)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text("Bộ lọc nâng cao")
                        .font(TextStyle::new(15.0, 600.0))
                        .color(p.text),
                )
                .child(header_actions),
        )
        .child(body)
        .child(
            row()
                .w_full()
                .pt(8.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
                .justify_between()
                .center_y()
                .child(
                    text(format!(
                        "Đang khớp {} mục · Ctrl+L mở nhanh · Esc đóng",
                        s.app.clips.len()
                    ))
                    .font(TextStyle::new(11.0, 400.0))
                    .color(p.muted),
                )
                .child(
                    action_btn_primary("filter-modal-done", "Áp dụng", p, false, true).on_press(
                        |m: &mut UiModel, tx: &mut Tx| {
                            let fx = m.app.close_filter_panel();
                            m.emit_effects(fx, tx);
                        },
                    ),
                ),
        );

    el().key("filter-backdrop")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .hit()
        .py(12.0)
        .px(16.0)
        .radius(modal_radius(s.app.settings.layout))
        .fill(rgba(0.0, 0.0, 0.0, if p.dark { 0.72 } else { 0.42 }))
        .center()
        .child(sheet)
}

pub fn view(s: &UiModel, cx: &mut Cx<UiModel>) -> El {
    let (win_w, win_h) = cx.window_size();
    if win_w > 0.0 && win_h > 0.0 {
        s.last_window_size.set((win_w, win_h));
        if s.app.settings.layout == LayoutKind::BottomStrip && win_w >= 420.0 {
            s.bottom_strip_width.set(win_w);
        }
    }
    let p = palette(s, cx.system_dark());
    let now = now_ms();

    let base = match s.app.settings.layout {
        LayoutKind::BottomStrip => layout_bottom_strip(s, p, now),
        LayoutKind::Spotlight => layout_spotlight(s, p, now),
        LayoutKind::FloatingDock => layout_floating_dock(s, p, now),
    };

    let root_bg = match s.app.settings.layout {
        LayoutKind::BottomStrip => p.surface,
        LayoutKind::Spotlight | LayoutKind::FloatingDock => Color::TRANSPARENT,
    };

    let mut root = el()
        .key("cliprune-root")
        .w_full()
        .h_full()
        .focusable(true)
        .fill(root_bg)
        .on_key_preview(handle_key_preview)
        .on_key(handle_key_event)
        .child(base);

    if s.app.quick_look && s.app.settings.layout == LayoutKind::BottomStrip {
        root = root.child(
            el().key("quick-look-backdrop")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .hit()
                .fill(rgba(0.0, 0.0, 0.0, 0.48))
                .transition(Transition::opacity())
                .transition_motion(
                    Curve::tween(0.14, Easing::EASE_OUT),
                    Curve::tween(0.10, Easing::EASE_IN),
                )
                .center()
                .child(quick_look_drawer(s, p, now, Some(780.0), Some(266.0), false)),
        );
    }

    if s.app.pin_picker_open {
        root = root.child(pin_picker_modal(s, p));
    } else if s.app.settings_open {
        root = root.child(settings_modal(s, p));
    } else if s.app.filter_panel_open {
        root = root.child(filter_panel_modal(s, p));
    }

    if let Some((msg, expires)) = s.app.toast.as_ref()
        && *expires >= now
    {
        root = root.child(
            row()
                .key("toast")
                .pin(None, Some(16.0), Some(14.0), None)
                .px(12.0)
                .py(7.0)
                .radius(999.0)
                .fill(p.accent)
                .child(text(msg).font(TextStyle::new(11.5, 600.0)).color(Color::WHITE)),
        );
    }

    root
}

fn match_global_chord(ev: &KeyEvent) -> Option<ActionKey> {
    match &ev.key {
        Key::Command(' ') => Some(ActionKey::CtrlSpace),
        Key::Text(t) if t == " " && ev.mods.cmd => Some(ActionKey::CtrlSpace),
        Key::Command('l') if ev.mods.shift && !ev.mods.alt => Some(ActionKey::ToggleSecretFilter),
        Key::Command('l') if !ev.mods.alt => Some(ActionKey::ToggleFilterPanel),
        Key::Command('p') if ev.mods.shift && !ev.mods.alt => Some(ActionKey::TogglePause),
        Key::Command('p') if !ev.mods.alt => Some(ActionKey::CtrlP),
        Key::Command('h') if !ev.mods.shift && !ev.mods.alt => Some(ActionKey::ToggleSecret),
        Key::Command('m') if !ev.mods.shift && !ev.mods.alt => Some(ActionKey::ToggleMultiSelect),
        Key::Command('s') if ev.mods.shift && !ev.mods.alt => Some(ActionKey::CtrlShiftS),
        Key::Command('s') if !ev.mods.alt => Some(ActionKey::CtrlS),
        Key::Command('k') | Key::Command(',') if !ev.mods.alt => Some(ActionKey::OpenSettings),
        Key::Command('f') if !ev.mods.shift && !ev.mods.alt => Some(ActionKey::ToggleSearchFocus),
        Key::Command(c) if ('1'..='9').contains(c) && !ev.mods.shift && !ev.mods.alt => {
            Some(ActionKey::JumpTab((*c as u8 - b'0') as usize))
        }
        Key::Text(t)
            if ev.mods.alt
                && !ev.mods.cmd
                && t.len() == 1
                && t.as_bytes()[0].is_ascii_digit()
                && t != "0" =>
        {
            Some(ActionKey::QuickSlot((t.as_bytes()[0] - b'0') as usize))
        }
        _ => None,
    }
}

fn dispatch_action_key(s: &mut UiModel, key: ActionKey, tx: &mut Tx) -> bool {
    let prev_selected = s.app.selected_index;
    let prev_tab = s.app.tab.clone();
    let fx = s.app.handle_key(key, now_ms());
    if !s.app.pin_picker_open {
        s.editing_pinboard_id = None;
    }
    s.sync_search_edit();
    s.emit_effects(fx, tx);
    if !s.app.has_open_modal()
        && (s.app.selected_index != prev_selected
            || s.app.tab != prev_tab
            || matches!(
                key,
                ActionKey::Left
                    | ActionKey::Right
                    | ActionKey::Up
                    | ActionKey::Down
                    | ActionKey::Home
                    | ActionKey::End
                    | ActionKey::PageUp
                    | ActionKey::PageDown
                    | ActionKey::ShiftLeft
                    | ActionKey::ShiftRight
                    | ActionKey::ShiftUp
                    | ActionKey::ShiftDown
                    | ActionKey::Tab
                    | ActionKey::ShiftTab
                    | ActionKey::JumpTab(_)
                    | ActionKey::ToggleSecretFilter
            ))
    {
        s.scroll_selected_into_view(tx);
    }
    true
}

pub fn handle_key_preview(s: &mut UiModel, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match tx.focused() {
        Some("shortcut-binding-input") => match &ev.key {
            Key::Escape if !s.shortcut_edit.is_composing() => {
                dispatch_action_key(s, ActionKey::Escape, tx)
            }
            Key::Command(',') | Key::Command('k') if s.app.settings_open && !ev.mods.alt => {
                dispatch_action_key(s, ActionKey::OpenSettings, tx)
            }
            _ => false,
        },
        Some("new-pinboard-input") => match &ev.key {
            Key::Escape if !s.pinboard_edit.is_composing() => {
                dispatch_action_key(s, ActionKey::Escape, tx)
            }
            Key::Command('p') if s.app.pin_picker_open && !ev.mods.shift && !ev.mods.alt => {
                dispatch_action_key(s, ActionKey::CtrlP, tx)
            }
            _ => false,
        },
        Some("search-input") => {
            s.app.search_focused = true;
            if s.app.has_open_modal() {
                return match &ev.key {
                    Key::Escape if !s.search_edit.is_composing() => {
                        dispatch_action_key(s, ActionKey::Escape, tx)
                    }
                    _ => match_global_chord(ev)
                        .filter(|k| {
                            (s.app.pin_picker_open && *k == ActionKey::CtrlP)
                                || (s.app.settings_open && *k == ActionKey::OpenSettings)
                                || (s.app.filter_panel_open && *k == ActionKey::ToggleFilterPanel)
                        })
                        .is_some_and(|k| dispatch_action_key(s, k, tx)),
                };
            }
            match &ev.key {
                Key::Escape if !s.search_edit.is_composing() => {
                    return dispatch_action_key(s, ActionKey::Escape, tx);
                }
                Key::Enter if ev.mods.shift && !s.search_edit.is_composing() => {
                    return dispatch_action_key(s, ActionKey::ShiftEnter, tx);
                }
                Key::Tab => {
                    let key = if ev.mods.shift {
                        ActionKey::ShiftTab
                    } else {
                        ActionKey::Tab
                    };
                    return dispatch_action_key(s, key, tx);
                }
                Key::Down if !ev.mods.shift && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.cmd => {
                    let key = if s.app.uses_vertical_nav() {
                        ActionKey::Down
                    } else {
                        ActionKey::UnfocusSearch
                    };
                    return dispatch_action_key(s, key, tx);
                }
                Key::Up
                    if !ev.mods.shift
                        && !ev.mods.ctrl
                        && !ev.mods.alt
                        && !ev.mods.cmd
                        && s.app.uses_vertical_nav() =>
                {
                    return dispatch_action_key(s, ActionKey::Up, tx);
                }
                _ => {}
            }
            if let Some(chord) = match_global_chord(ev) {
                return dispatch_action_key(s, chord, tx);
            }
            false
        }
        _ => false,
    }
}

pub fn handle_key_event(s: &mut UiModel, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(chord) = match_global_chord(ev) {
        return dispatch_action_key(s, chord, tx);
    }

    let action = match &ev.key {
        Key::Left if ev.mods.shift => Some(ActionKey::ShiftLeft),
        Key::Right if ev.mods.shift => Some(ActionKey::ShiftRight),
        Key::Up if ev.mods.shift => Some(ActionKey::ShiftUp),
        Key::Down if ev.mods.shift => Some(ActionKey::ShiftDown),
        Key::Left => Some(ActionKey::Left),
        Key::Right => Some(ActionKey::Right),
        Key::Up => Some(ActionKey::Up),
        Key::Down
            if s.app.search_focused
                && !s.app.has_open_modal()
                && !s.app.uses_vertical_nav()
                && !ev.mods.shift
                && !ev.mods.ctrl
                && !ev.mods.alt
                && !ev.mods.cmd =>
        {
            Some(ActionKey::UnfocusSearch)
        }
        Key::Down => Some(ActionKey::Down),
        Key::Home if !s.app.search_focused && !s.app.has_open_modal() => Some(ActionKey::Home),
        Key::End if !s.app.search_focused && !s.app.has_open_modal() => Some(ActionKey::End),
        Key::PageUp if !s.app.search_focused && !s.app.has_open_modal() => Some(ActionKey::PageUp),
        Key::PageDown if !s.app.search_focused && !s.app.has_open_modal() => {
            Some(ActionKey::PageDown)
        }
        Key::Enter if ev.mods.shift => Some(ActionKey::ShiftEnter),
        Key::Enter => Some(ActionKey::Enter),
        Key::Escape => Some(ActionKey::Escape),
        Key::Tab if ev.mods.shift => Some(ActionKey::ShiftTab),
        Key::Tab => Some(ActionKey::Tab),
        Key::Delete if !s.app.search_focused => Some(ActionKey::Delete),
        Key::Text(t) if t == " " && !s.app.has_open_modal() => Some(ActionKey::Space),
        Key::Text(t)
            if t == "/"
                && !s.app.search_focused
                && !s.app.has_open_modal()
                && !ev.mods.cmd
                && !ev.mods.ctrl
                && !ev.mods.alt
                && !ev.mods.logo =>
        {
            Some(ActionKey::FocusSearch)
        }
        Key::Text(t)
            if !s.app.search_focused
                && !s.app.has_open_modal()
                && !ev.mods.cmd
                && !ev.mods.ctrl
                && !ev.mods.alt
                && !ev.mods.logo
                && !t.is_empty()
                && t != " "
                && t != "/"
                && !t.chars().any(char::is_control) =>
        {
            s.app.search_focused = true;
            s.search_edit.insert(t);
            s.app.set_search(s.search_edit.text.clone());
            tx.focus("search-input", true);
            s.scroll_selected_into_view(tx);
            return true;
        }
        _ => None,
    };

    let Some(key) = action else {
        return false;
    };
    dispatch_action_key(s, key, tx)
}

pub fn seed_demo_data(s: &mut UiModel) {
    let now = now_ms();
    let samples = vec![
        NewClip {
            hash: sha256_hex(b"fn toggle_panel"),
            kind: ClipKind::Code,
            text_content: Some("pub fn toggle_panel(state: &mut AppState) {\n    if state.visible { state.on_hide(); }\n    else { state.on_show(now_ms(), None); }\n}".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("VS Code".into()),
            source_app_id: Some("code.desktop".into()),
            preview_meta: "4 dòng".into(),
            copied_at: now - 30_000,
        },
        NewClip {
            hash: sha256_hex(b"https://github.com/anomalyco/rune"),
            kind: ClipKind::Link,
            text_content: Some("https://github.com/anomalyco/rune".into()),
            html_content: Some("<a href=\"https://github.com/anomalyco/rune\">anomalyco/rune</a>".into()),
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("Firefox".into()),
            source_app_id: Some("firefox.desktop".into()),
            preview_meta: "github.com".into(),
            copied_at: now - 120_000,
        },
        NewClip {
            hash: sha256_hex(b"#F97316"),
            kind: ClipKind::Color,
            text_content: Some("#F97316".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("Figma".into()),
            source_app_id: None,
            preview_meta: "#F97316".into(),
            copied_at: now - 300_000,
        },
        NewClip {
            hash: sha256_hex(b"OPENAI_API_KEY=sk-proj-demo1234567890abcdef"),
            kind: ClipKind::Text,
            text_content: Some("OPENAI_API_KEY=sk-proj-demo1234567890abcdef".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("Terminal".into()),
            source_app_id: Some("org.gnome.Terminal.desktop".into()),
            preview_meta: "43 ký tự".into(),
            copied_at: now - 450_000,
        },
        NewClip {
            hash: sha256_hex(b"file:///home/user/B%C3%A1o%20c%C3%A1o.pdf"),
            kind: ClipKind::File,
            text_content: Some("file:///home/user/B%C3%A1o%20c%C3%A1o.pdf\nfile:///home/user/notes.md".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("Files".into()),
            source_app_id: None,
            preview_meta: "2 files · Báo cáo.pdf".into(),
            copied_at: now - 600_000,
        },
        NewClip {
            hash: sha256_hex(b"Ghi chu tieng Viet"),
            kind: ClipKind::Text,
            text_content: Some("Ghi chú họp chiều nay ở Đà Nẵng: chốt bản ClipRune mượt như Paste cho Linux.".into()),
            html_content: None,
            image_bytes: None,
            image_width: None,
            image_height: None,
            source_app: Some("Slack".into()),
            source_app_id: None,
            preview_meta: "75 ký tự".into(),
            copied_at: now - 900_000,
        },
    ];
    for clip in samples {
        let _ = s.app.on_ingest(clip, now);
    }
    if s.app.clips.len() >= 2 {
        let _ = s.app.store.stack_push(s.app.clips[0].id);
        let _ = s.app.store.stack_push(s.app.clips[1].id);
        if let Some(code_board) = s.app.pinboards.first().map(|p| p.id) {
            let _ = s.app.toggle_pin(s.app.clips[0].id, code_board, now);
        }
    }
    let _ = s.app.refresh();
}

fn scene_layout_a_dark(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::BottomStrip);
    s.app.set_theme(ThemeMode::Dark);
}

fn scene_layout_a_light(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::BottomStrip);
    s.app.set_theme(ThemeMode::Light);
}

fn scene_layout_b_dark(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::Spotlight);
    s.app.set_theme(ThemeMode::Dark);
}

fn scene_layout_c_dock(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::FloatingDock);
    s.app.set_theme(ThemeMode::Dark);
    s.app.quick_look = false;
}

fn scene_layout_c_quicklook(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::FloatingDock);
    s.app.set_theme(ThemeMode::Dark);
    s.app.quick_look = true;
}

fn scene_layout_c_dock_left(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::FloatingDock);
    s.app.set_dock_edge(DockEdge::Left);
    s.app.set_theme(ThemeMode::Dark);
    s.app.quick_look = false;
}

fn scene_layout_c_dock_right_ql(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::FloatingDock);
    s.app.set_dock_edge(DockEdge::Right);
    s.app.set_theme(ThemeMode::Dark);
    s.app.quick_look = true;
}

fn scene_layout_c_dock_top(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::FloatingDock);
    s.app.set_dock_edge(DockEdge::Top);
    s.app.set_theme(ThemeMode::Dark);
    s.app.quick_look = true;
}

fn scene_settings(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::Spotlight);
    s.app.set_theme(ThemeMode::Dark);
    s.app.settings_open = true;
}

fn scene_pin_picker(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::BottomStrip);
    s.app.set_theme(ThemeMode::Dark);
    s.app.pin_picker_open = true;
}

fn scene_stack(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::BottomStrip);
    s.app.set_theme(ThemeMode::Dark);
    s.app.stack_recording = true;
    s.app.set_tab(QueryTab::Stack);
}

fn scene_empty(s: &mut UiModel) {
    s.app.set_layout(LayoutKind::BottomStrip);
    s.app.set_theme(ThemeMode::Dark);
}

fn scene_pinboard_empty(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::BottomStrip);
    s.app.set_theme(ThemeMode::Dark);
    if let Some(links_id) = s.app.pinboards.get(1).map(|pb| pb.id) {
        s.app.set_tab(QueryTab::Pinboard(links_id));
    }
}

fn scene_multi_select(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::BottomStrip);
    s.app.set_theme(ThemeMode::Dark);
    s.app.toggle_multi_select_at(0, now_ms());
    s.app.toggle_multi_select_at(1, now_ms());
}

fn scene_filter_panel(s: &mut UiModel) {
    seed_demo_data(s);
    s.app.set_layout(LayoutKind::BottomStrip);
    s.app.set_theme(ThemeMode::Dark);
    s.app.filter_panel_open = true;
}

pub fn build_demo_scenes() -> &'static [(&'static str, fn(&mut UiModel))] {
    &[
        ("layout-a-dark", scene_layout_a_dark),
        ("layout-a-light", scene_layout_a_light),
        ("layout-b-dark", scene_layout_b_dark),
        ("layout-c-dock", scene_layout_c_dock),
        ("layout-c-quicklook", scene_layout_c_quicklook),
        ("layout-c-dock-left", scene_layout_c_dock_left),
        ("layout-c-dock-right-ql", scene_layout_c_dock_right_ql),
        ("layout-c-dock-top", scene_layout_c_dock_top),
        ("settings", scene_settings),
        ("pin-picker", scene_pin_picker),
        ("stack", scene_stack),
        ("empty", scene_empty),
        ("pinboard-empty", scene_pinboard_empty),
        ("multi-select", scene_multi_select),
        ("filter-panel", scene_filter_panel),
    ]
}
