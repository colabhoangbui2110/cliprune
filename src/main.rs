#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cliprune::autostart;
use cliprune::shortcut;
use cliprune::classify::ClipKind;
use cliprune::clipboard::{
    IngestPayload, SELF_COPY_SUPPRESS_MS, SelfCopyGuard, build_new_clip_from_ingest,
    copy_via_wl_copy, trigger_ydotool_paste, ydotool_available, ydotool_socket_ready,
};
use cliprune::ipc::{
    ExtPush, IpcError, IpcRequest, IpcResponse, IpcServer, ServerEvent, default_socket_path,
    default_temp_image_dir, ensure_private_dir, send_request,
};
use cliprune::state::{AppState, BridgeStatus, UiEffect};
use cliprune::store::{AutoPasteMode, Clip, DockEdge, LayoutKind, QueryTab, Store};
use cliprune::tray::{start_tray, update_tray};
use cliprune::ui::{
    UiModel, build_demo_scenes, handle_key_event, now_ms, target_size_for_placement, view,
};
use rune::{App, AppSpec, ClipboardContent, ClipboardOffer, ImageCache, Tx, Waker, WindowOptions};

fn default_data_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("cliprune");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".local/share/cliprune");
    }
    PathBuf::from(".cliprune")
}

fn shortcut_command() -> String {
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "cliprune".to_string());
    format!("{exe} toggle")
}

fn is_headless_flag(arg: &str) -> bool {
    matches!(
        arg,
        "--snap"
            | "--tree"
            | "--list-scenes"
            | "--list-windows"
            | "--script"
            | "--trace"
            | "--strip"
            | "--video"
            | "--html"
            | "--scene"
            | "--size"
            | "--theme"
    )
}

fn cleanup_stale_temp_images(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("incoming-") && n.ends_with(".png"))
        {
            let _ = fs::remove_file(path);
        }
    }
}

fn setup_ui_cache(s: &mut UiModel, waker: Waker) {
    s.image_cache = Some(ImageCache::new(waker));
}

fn initial_size_for_layout(layout: LayoutKind, dock_edge: DockEdge) -> (f32, f32) {
    target_size_for_placement(layout, dock_edge, false, false)
}

