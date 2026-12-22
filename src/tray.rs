use std::sync::Arc;

use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use crate::ipc::IpcRequest;
use crate::ui::UiModel;

fn cliprune_tray_icon(paused: bool) -> TrayIcon {
    const SIZE: u32 = 32;
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    let body_rgb = if paused { [148, 163, 184] } else { [59, 130, 246] };
    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = ((y * SIZE + x) * 4) as usize;
            let in_board = (6..=25).contains(&x) && (8..=27).contains(&y);
            let in_clip = (11..=20).contains(&x) && (4..=10).contains(&y);
            let inner = (10..=21).contains(&x) && (13..=23).contains(&y);
            let line1 = (11..=20).contains(&x) && (15..=16).contains(&y);
            let line2 = (11..=18).contains(&x) && (19..=20).contains(&y);
            let (rgb, a) = if in_clip {
                ([241, 245, 249], 255)
            } else if line1 || line2 {
                ([255, 255, 255], 255)
            } else if inner {
                (body_rgb, 255)
            } else if in_board {
                (body_rgb, 240)
            } else {
                ([0, 0, 0], 0)
            };
            pixels[idx..idx + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
        }
    }
    TrayIcon::rgba(SIZE, SIZE, pixels)
}

fn build_menu(paused: bool) -> Vec<TrayItem> {
    vec![
        TrayItem::action("toggle", "Toggle ClipRune"),
        TrayItem::action("stack", "Paste Stack"),
        TrayItem::check("pause", "Pause Recording", paused),
        TrayItem::action("settings", "Settings"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit"),
    ]
}

pub fn start_tray(
    _app_handle: AppHandle<UiModel>,
    on_cmd: Arc<dyn Fn(IpcRequest) + Send + Sync>,
    paused: bool,
) -> Option<Tray> {
    let spec = TraySpec::new("local.cliprune", "ClipRune", cliprune_tray_icon(paused))
        .tooltip(if paused {
            "ClipRune (Paused)"
        } else {
            "ClipRune — Clipboard History"
        })
        .menu(build_menu(paused));
    Tray::new(spec, move |event| match event {
        TrayEvent::Activate { token } => on_cmd(IpcRequest::Toggle {
            activation_token: token,
        }),
        TrayEvent::Menu(id) => match id.as_str() {
            "toggle" => on_cmd(IpcRequest::Toggle {
                activation_token: None,
            }),
            "stack" => on_cmd(IpcRequest::Stack {
                activation_token: None,
            }),
            "pause" => on_cmd(IpcRequest::PauseToggle),
            "settings" => on_cmd(IpcRequest::Settings {
                activation_token: None,
            }),
            "quit" => on_cmd(IpcRequest::Quit),
            _ => {}
        },
        _ => {}
    })
    .ok()
}

pub fn update_tray(tray: &Tray, paused: bool) {
    let _ = tray.set_icon(cliprune_tray_icon(paused));
    tray.set_menu(build_menu(paused));
    tray.set_tooltip(if paused {
        "ClipRune (Paused)"
    } else {
        "ClipRune — Clipboard History"
    });
}
