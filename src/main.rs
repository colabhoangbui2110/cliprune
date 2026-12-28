#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cliprune::autostart;
use cliprune::shortcut;
use cliprune::updater::{self, UpdateInfo, UpdateStatus};
use cliprune::classify::{
    ClipKind, GNOME_COPIED_FILES_MIME, URI_LIST_MIME, build_file_clipboard_payloads,
};
use cliprune::clipboard::{
    IngestPayload, SELF_COPY_SUPPRESS_MS, SelfCopyGuard, build_new_clip_from_ingest,
    copy_via_wl_copy, mark_clip_self_copy, trigger_ydotool_paste, ydotool_available,
    ydotool_socket_ready,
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

fn spawn_apply_update(
    h: rune::AppHandle<UiModel>,
    info: UpdateInfo,
    exe: PathBuf,
    ext: PathBuf,
    busy: Arc<AtomicBool>,
    restart: Arc<AtomicBool>,
    wait_until_hidden: bool,
) {
    thread::spawn(move || {
        let ver = info.latest_version.clone();
        let stage_h = h.clone();
        let stage_ver = ver.clone();
        let res = updater::apply_update(&info, &exe, &ext, updater::DEFAULT_REPO, |stage| {
            let stage_s = stage.to_string();
            let v = stage_ver.clone();
            stage_h.update(move |s, _| {
                s.app.update_status = UpdateStatus::Applying {
                    version: v,
                    stage: stage_s,
                };
            });
        });
        match res {
            Ok(outcome) => {
                if wait_until_hidden {
                    let wait_ver = outcome.version.clone();
                    h.update(move |s, _| {
                        s.app.update_status = UpdateStatus::Applying {
                            version: wait_ver,
                            stage: "Đã tải xong, chờ ẩn cửa sổ để áp dụng...".to_string(),
                        };
                    });
                    let mut ready_to_restart = false;
                    for _ in 0..120 {
                        let (tx_vis, rx_vis) = std::sync::mpsc::sync_channel(1);
                        let chk_h = h.clone();
                        chk_h.update(move |s, _| {
                            let _ = tx_vis.send(s.app.visible || s.app.has_open_modal());
                        });
                        if !rx_vis.recv_timeout(Duration::from_secs(2)).unwrap_or(true) {
                            ready_to_restart = true;
                            break;
                        }
                        thread::sleep(Duration::from_millis(500));
                    }
                    if !ready_to_restart {
                        let deferred_ver = outcome.version.clone();
                        h.update(move |s, _| {
                            let now = now_ms();
                            s.app.update_status = UpdateStatus::Applying {
                                version: deferred_ver.clone(),
                                stage: "Sẽ áp dụng khi khởi động lại".to_string(),
                            };
                            s.app.set_toast(
                                format!("Đã cập nhật v{deferred_ver} — sẽ áp dụng khi khởi động lại"),
                                now,
                            );
                        });
                        busy.store(false, Ordering::SeqCst);
                        return;
                    }
                }
                restart.store(true, Ordering::SeqCst);
                let quit_h = h.clone();
                h.update(move |s, _| {
                    let now = now_ms();
                    s.app.update_status = UpdateStatus::Restarting {
                        version: outcome.version.clone(),
                        method: outcome.method,
                        extension_changed: outcome.extension_updated,
                    };
                    let toast = if outcome.extension_updated {
                        format!(
                            "Đã cập nhật v{} — đăng xuất/đăng nhập lại để tải extension mới",
                            outcome.version
                        )
                    } else if outcome.extension_symlink_skipped {
                        format!(
                            "Đã cập nhật v{} ({}) — extension symlink được giữ nguyên",
                            outcome.version,
                            outcome.method.label()
                        )
                    } else {
                        format!(
                            "Đã cập nhật v{} ({}) — đang khởi động lại...",
                            outcome.version,
                            outcome.method.label()
                        )
                    };
                    s.app.set_toast(toast, now);
                });
                thread::sleep(Duration::from_millis(400));
                quit_h.quit();
            }
            Err(err) => {
                let msg = err.to_string();
                h.update(move |s, _| {
                    s.app.update_status = UpdateStatus::Error(msg.clone());
                    s.app.set_toast(format!("Cập nhật thất bại: {msg}"), now_ms());
                });
            }
        }
        busy.store(false, Ordering::SeqCst);
    });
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
    let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cliprune"));
    let ext_dir = updater::default_extension_dir();
    let restart_requested = Arc::new(AtomicBool::new(false));
    let update_in_flight = Arc::new(AtomicBool::new(false));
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

    // Wire live update check/apply callbacks on UiModel.
    let chk_handle = handle.clone();
    let chk_exe = exe_path.clone();
    let chk_ext = ext_dir.clone();
    let chk_busy = Arc::clone(&update_in_flight);
    let update_check_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if chk_busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let h = chk_handle.clone();
        let exe = chk_exe.clone();
        let ext = chk_ext.clone();
        let busy = Arc::clone(&chk_busy);
        thread::spawn(move || {
            let res = updater::check_for_update(&exe, &ext, updater::DEFAULT_REPO);
            h.update(move |s, _| {
                let now = now_ms();
                match res {
                    Ok(Some(info)) => {
                        let ver = info.latest_version.clone();
                        let method = info.method.label();
                        s.app.update_status = UpdateStatus::Available(info);
                        s.app.set_toast(format!("Có bản mới v{ver} ({method})"), now);
                    }
                    Ok(None) => {
                        s.app.update_status = UpdateStatus::UpToDate { checked_at_ms: now };
                        s.app.set_toast("Bạn đang dùng phiên bản mới nhất", now);
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        s.app.update_status = UpdateStatus::Error(msg.clone());
                        s.app.set_toast(format!("Lỗi kiểm tra cập nhật: {msg}"), now);
                    }
                }
            });
            busy.store(false, Ordering::SeqCst);
        });
    });

    let app_handle_upd = handle.clone();
    let app_exe = exe_path.clone();
    let app_ext = ext_dir.clone();
    let app_busy = Arc::clone(&update_in_flight);
    let app_restart = Arc::clone(&restart_requested);
    let update_apply_cb: Arc<dyn Fn(UpdateInfo) + Send + Sync> = Arc::new(move |info| {
        if app_busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        spawn_apply_update(
            app_handle_upd.clone(),
            info,
            app_exe.clone(),
            app_ext.clone(),
            Arc::clone(&app_busy),
            Arc::clone(&app_restart),
            false,
        );
    });

    let url_handle = handle.clone();
    let open_url_cb: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |url| {
        if let Err(err) = updater::open_changelog_url(&url, updater::DEFAULT_REPO) {
            let msg = err.to_string();
            url_handle.update(move |s, _| {
                s.app
                    .set_toast(format!("Không mở được changelog: {msg}"), now_ms());
            });
        }
    });

    handle.update(move |s, _| {
        s.update_check = Some(update_check_cb);
        s.update_apply = Some(update_apply_cb);
        s.open_url = Some(open_url_cb);
    });

    // Silent periodic background update check (15s after startup, then every 6h).
    let bg_handle = handle.clone();
    let bg_exe = exe_path.clone();
    let bg_ext = ext_dir.clone();
    let bg_busy = Arc::clone(&update_in_flight);
    let bg_restart = Arc::clone(&restart_requested);
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(15));
        loop {
            let (tx_state, rx_state) = std::sync::mpsc::sync_channel(1);
            let h_chk = bg_handle.clone();
            h_chk.update(move |s, _| {
                let already = matches!(
                    s.app.update_status,
                    UpdateStatus::Available(_)
                        | UpdateStatus::Applying { .. }
                        | UpdateStatus::Restarting { .. }
                );
                let _ = tx_state.send((already, s.app.settings.auto_update));
            });
            let (skip, auto_update) = rx_state
                .recv_timeout(Duration::from_secs(2))
                .unwrap_or((false, false));
            if !skip
                && bg_busy
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                let mut handed_off = false;
                if let Ok(Some(info)) =
                    updater::check_for_update(&bg_exe, &bg_ext, updater::DEFAULT_REPO)
                {
                    if auto_update {
                        handed_off = true;
                        spawn_apply_update(
                            bg_handle.clone(),
                            info,
                            bg_exe.clone(),
                            bg_ext.clone(),
                            Arc::clone(&bg_busy),
                            Arc::clone(&bg_restart),
                            true,
                        );
                    } else {
                        let ver = info.latest_version.clone();
                        let method = info.method.label();
                        bg_handle.update(move |s, _| {
                            s.app.update_status = UpdateStatus::Available(info);
                            s.app.set_toast(format!("Có bản mới v{ver} ({method})"), now_ms());
                        });
                    }
                }
                if !handed_off {
                    bg_busy.store(false, Ordering::SeqCst);
                }
            }
            thread::sleep(Duration::from_millis(updater::CHECK_INTERVAL_MS as u64));
        }
    });

    // Wire in-process multi-MIME copy-back + self-copy suppression.
    let copy_guard_ui = Arc::clone(&self_copy_guard);
    let copy_guard_merged = Arc::clone(&self_copy_guard);
    let copy_images_dir = images_dir.clone();
    let copy_sink: Arc<dyn Fn(&Clip, bool, &mut Tx) + Send + Sync> =
        Arc::new(move |clip: &Clip, plain_text: bool, tx: &mut Tx| {
            mark_clip_self_copy(
                &mut copy_guard_ui.lock().unwrap_or_else(|e| e.into_inner()),
                clip,
                now_ms(),
            );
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
            if clip.kind == ClipKind::File
                && let Some(raw) = clip.text_content.as_deref()
                && let Some(payloads) = build_file_clipboard_payloads(raw)
            {
                if plain_text {
                    tx.copy(payloads.plain_paths);
                } else {
                    tx.copy_formats(
                        ClipboardOffer::new()
                            .mime(GNOME_COPIED_FILES_MIME, payloads.gnome_copied_files)
                            .mime(URI_LIST_MIME, payloads.uri_list)
                            .text(payloads.plain_paths),
                    );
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
                            mark_clip_self_copy(
                                &mut g.lock().unwrap_or_else(|e| e.into_inner()),
                                &clip,
                                now,
                            );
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
                        let copy_res: Result<(), String> = if clip.kind == ClipKind::File
                            && let Some(raw) = clip.text_content.as_deref()
                            && let Some(payloads) = build_file_clipboard_payloads(raw)
                        {
                            let offer = ClipboardOffer::new()
                                .mime(GNOME_COPIED_FILES_MIME, payloads.gnome_copied_files)
                                .mime(URI_LIST_MIME, payloads.uri_list)
                                .text(payloads.plain_paths);
                            rune::clipboard::clipboard_write_formats(offer).or_else(|_| {
                                copy_via_wl_copy(&clip, &dispatch_images, false)
                                    .map_err(|e| e.to_string())
                            })
                        } else {
                            copy_via_wl_copy(&clip, &dispatch_images, false)
                                .map_err(|e| e.to_string())
                        };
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
                            Err(e) => IpcResponse::err(e),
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
    if restart_requested.load(Ordering::SeqCst) {
        let _ = Command::new(&exe_path)
            .arg("daemon")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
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
        Some("version" | "--version" | "-V") => {
            println!("cliprune {}", updater::CURRENT_VERSION);
            0
        }
        Some("update") => {
            let check_only = args.iter().any(|a| a == "--check");
            let exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("cliprune: cannot locate executable: {e}");
                    std::process::exit(1);
                }
            };
            let ext_dir = updater::default_extension_dir();
            match updater::check_for_update(&exe, &ext_dir, updater::DEFAULT_REPO) {
                Ok(None) => {
                    println!("cliprune {} is up to date.", updater::CURRENT_VERSION);
                    0
                }
                Ok(Some(info)) if check_only => {
                    println!(
                        "Update available: v{} -> v{} ({}, {} bytes)\n{}",
                        info.current_version,
                        info.latest_version,
                        info.method.label(),
                        info.download_size,
                        info.release_url
                    );
                    0
                }
                Ok(Some(info)) => {
                    println!(
                        "Updating v{} -> v{} ({}, {} bytes)...",
                        info.current_version,
                        info.latest_version,
                        info.method.label(),
                        info.download_size
                    );
                    match updater::apply_update(&info, &exe, &ext_dir, updater::DEFAULT_REPO, |st| {
                        println!("  {st}");
                    }) {
                        Ok(outcome) => {
                            let daemon_running = send_request(&sock, &IpcRequest::Status).is_ok();
                            if daemon_running {
                                let _ = send_request(&sock, &IpcRequest::Quit);
                                for _ in 0..30 {
                                    if send_request(&sock, &IpcRequest::Status).is_err() {
                                        break;
                                    }
                                    thread::sleep(Duration::from_millis(100));
                                }
                                match Command::new(&exe)
                                    .arg("daemon")
                                    .stdin(Stdio::null())
                                    .stdout(Stdio::null())
                                    .stderr(Stdio::null())
                                    .spawn()
                                {
                                    Ok(_) => println!("Updated to v{} and restarted daemon.", outcome.version),
                                    Err(e) => {
                                        eprintln!("Updated to v{}, but failed to restart daemon: {e}", outcome.version);
                                        std::process::exit(1);
                                    }
                                }
                            } else {
                                println!("Updated to v{} ({}).", outcome.version, outcome.method.label());
                            }
                            if outcome.extension_updated {
                                println!("GNOME extension updated — log out and back in to reload it.");
                            } else if outcome.extension_symlink_skipped {
                                println!("GNOME extension is a symlink; left untouched.");
                            }
                            0
                        }
                        Err(e) => {
                            eprintln!("cliprune: update failed: {e}");
                            1
                        }
                    }
                }
                Err(e) => {
                    eprintln!("cliprune: update check failed: {e}");
                    1
                }
            }
        }
        Some("patch-gen") => match (args.get(1), args.get(2), args.get(3)) {
            (Some(old_bin), Some(new_bin), Some(out_patch)) => {
                match updater::generate_patch_file(
                    Path::new(old_bin),
                    Path::new(new_bin),
                    Path::new(out_patch),
                ) {
                    Ok((size, sha)) => {
                        println!("{size} {sha}");
                        0
                    }
                    Err(e) => {
                        eprintln!("cliprune: patch-gen failed: {e}");
                        1
                    }
                }
            }
            _ => {
                eprintln!("Usage: cliprune patch-gen <old-bin> <new-bin> <out-patch>");
                2
            }
        },
        Some("ext-hash") => {
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("gnome-extension/cliprune@cliprune.local"));
            match updater::hash_extension_dir(&dir) {
                Ok(Some(hash)) => {
                    println!("{hash}");
                    0
                }
                Ok(None) => {
                    eprintln!("cliprune: no extension files found in {}", dir.display());
                    1
                }
                Err(e) => {
                    eprintln!("cliprune: ext-hash failed: {e}");
                    1
                }
            }
        }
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
                "Unknown command: {other}\nUsage: cliprune [daemon [--show] | toggle | show | hide | stack [toggle|next] | settings | pause | resume | autostart [on|off|status] | update [--check] | version | status | quit]"
            );
            2
        }
    };
    if code != 0 {
        std::process::exit(code);
    }
}