fn run_headless_ui(args: Vec<String>) {
    let temp_dir = std::env::temp_dir().join(format!("cliprune-headless-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_dir);
    let store = Store::open(&temp_dir).expect("open temp store");
    let app_state = AppState::new(store, BridgeStatus::GnomeExtension, false).expect("init state");
    let model = UiModel::new(app_state, "/usr/local/bin/cliprune toggle".into());

    let spec = AppSpec::<UiModel> {
        scenes: build_demo_scenes(),
        setup: Some(setup_ui_cache),
        on_key: Some(handle_key_event),
        min_size: Some((420.0, 220.0)),
        ..AppSpec::without_init("ClipRune", (1280.0, 305.0), view)
    };
    App::new(spec)
        .with_state(model)
        .transparent(true)
        .args(args)
        .run();
    let _ = fs::remove_dir_all(&temp_dir);
}

fn spawn_detached_daemon() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate binary: {e}"))?;
    Command::new(exe)
        .args(["daemon", "--show"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn daemon: {e}"))?;
    Ok(())
}

fn send_cli(sock: &Path, req: IpcRequest, autostart: bool) -> i32 {
    match send_request(sock, &req) {
        Ok(resp) => {
            if let Some(data) = resp.data {
                println!("{data}");
            } else if let Some(msg) = resp.message {
                println!("{msg}");
            }
            if resp.ok { 0 } else { 1 }
        }
        Err(_) if autostart => match spawn_detached_daemon() {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("cliprune: {err}");
                1
            }
        },
        Err(err) => {
            eprintln!("cliprune: daemon not reachable ({err}). Run `cliprune daemon` first.");
            1
        }
    }
}

fn env_activation_token() -> Option<String> {
    std::env::var("XDG_ACTIVATION_TOKEN")
        .or_else(|_| std::env::var("DESKTOP_STARTUP_ID"))
        .ok()
        .filter(|s| !s.is_empty())
}

fn open_with_token(handle: &rune::AppHandle<UiModel>, token: Option<String>) {
    if let Some(tok) = token.filter(|t| !t.is_empty()) {
        handle.activate(tok);
    } else {
        handle.open();
    }
    handle.focus();
}

fn dispatch_auto_paste(
    server_opt: Option<Arc<IpcServer>>,
    ydotool_ok: bool,
    paste_guard: Arc<shortcut::PasteShortcutGuard>,
    err_handle: Option<rune::AppHandle<UiModel>>,
) {
    let (generation, suspended) = paste_guard.suspend_for_paste();
    if suspended {
        // Let gsd-media-keys process UngrabAccelerator before synthetic keys fire.
        thread::sleep(Duration::from_millis(40));
    }
    if let Some(ref server) = server_opt
        && server.extension_can_paste()
    {
        server.push_to_extension(&ExtPush::Paste);
        if suspended {
            // Covers extension 120ms delay + 25ms key hold + safety margin.
            thread::sleep(Duration::from_millis(280));
            paste_guard.restore_after_paste(generation);
        }
    } else if ydotool_ok {
        if let Err(err) = trigger_ydotool_paste() {
            eprintln!("cliprune: ydotool failed: {err}");
            if let Some(h) = err_handle {
                h.update(|s, _| {
                    s.app.set_toast(
                        "Auto-paste lỗi: hãy đăng xuất/đăng nhập lại để bật GNOME/ydotool",
                        now_ms(),
                    );
                });
            }
        }
        if suspended {
            thread::sleep(Duration::from_millis(80));
            paste_guard.restore_after_paste(generation);
        }
    } else if suspended {
        paste_guard.restore_after_paste(generation);
    }
}

fn run_daemon(show_on_start: bool) -> i32 {
    let sock_path = default_socket_path();
    let temp_dir = default_temp_image_dir();

    // Bind single-instance IPC socket FIRST before touching temp images or SQLite.
    let early_handler: Arc<Mutex<Option<Arc<dyn Fn(ServerEvent) + Send + Sync>>>> =
        Arc::new(Mutex::new(None));
    let early_cb = Arc::clone(&early_handler);
    let server = match IpcServer::bind(&sock_path, move |ev| {
        let maybe_fn = early_cb.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(f) = maybe_fn {
            f(ev);
        } else if let ServerEvent::Command { reply, .. } = ev {
            let _ = reply.send(IpcResponse::err("daemon starting"));
        }
    }) {
        Ok(s) => Arc::new(s),
        Err(IpcError::AlreadyRunning(p)) => {
            eprintln!("cliprune: already running at {}", p.display());
            if show_on_start {
                let _ = send_request(
                    &sock_path,
                    &IpcRequest::Show {
                        activation_token: env_activation_token(),
                    },
                );
            }
            return 0;
        }
        Err(e) => {
            eprintln!("cliprune: failed to bind IPC socket {}: {e}", sock_path.display());
            return 1;
        }
    };

    let _ = ensure_private_dir(&temp_dir);
    cleanup_stale_temp_images(&temp_dir);

    let data_dir = default_data_dir();
    let store = match Store::open(&data_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cliprune: failed to open store at {}: {e}", data_dir.display());
            server.shutdown_in_place();
            return 1;
        }
    };
    let images_dir = store.images_dir();
    let ydotool_ok = ydotool_available();
    let app_state = match AppState::new(store, BridgeStatus::Unavailable, ydotool_ok) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cliprune: failed to initialize state: {e}");
            server.shutdown_in_place();
            return 1;
        }
    };
    let initial_layout = app_state.settings.layout;
    let initial_dock_edge = app_state.settings.dock_edge;
    let initial_paused = app_state.settings.paused;

    let self_copy_guard = Arc::new(Mutex::new(SelfCopyGuard::new(SELF_COPY_SUPPRESS_MS)));
    let paste_shortcut_guard = Arc::new(shortcut::PasteShortcutGuard::new());
    let data_control_active = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tray_slot: Arc<Mutex<Option<rune::Tray>>> = Arc::new(Mutex::new(None));
    let ipc_slot: Arc<Mutex<Option<Arc<IpcServer>>>> = Arc::new(Mutex::new(Some(Arc::clone(&server))));

    let autostart_dir = autostart::default_autostart_dir();
    let toggle_cmd = shortcut_command();
    let mut model = UiModel::new(app_state, toggle_cmd.clone());
    if let Some(binding) = shortcut::read_gnome_binding() {
        model.set_shortcut_binding(binding);
    }
    let apply_guard = Arc::clone(&paste_shortcut_guard);
    model.shortcut_apply = Some(Arc::new(move |raw: &str| {
        apply_guard.discard_suspended();
        shortcut::apply_gnome_binding(raw, &toggle_cmd)
    }));
    model.autostart_enabled = autostart::is_enabled(&autostart_dir);
    let autostart_dir_cb = autostart_dir.clone();
    model.autostart_toggle = Some(Arc::new(move |enable: bool| {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        autostart::set_enabled(&autostart_dir_cb, &exe, enable).map_err(|e| e.to_string())?;
        Ok(autostart::is_enabled(&autostart_dir_cb))
    }));
    let spec = AppSpec::<UiModel> {
        setup: Some(setup_ui_cache),
        on_key: Some(handle_key_event),
        min_size: Some((420.0, 220.0)),
        ..AppSpec::without_init(
            "ClipRune",
            initial_size_for_layout(initial_layout, initial_dock_edge),
            view,
        )
    };

    let win_opts = WindowOptions::default()
        .borderless(true)
        .always_on_top(true)
        .transparent(true)
        .visible(false);

    let blur_handle_cell: Arc<Mutex<Option<rune::AppHandle<UiModel>>>> = Arc::new(Mutex::new(None));
    let blur_handle_cb = Arc::clone(&blur_handle_cell);

    let app = App::new(spec)
        .with_state(model)
        .args(Vec::new())
        .app_id("cliprune")
        .window_options(win_opts)
        .clipboard_keep_alive(Some(Duration::from_secs(600)))
        .windowless()
        .keep_running()
        .on_window_focus(move |ev| {
            let focused = ev.focused();
            if let Some(h) = blur_handle_cb.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                h.update(move |s, tx| {
                    if focused {
                        s.app.on_focus_gained();
                    } else {
                        let fx = s.app.handle_blur(now_ms());
                        if !fx.is_empty() {
                            s.emit_effects(fx, tx);
                        }
                    }
                });
            }
        });

    let handle = app.handle();
    *blur_handle_cell.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle.clone());

    // Wire in-process multi-MIME copy-back + self-copy suppression.
    let copy_guard_ui = Arc::clone(&self_copy_guard);
    let copy_guard_merged = Arc::clone(&self_copy_guard);
    let copy_images_dir = images_dir.clone();
    let copy_sink: Arc<dyn Fn(&Clip, bool, &mut Tx) + Send + Sync> =
        Arc::new(move |clip: &Clip, plain_text: bool, tx: &mut Tx| {
            copy_guard_ui
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mark(&clip.hash, now_ms());
            if clip.kind == ClipKind::Image {
                if let Some(rel) = clip.image_path.as_deref() {
                    match fs::read(copy_images_dir.join(rel)) {
                        Ok(bytes) if !bytes.is_empty() => {
                            tx.copy_formats(ClipboardOffer::new().mime("image/png", bytes));
                        }
                        Ok(_) => {}
                        Err(err) => eprintln!("cliprune: image copy failed: {err}"),
                    }
                }
                return;
            }
            let plain = clip.text_content.clone().unwrap_or_default();
            if !plain_text
                && let Some(html) = clip.html_content.as_deref()
                && !html.trim().is_empty()
            {
                tx.copy_rich(ClipboardContent::new(plain).with_html(html.to_string()));
            } else {
                tx.copy(plain);
            }
        });
    let copy_merged_sink: Arc<dyn Fn(&str, &str, &mut Tx) + Send + Sync> =
        Arc::new(move |text: &str, hash: &str, tx: &mut Tx| {
            copy_guard_merged
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mark(hash, now_ms());
            tx.copy(text.to_string());
        });

    // Wire UiEffect dispatcher.
    let fx_handle = handle.clone();
    let fx_ipc = Arc::clone(&ipc_slot);
    let fx_tray = Arc::clone(&tray_slot);
    let fx_paste_guard = Arc::clone(&paste_shortcut_guard);
    let effect_sink: Arc<dyn Fn(UiEffect) + Send + Sync> = Arc::new(move |effect: UiEffect| {
        match effect {
            UiEffect::SyncPlacement {
                layout,
                dock_edge,
                quick_look,
                modal_open,
                visible,
            } => {
                if let Some(server) = fx_ipc
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                {
                    let (w, h) =
                        target_size_for_placement(layout, dock_edge, quick_look, modal_open);
                    let width = match layout {
                        LayoutKind::BottomStrip => None,
                        LayoutKind::Spotlight | LayoutKind::FloatingDock => Some(w as u32),
                    };
                    server.push_to_extension(&ExtPush::Place {
                        layout,
                        dock_edge,
                        quick_look,
                        modal_open,
                        visible,
                        width,
                        height: Some(h as u32),
                    });
                }
            }
            UiEffect::HidePanel => {
                fx_handle.hide();
            }
            UiEffect::CopyAndHide {
                show_generation, ..
            }
            | UiEffect::CopyMergedAndHide {
                show_generation, ..
            } => {
                let h = fx_handle.clone();
                let ipc_copy = Arc::clone(&fx_ipc);
                let paste_guard = Arc::clone(&fx_paste_guard);
                // Give Wayland a brief tick to commit the selection offer before hiding,
                // guarded by show_generation so a rapid re-open is never hidden.
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(80));
                    let (tx_g, rx_g) = std::sync::mpsc::sync_channel(1);
                    h.update(move |s, _| {
                        let hide_ok = s.app.should_apply_delayed_hide(show_generation);
                        let layout = s.app.settings.layout;
                        let dock_edge = s.app.settings.dock_edge;
                        let auto_paste =
                            hide_ok && s.app.settings.auto_paste == AutoPasteMode::Ydotool;
                        if auto_paste {
                            s.app.mark_auto_paste(now_ms());
                        }
                        let ydotool_ok = s.app.ydotool_ok;
                        let _ = tx_g.send((hide_ok, layout, dock_edge, auto_paste, ydotool_ok));
                    });
                    if let Ok((true, layout, dock_edge, auto_paste, ydotool_ok)) =
                        rx_g.recv_timeout(Duration::from_secs(2))
                    {
                        h.hide();
                        let server_opt = ipc_copy.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        if let Some(ref server) = server_opt {
                            server.push_to_extension(&ExtPush::Place {
                                layout,
                                dock_edge,
                                quick_look: false,
                                modal_open: false,
                                visible: false,
                                width: None,
                                height: None,
                            });
                        }
                        if auto_paste {
                            let err_h = h.clone();
                            thread::spawn(move || {
                                dispatch_auto_paste(server_opt, ydotool_ok, paste_guard, Some(err_h));
                            });
                        }
                    }
                });
            }
            UiEffect::NotifyPaused(paused) => {
                if let Some(tray) = fx_tray.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    update_tray(tray, paused);
                }
            }
            UiEffect::Quit => {
                fx_handle.quit();
            }
            UiEffect::CopyText(_) | UiEffect::FocusSearch | UiEffect::FocusRoot => {}
        }
    });

    handle.update(move |s, _| {
        s.copy_sink = Some(copy_sink);
        s.copy_merged_sink = Some(copy_merged_sink);
        s.effect_sink = Some(effect_sink);
    });

    // Shared command dispatch used by both IPC and System Tray.
    let dispatch_handle = handle.clone();
    let dispatch_guard = Arc::clone(&self_copy_guard);
    let dispatch_temp = temp_dir.clone();
    let dispatch_images = images_dir.clone();
    let dispatch_dc = Arc::clone(&data_control_active);
    let dispatch_ipc = Arc::clone(&ipc_slot);
    let dispatch_tray = Arc::clone(&tray_slot);
    let dispatch_paste_guard = Arc::clone(&paste_shortcut_guard);

    let dispatch_req: Arc<dyn Fn(IpcRequest) -> IpcResponse + Send + Sync> =
        Arc::new(move |req: IpcRequest| match req {
            IpcRequest::Toggle { activation_token } => {
                let (tx_v, rx_v) = std::sync::mpsc::sync_channel(1);
                let h = dispatch_handle.clone();
                h.update(move |s, tx| {
                    let now = now_ms();
                    if s.app.should_suppress_toggle(now) {
                        let _ = tx_v.send(None);
                        return;
                    }
                    let show_now = !s.app.visible;
                    if show_now {
                        let fx = s.app.on_show(now, None);
                        s.emit_effects(fx, tx);
                        tx.focus("cliprune-root", true);
                    } else {
                        let fx = s.app.on_hide();
                        s.emit_effects(fx, tx);
                    }
                    let _ = tx_v.send(Some(show_now));
                });
                match rx_v.recv_timeout(Duration::from_secs(2)) {
                    Ok(Some(true)) => open_with_token(&dispatch_handle, activation_token),
                    Ok(Some(false)) => dispatch_handle.hide(),
                    Ok(None) => return IpcResponse::ok_msg("suppressed post-paste toggle"),
                    Err(_) => return IpcResponse::err("toggle timeout"),
                }
                IpcResponse::ok_msg("toggled")
            }
            IpcRequest::Show { activation_token } => {
                dispatch_handle.update(|s, tx| {
                    let fx = s.app.on_show(now_ms(), None);
                    s.emit_effects(fx, tx);
                    tx.focus("cliprune-root", true);
                });
                open_with_token(&dispatch_handle, activation_token);
                IpcResponse::ok_msg("shown")
            }
            IpcRequest::Hide => {
                dispatch_handle.update(|s, tx| {
                    let fx = s.app.on_hide();
                    s.emit_effects(fx, tx);
                });
                dispatch_handle.hide();
                IpcResponse::ok_msg("hidden")
            }
            IpcRequest::Stack { activation_token } => {
                dispatch_handle.update(|s, tx| {
                    let fx = s.app.on_show(now_ms(), Some(QueryTab::Stack));
                    s.emit_effects(fx, tx);
                    tx.focus("cliprune-root", true);
                });
                open_with_token(&dispatch_handle, activation_token);
                IpcResponse::ok_msg("stack shown")
            }
            IpcRequest::StackToggle => {
                dispatch_handle.update(|s, _| s.app.toggle_stack_recording(now_ms()));
                IpcResponse::ok_msg("stack recording toggled")
            }
            IpcRequest::StackNext => {
                let (tx_r, rx_r) = std::sync::mpsc::sync_channel(1);
                let g = Arc::clone(&dispatch_guard);
                dispatch_handle.update(move |s, _| {
                    let res = match s.app.store.stack_pop_head() {
                        Ok(Some(clip)) => {
                            let now = now_ms();
                            g.lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .mark(&clip.hash, now);
                            let _ = s.app.refresh();
                            let auto_paste = s.app.settings.auto_paste == AutoPasteMode::Ydotool;
                            if auto_paste {
                                s.app.mark_auto_paste(now);
                            }
                            Ok(Some((clip, auto_paste, s.app.ydotool_ok)))
                        }
                        Ok(None) => Ok(None),
                        Err(e) => Err(e.to_string()),
                    };
                    let _ = tx_r.send(res);
                });
                match rx_r.recv_timeout(Duration::from_secs(3)) {
                    Ok(Ok(Some((clip, auto_paste, ydotool_ok)))) => {
                        let copy_res = copy_via_wl_copy(&clip, &dispatch_images, false);
                        if copy_res.is_ok() && auto_paste {
                            let server_opt = dispatch_ipc
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .clone();
                            let guard_copy = Arc::clone(&dispatch_paste_guard);
                            thread::spawn(move || {
                                dispatch_auto_paste(server_opt, ydotool_ok, guard_copy, None);
                            });
                        }
                        match copy_res {
                            Ok(()) => IpcResponse::ok_msg("copied next stack item"),
                            Err(e) => IpcResponse::err(e.to_string()),
                        }
                    }
                    Ok(Ok(None)) => IpcResponse::ok_msg("stack empty"),
                    Ok(Err(msg)) => IpcResponse::err(msg),
                    Err(_) => IpcResponse::err("timeout"),
                }
            }
            IpcRequest::Settings { activation_token } => {
                dispatch_handle.update(|s, tx| {
                    s.app.settings_open = true;
                    let fx = s.app.on_show(now_ms(), None);
                    s.emit_effects(fx, tx);
                    tx.focus("cliprune-root", true);
                });
                open_with_token(&dispatch_handle, activation_token);
                IpcResponse::ok_msg("settings shown")
            }
            IpcRequest::PauseToggle => {
                let t = Arc::clone(&dispatch_tray);
                dispatch_handle.update(move |s, tx| {
                    let fx = s.app.toggle_paused();
                    let paused = s.app.settings.paused;
                    if let Some(tray) = t.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                        update_tray(tray, paused);
                    }
                    s.emit_effects(fx, tx);
                });
                IpcResponse::ok_msg("pause toggled")
            }
            IpcRequest::Pause => {
                let t = Arc::clone(&dispatch_tray);
                dispatch_handle.update(move |s, _| {
                    s.app.settings.paused = true;
                    let _ = s.app.store.save_settings(&s.app.settings);
                    if let Some(tray) = t.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                        update_tray(tray, true);
                    }
                });
                IpcResponse::ok_msg("paused")
            }
            IpcRequest::Resume => {
                let t = Arc::clone(&dispatch_tray);
                dispatch_handle.update(move |s, _| {
                    s.app.settings.paused = false;
                    let _ = s.app.store.save_settings(&s.app.settings);
                    if let Some(tray) = t.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                        update_tray(tray, false);
                    }
                });
                IpcResponse::ok_msg("resumed")
            }
            IpcRequest::Status => {
                let (ext, ext_can_paste) = dispatch_ipc
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .map_or((false, false), |s| {
                        (s.extension_connected(), s.extension_can_paste())
                    });
                let dc = dispatch_dc.load(std::sync::atomic::Ordering::Relaxed);
                let data = serde_json::json!({
                    "running": true,
                    "extension_connected": ext,
                    "extension_can_paste": ext_can_paste,
                    "data_control": dc,
                    "ydotool_socket": ydotool_socket_ready(),
                    "visible": dispatch_handle.is_visible(),
                });
                IpcResponse {
                    ok: true,
                    message: None,
                    data: Some(data),
                }
            }
            IpcRequest::Quit => {
                dispatch_handle.quit();
                IpcResponse::ok_msg("quitting")
            }
            IpcRequest::ExtHello { .. } => IpcResponse::ok(),
            IpcRequest::Ingest {
                mime_types,
                text,
                html,
                uri_list,
                image_temp_path,
                image_width,
                image_height,
                source_app,
                source_app_id,
                password_secret,
            } => {
                let payload = IngestPayload {
                    mime_types,
                    text,
                    html,
                    uri_list,
                    image_temp_path,
                    image_width,
                    image_height,
                    source_app,
                    source_app_id,
                    password_secret,
                };
                let now = now_ms();
                match build_new_clip_from_ingest(payload, &dispatch_temp, now) {
                    Ok(Some(new_clip)) => {
                        let suppressed = dispatch_guard
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .should_suppress(&new_clip.hash, now);
                        if suppressed {
                            return IpcResponse::ok_msg("suppressed self-copy");
                        }
                        dispatch_handle.update(move |s, _| {
                            let _ = s.app.on_ingest(new_clip, now);
                        });
                        IpcResponse::ok_msg("ingested")
                    }
                    Ok(None) => IpcResponse::ok_msg("ignored"),
                    Err(e) => IpcResponse::err(e.to_string()),
                }
            }
        });

    let server_dispatch = Arc::clone(&dispatch_req);
    let server_handle = handle.clone();
    let server_dc = Arc::clone(&data_control_active);
    let server_ipc = Arc::clone(&ipc_slot);
    let event_fn: Arc<dyn Fn(ServerEvent) + Send + Sync> = Arc::new(move |ev| match ev {
        ServerEvent::Command { req, reply } => {
            let resp = server_dispatch(req);
            let _ = reply.send(resp);
        }
        ServerEvent::ExtensionConnected(connected) => {
            let dc = server_dc.load(std::sync::atomic::Ordering::Relaxed);
            let status = if connected {
                BridgeStatus::GnomeExtension
            } else if dc {
                BridgeStatus::DataControl
            } else {
                BridgeStatus::Unavailable
            };
            let push_ipc = Arc::clone(&server_ipc);
            server_handle.update(move |s, _| {
                s.app.bridge_status = status;
                let server_opt = push_ipc.lock().unwrap_or_else(|e| e.into_inner()).clone();
                s.app.ext_can_paste =
                    connected && server_opt.as_ref().is_some_and(|srv| srv.extension_can_paste());
                if connected
                    && let Some(server) = server_opt
                {
                    let layout = s.app.settings.layout;
                    let dock_edge = s.app.settings.dock_edge;
                    let quick_look = s.app.quick_look;
                    let modal_open = s.app.has_open_modal();
                    let visible = s.app.visible;
                    let (w, h) =
                        target_size_for_placement(layout, dock_edge, quick_look, modal_open);
                    let width = match layout {
                        LayoutKind::BottomStrip => None,
                        LayoutKind::Spotlight | LayoutKind::FloatingDock => Some(w as u32),
                    };
                    server.push_to_extension(&ExtPush::Place {
                        layout,
                        dock_edge,
                        quick_look,
                        modal_open,
                        visible,
                        width,
                        height: Some(h as u32),
                    });
                }
            });
        }
    });
    *early_handler.lock().unwrap_or_else(|e| e.into_inner()) = Some(event_fn);

    // Probe wlr-data-control (no-op returning None on GNOME Mutter 50.1).
    let dc_guard = Arc::clone(&self_copy_guard);
    let dc_handle = handle.clone();
    let _wl_watcher = cliprune::clipboard::spawn_wl_paste_watcher(move |new_clip| {
        let now = now_ms();
        if dc_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .should_suppress(&new_clip.hash, now)
        {
            return;
        }
        dc_handle.update(move |s, _| {
            let _ = s.app.on_ingest(new_clip, now);
        });
    });
    if _wl_watcher.is_some() {
        data_control_active.store(true, std::sync::atomic::Ordering::Relaxed);
        handle.update(|s, _| {
            if s.app.bridge_status == BridgeStatus::Unavailable {
                s.app.bridge_status = BridgeStatus::DataControl;
            }
        });
    }

    // Best-effort system tray.
    let tray_dispatch = Arc::clone(&dispatch_req);
    let tray_cb: Arc<dyn Fn(IpcRequest) + Send + Sync> = Arc::new(move |req| {
        let _ = tray_dispatch(req);
    });
    if let Some(tray) = start_tray(handle.clone(), tray_cb, initial_paused) {
        *tray_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(tray);
    }

    if show_on_start {
        let h = handle.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            h.update(|s, tx| {
                let fx = s.app.on_show(now_ms(), None);
                s.emit_effects(fx, tx);
                tx.focus("cliprune-root", true);
            });
            h.open();
            h.focus();
        });
    }

    rune::orderly_exit();
    app.run();
    paste_shortcut_guard.restore_now();
    server.shutdown_in_place();
    *ipc_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| is_headless_flag(a)) {
        run_headless_ui(args);
        return;
    }

    let sock = default_socket_path();
    let code = match args.first().map(String::as_str) {
        None => run_daemon(false),
        Some("daemon") => run_daemon(args.iter().any(|a| a == "--show")),
        Some("toggle") => send_cli(
            &sock,
            IpcRequest::Toggle {
                activation_token: env_activation_token(),
            },
            true,
        ),
        Some("show") => send_cli(
            &sock,
            IpcRequest::Show {
                activation_token: env_activation_token(),
            },
            true,
        ),
        Some("hide") => send_cli(&sock, IpcRequest::Hide, false),
        Some("settings") => send_cli(
            &sock,
            IpcRequest::Settings {
                activation_token: env_activation_token(),
            },
            true,
        ),
        Some("pause") => send_cli(&sock, IpcRequest::Pause, false),
        Some("resume") => send_cli(&sock, IpcRequest::Resume, false),
        Some("autostart") => {
            let dir = autostart::default_autostart_dir();
            match args.get(1).map(String::as_str) {
                Some("on") => match std::env::current_exe()
                    .and_then(|exe| autostart::set_enabled(&dir, &exe, true))
                {
                    Ok(()) => {
                        println!("{}", autostart::desktop_file_path(&dir).display());
                        0
                    }
                    Err(e) => {
                        eprintln!("cliprune: failed to enable autostart: {e}");
                        1
                    }
                },
                Some("off") => match std::env::current_exe()
                    .and_then(|exe| autostart::set_enabled(&dir, &exe, false))
                {
                    Ok(()) => {
                        println!("disabled");
                        0
                    }
                    Err(e) => {
                        eprintln!("cliprune: failed to disable autostart: {e}");
                        1
                    }
                },
                _ => {
                    println!("{}", if autostart::is_enabled(&dir) { "enabled" } else { "disabled" });
                    0
                }
            }
        }
        Some("status") => send_cli(&sock, IpcRequest::Status, false),
        Some("quit") => send_cli(&sock, IpcRequest::Quit, false),
        Some("stack") => match args.get(1).map(String::as_str) {
            Some("toggle") => send_cli(&sock, IpcRequest::StackToggle, false),
            Some("next") => send_cli(&sock, IpcRequest::StackNext, false),
            _ => send_cli(
                &sock,
                IpcRequest::Stack {
                    activation_token: env_activation_token(),
                },
                true,
            ),
        },
        Some(other) => {
            eprintln!(
                "Unknown command: {other}\nUsage: cliprune [daemon [--show] | toggle | show | hide | stack [toggle|next] | settings | pause | resume | status | quit]"
            );
            2
        }
    };
    if code != 0 {
        std::process::exit(code);
    }
}
