import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const MAX_IMAGE_BYTES = 5 * 1024 * 1024;
const MAX_TEXT_BYTES = 700 * 1024;
const MAX_HTML_BYTES = 200 * 1024;
const MAX_IPC_BYTES = 960 * 1024;
const SECRET_HINT_MIME = 'x-kde-passwordManagerHint';
const TEXT_DECODER = new TextDecoder('utf-8');
const TEXT_ENCODER = new TextEncoder();

function runtimeDir() {
    return GLib.get_user_runtime_dir() || `/tmp/cliprune-${GLib.get_real_name()}`;
}

function socketPath() {
    return GLib.build_filenamev([runtimeDir(), 'cliprune.sock']);
}

function tempImageDir() {
    return GLib.build_filenamev([runtimeDir(), 'cliprune']);
}

function isClipRuneWindow(win) {
    if (!win)
        return false;
    const wm = (win.get_wm_class?.() || '').toLowerCase();
    const gtkId = (win.get_gtk_application_id?.() || '').toLowerCase();
    const title = (win.get_title?.() || '').toLowerCase();
    return wm === 'cliprune' || wm.includes('cliprune')
        || gtkId === 'cliprune' || gtkId.includes('cliprune')
        || title === 'cliprune';
}

const TERMINAL_IDS = [
    'gnome-terminal',
    'org.gnome.terminal',
    'kgx',
    'org.gnome.console',
    'ptyxis',
    'org.gnome.ptyxis',
    'alacritty',
    'kitty',
    'wezterm',
    'foot',
    'tilix',
    'konsole',
    'terminator',
    'xterm',
    'urxvt',
    'ghostty',
    'warp',
    'tabby',
    'hyper',
    'rio',
    'sakura',
    'xfce4-terminal',
    'mate-terminal',
    'st-256color',
];

function isTerminalWindow(win) {
    if (!win)
        return false;
    const wm = (win.get_wm_class?.() || '').toLowerCase();
    const gtkId = (win.get_gtk_application_id?.() || '').toLowerCase();
    return TERMINAL_IDS.some(id => wm.includes(id) || gtkId.includes(id));
}

function hasMime(mimes, target) {
    const lower = target.toLowerCase();
    return mimes.some(m => {
        const ml = m.toLowerCase();
        return ml === lower || ml.startsWith(`${lower};`);
    });
}

function pickMime(mimes, target) {
    const lower = target.toLowerCase();
    return mimes.find(m => m === target)
        || mimes.find(m => m.toLowerCase() === lower)
        || mimes.find(m => m.toLowerCase().startsWith(`${lower};`))
        || null;
}

function collectTextMimes(mimes) {
    const preferred = [
        'text/plain;charset=utf-8',
        'text/plain',
        'UTF8_STRING',
        'STRING',
    ];
    const out = [];
    const add = (m) => {
        if (m && !out.includes(m))
            out.push(m);
    };
    for (const target of preferred) {
        for (const m of mimes) {
            if (m === target)
                add(m);
        }
    }
    for (const target of preferred) {
        const lower = target.toLowerCase();
        for (const m of mimes) {
            if (m.toLowerCase() === lower)
                add(m);
        }
    }
    for (const m of mimes) {
        if (m.toLowerCase().startsWith('text/plain;'))
            add(m);
    }
    return out;
}

export default class ClipRuneBridgeExtension extends Extension {
    enable() {
        this._conn = null;
        this._inStream = null;
        this._outStream = null;
        this._writeQueue = [];
        this._writing = false;
        this._cancellable = new Gio.Cancellable();
        this._reconnectTimer = 0;
        this._backoffMs = 2000;
        this._seq = 0;
        this._destroyed = false;
        this._lastPlacement = {
            layout: 'bottom_strip',
            dock_edge: 'bottom',
            quick_look: false,
            visible: false,
        };
        this._clipWindow = null;
        this._prevWindow = null;
        this._winSignals = [];

        this._placeTimer = 0;
        this._settleTimer = 0;
        this._pasteTimer = 0;
        this._pasteReleaseTimer = 0;
        this._vkbd = null;
        this._placing = false;
        this._selection = global.display.get_selection();
        this._selHandlerId = this._selection.connect(
            'owner-changed',
            (_sel, selType, _source) => {
                if (selType === Meta.SelectionType.SELECTION_CLIPBOARD)
                    this._onClipboardChanged().catch(err => console.error('[ClipRune] clipboard error:', err));
            }
        );

        this._winCreatedId = global.display.connect('window-created', (_d, win) => {
            this._maybeTrackWindow(win);
        });
        this._wmMapId = global.window_manager.connect('map', (_wm, actor) => {
            const w = actor?.meta_window || actor?.get_meta_window?.();
            if (w && isClipRuneWindow(w)) {
                this._maybeTrackWindow(w);
                if (this._lastPlacement.visible)
                    this._schedulePlacement(this._lastPlacement);
            }
        });
        this._focusWinId = global.display.connect('notify::focus-window', () => {
            const w = global.display.get_focus_window();
            if (w && !isClipRuneWindow(w))
                this._prevWindow = w;
        });

        for (const actor of global.get_window_actors()) {
            const w = actor.get_meta_window();
            if (isClipRuneWindow(w))
                this._maybeTrackWindow(w);
        }

        this._connectSocket();
    }

    disable() {
        this._destroyed = true;
        if (this._reconnectTimer) {
            GLib.source_remove(this._reconnectTimer);
            this._reconnectTimer = 0;
        }
        if (this._placeTimer) {
            GLib.source_remove(this._placeTimer);
            this._placeTimer = 0;
        }
        if (this._settleTimer) {
            GLib.source_remove(this._settleTimer);
            this._settleTimer = 0;
        }
        if (this._pasteTimer) {
            GLib.source_remove(this._pasteTimer);
            this._pasteTimer = 0;
        }
        if (this._pasteReleaseTimer) {
            GLib.source_remove(this._pasteReleaseTimer);
            this._pasteReleaseTimer = 0;
        }
        this._vkbd = null;
        if (this._selHandlerId) {
            this._selection.disconnect(this._selHandlerId);
            this._selHandlerId = 0;
        }
        if (this._winCreatedId) {
            global.display.disconnect(this._winCreatedId);
            this._winCreatedId = 0;
        }
        if (this._wmMapId) {
            global.window_manager.disconnect(this._wmMapId);
            this._wmMapId = 0;
        }
        if (this._focusWinId) {
            global.display.disconnect(this._focusWinId);
            this._focusWinId = 0;
        }
        this._disconnectTrackedWindow();
        this._closeSocket();
        if (this._cancellable) {
            this._cancellable.cancel();
            this._cancellable = null;
        }
        this._prevWindow = null;
    }

    _disconnectTrackedWindow() {
        if (this._clipWindow) {
            for (const id of this._winSignals)
                this._clipWindow.disconnect(id);
        }
        this._winSignals = [];
        this._clipWindow = null;
    }

    _schedulePlacement(place) {
        this._lastPlacement = place;
        if (this._placeTimer)
            GLib.source_remove(this._placeTimer);
        this._placeTimer = GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
            this._placeTimer = 0;
            this._applyPlacement(this._lastPlacement);
            return GLib.SOURCE_REMOVE;
        });
    }

    _scheduleSettlePosition() {
        if (this._settleTimer)
            GLib.source_remove(this._settleTimer);
        this._settleTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 60, () => {
            this._settleTimer = 0;
            this._repositionOnly(this._lastPlacement);
            return GLib.SOURCE_REMOVE;
        });
    }

    _findOrTrackClipWindow() {
        if (this._clipWindow && this._clipWindow.get_compositor_private?.())
            return this._clipWindow;
        for (const actor of global.get_window_actors()) {
            const w = actor.get_meta_window?.();
            if (isClipRuneWindow(w)) {
                this._maybeTrackWindow(w);
                if (w.get_compositor_private?.())
                    return w;
            }
        }
        return null;
    }

    _maybeTrackWindow(win) {
        if (!isClipRuneWindow(win))
            return;
        if (this._clipWindow === win)
            return;
        this._disconnectTrackedWindow();
        this._clipWindow = win;
        this._winSignals.push(win.connect('shown', () => {
            this._schedulePlacement(this._lastPlacement);
        }));
        this._winSignals.push(win.connect('size-changed', () => {
            if (!this._placing && this._lastPlacement.visible)
                this._scheduleSettlePosition();
        }));
        this._winSignals.push(win.connect('unmanaged', () => {
            this._disconnectTrackedWindow();
            this._restorePrevFocus();
        }));
        if (win.get_compositor_private?.() && this._lastPlacement.visible)
            this._schedulePlacement(this._lastPlacement);
    }

    _restorePrevFocus() {
        const prev = this._prevWindow;
        if (prev && prev.get_compositor_private?.()) {
            try {
                prev.activate(global.get_current_time());
            } catch (_e) {
                // Window closed in the meantime.
            }
        }
    }

    _canVirtualPaste() {
        try {
            return Boolean(Clutter.get_default_backend?.()?.get_default_seat?.()?.create_virtual_device);
        } catch (_e) {
            return false;
        }
    }

    _ensureVirtualKeyboard() {
        if (this._vkbd)
            return this._vkbd;
        const backend = Clutter.get_default_backend?.();
        const seat = backend?.get_default_seat?.();
        if (!seat?.create_virtual_device)
            return null;
        this._vkbd = seat.create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
        return this._vkbd;
    }

    _performPaste() {
        if (this._pasteTimer) {
            GLib.source_remove(this._pasteTimer);
            this._pasteTimer = 0;
        }
        if (this._pasteReleaseTimer) {
            GLib.source_remove(this._pasteReleaseTimer);
            this._pasteReleaseTimer = 0;
        }
        this._restorePrevFocus();
        this._pasteTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 120, () => {
            this._pasteTimer = 0;
            try {
                const target = global.display.get_focus_window() || this._prevWindow;
                if (!target || isClipRuneWindow(target))
                    return GLib.SOURCE_REMOVE;
                const vkbd = this._ensureVirtualKeyboard();
                if (!vkbd)
                    return GLib.SOURCE_REMOVE;
                const useShift = isTerminalWindow(target);
                const vKey = useShift ? Clutter.KEY_V : Clutter.KEY_v;
                const now = GLib.get_monotonic_time();
                vkbd.notify_keyval(now, Clutter.KEY_Control_L, Clutter.KeyState.PRESSED);
                if (useShift)
                    vkbd.notify_keyval(now, Clutter.KEY_Shift_L, Clutter.KeyState.PRESSED);
                vkbd.notify_keyval(now, vKey, Clutter.KeyState.PRESSED);

                this._pasteReleaseTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 25, () => {
                    this._pasteReleaseTimer = 0;
                    try {
                        const rel = GLib.get_monotonic_time();
                        vkbd.notify_keyval(rel, vKey, Clutter.KeyState.RELEASED);
                        if (useShift)
                            vkbd.notify_keyval(rel, Clutter.KEY_Shift_L, Clutter.KeyState.RELEASED);
                        vkbd.notify_keyval(rel, Clutter.KEY_Control_L, Clutter.KeyState.RELEASED);
                    } catch (err) {
                        console.error('[ClipRune] virtual paste release failed:', err);
                    }
                    return GLib.SOURCE_REMOVE;
                });
            } catch (err) {
                console.error('[ClipRune] virtual paste failed:', err);
            }
            return GLib.SOURCE_REMOVE;
        });
    }

    _computeCoords(place, wa, measuredW, measuredH) {
        let x = wa.x;
        let y = wa.y;
        const maxW = Math.max(420, wa.width - 32);
        const maxH = Math.max(240, wa.height - 32);
        let w = wa.width;
        let h = Math.min(368, wa.height);

        if (place.layout === 'spotlight') {
            w = measuredW || Math.min(place.width || 1060, maxW);
            h = measuredH || Math.min(place.height || 640, maxH);
            x = wa.x + Math.round((wa.width - w) / 2);
            y = wa.y + Math.round((wa.height - h) / 2);
        } else if (place.layout === 'floating_dock') {
            const edge = place.dock_edge || 'bottom';
            if (edge === 'left' || edge === 'right') {
                const defaultW = place.modal_open ? 720 : (place.quick_look ? 900 : 400);
                const defaultH = place.modal_open ? 620 : 760;
                w = measuredW || Math.min(place.width || defaultW, maxW);
                h = measuredH || Math.min(place.height || defaultH, maxH);
                x = edge === 'left' ? wa.x + 14 : wa.x + wa.width - w - 14;
                y = wa.y + Math.round((wa.height - h) / 2);
            } else {
                const defaultH = (place.quick_look || place.modal_open) ? 660 : 356;
                w = measuredW || Math.min(place.width || 1240, maxW);
                h = measuredH || Math.min(place.height || defaultH, maxH);
                x = wa.x + Math.round((wa.width - w) / 2);
                y = edge === 'top' ? wa.y + 14 : wa.y + wa.height - h - 14;
            }
        } else {
            const defaultH = place.modal_open ? 620 : 368;
            w = wa.width;
            h = measuredH || Math.min(place.height || defaultH, place.modal_open ? maxH : wa.height);
            x = wa.x;
            y = wa.y + wa.height - h;
        }
        return {x, y, w, h};
    }

    _repositionOnly(place) {
        if (!place.visible)
            return;
        const win = this._findOrTrackClipWindow();
        if (!win)
            return;
        try {
            const monitor = Main.layoutManager.currentMonitor
                ? Main.layoutManager.currentMonitor.index
                : Main.layoutManager.primaryIndex;
            const wa = Main.layoutManager.getWorkAreaForMonitor(monitor);
            const rect = win.get_frame_rect();
            const {x, y} = this._computeCoords(place, wa, rect.width, rect.height);
            this._placing = true;
            try {
                win.move_frame(true, x, y);
            } finally {
                this._placing = false;
            }
        } catch (_e) {
            // Best-effort reposition.
        }
    }

    _applyPlacement(place) {
        this._lastPlacement = place;
        if (!place.visible) {
            if (this._settleTimer) {
                GLib.source_remove(this._settleTimer);
                this._settleTimer = 0;
            }
            this._restorePrevFocus();
            return;
        }
        const win = this._findOrTrackClipWindow();
        if (!win)
            return;
        try {
            const monitor = Main.layoutManager.currentMonitor
                ? Main.layoutManager.currentMonitor.index
                : Main.layoutManager.primaryIndex;
            const wa = Main.layoutManager.getWorkAreaForMonitor(monitor);
            const {x, y, w, h} = this._computeCoords(place, wa, 0, 0);
            this._placing = true;
            try {
                win.make_above();
                win.move_resize_frame(true, x, y, w, h);
                win.move_frame(true, x, y);
                win.activate(global.get_current_time());
            } finally {
                this._placing = false;
            }
            this._scheduleSettlePosition();
        } catch (_e) {
            // Best-effort placement.
        }
    }

    _closeSocket() {
        this._inStream = null;
        this._outStream = null;
        this._writeQueue = [];
        this._writing = false;
        if (this._conn) {
            try {
                this._conn.close(null);
            } catch (_e) {}
            this._conn = null;
        }
    }

    _scheduleReconnect() {
        if (this._destroyed || this._reconnectTimer)
            return;
        const delay = this._backoffMs;
        this._backoffMs = Math.min(this._backoffMs * 2, 10000);
        this._reconnectTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, delay, () => {
            this._reconnectTimer = 0;
            this._connectSocket();
            return GLib.SOURCE_REMOVE;
        });
    }

    _connectSocket() {
        if (this._destroyed || this._conn)
            return;
        const path = socketPath();
        if (!GLib.file_test(path, GLib.FileTest.EXISTS)) {
            this._scheduleReconnect();
            return;
        }
        const client = new Gio.SocketClient();
        const addr = Gio.UnixSocketAddress.new(path);
        client.connect_async(addr, this._cancellable, (c, res) => {
            if (this._destroyed)
                return;
            try {
                this._conn = c.connect_finish(res);
                this._backoffMs = 2000;
                this._inStream = new Gio.DataInputStream({
                    base_stream: this._conn.get_input_stream(),
                });
                this._outStream = this._conn.get_output_stream();
                this._sendJson({cmd: 'ext-hello', can_paste: this._canVirtualPaste()});
                this._readLoop();
            } catch (_e) {
                this._closeSocket();
                this._scheduleReconnect();
            }
        });
    }

    _readLoop() {
        if (this._destroyed || !this._inStream)
            return;
        this._inStream.read_line_async(GLib.PRIORITY_DEFAULT, this._cancellable, (stream, res) => {
            if (this._destroyed)
                return;
            try {
                const [bytes] = stream.read_line_finish_utf8(res);
                if (bytes === null) {
                    this._closeSocket();
                    this._scheduleReconnect();
                    return;
                }
                if (bytes.trim().length > 0) {
                    try {
                        const msg = JSON.parse(bytes);
                        if (msg.event === 'place')
                            this._applyPlacement(msg);
                        else if (msg.event === 'paste')
                            this._performPaste();
                    } catch (_e) {}
                }
                this._readLoop();
            } catch (_e) {
                this._closeSocket();
                this._scheduleReconnect();
            }
        });
    }

    _sendJson(obj) {
        if (!this._outStream)
            return;
        const payload = `${JSON.stringify(obj)}\n`;
        const bytes = TEXT_ENCODER.encode(payload);
        if (bytes.length > MAX_IPC_BYTES)
            return;
        this._writeQueue.push(new GLib.Bytes(bytes));
        this._drainWriteQueue();
    }

    _drainWriteQueue() {
        if (this._writing || !this._outStream || this._writeQueue.length === 0)
            return;
        this._writing = true;
        const next = this._writeQueue.shift();
        this._outStream.write_bytes_async(
            next,
            GLib.PRIORITY_DEFAULT,
            this._cancellable,
            (stream, res) => {
                this._writing = false;
                try {
                    stream.write_bytes_finish(res);
                    this._drainWriteQueue();
                } catch (_e) {
                    this._closeSocket();
                    this._scheduleReconnect();
                }
            }
        );
    }

    _transferMime(mime, maxBytes) {
        return new Promise((resolve) => {
            const mem = Gio.MemoryOutputStream.new_resizable();
            this._selection.transfer_async(
                Meta.SelectionType.SELECTION_CLIPBOARD,
                mime,
                maxBytes,
                mem,
                this._cancellable,
                (sel, res) => {
                    try {
                        sel.transfer_finish(res);
                        mem.close(null);
                        const gbytes = mem.steal_as_bytes();
                        if (!gbytes) {
                            resolve(null);
                            return;
                        }
                        const arr = gbytes.toArray();
                        resolve(arr.length <= maxBytes ? arr : null);
                    } catch (err) {
                        console.error('[ClipRune] transfer_async failed:', mime, err);
                        resolve(null);
                    }
                }
            );
        });
    }

    async _onClipboardChanged() {
        if (this._destroyed || !this._conn)
            return;

        const focusWin = global.display.get_focus_window();
        if (isClipRuneWindow(focusWin))
            return;

        const tracker = Shell.WindowTracker.get_default();
        const focusApp = tracker?.focus_app || null;
        const sourceApp = focusApp?.get_name?.() || null;
        const sourceAppId = focusApp?.get_id?.() || null;

        let mimeTypes = [];
        try {
            mimeTypes = this._selection.get_mimetypes(Meta.SelectionType.SELECTION_CLIPBOARD) || [];
        } catch (err) {
            console.error('[ClipRune] get_mimetypes failed:', err);
            return;
        }
        if (mimeTypes.length === 0)
            return;

        if (hasMime(mimeTypes, SECRET_HINT_MIME)) {
            const secretMime = pickMime(mimeTypes, SECRET_HINT_MIME);
            const raw = secretMime ? await this._transferMime(secretMime, 256) : null;
            const hint = raw ? TEXT_DECODER.decode(raw).trim().toLowerCase() : '';
            if (hint === 'secret') {
                this._sendJson({cmd: 'ingest', mime_types: mimeTypes, password_secret: true});
                return;
            }
        }

        const hasText = hasMime(mimeTypes, 'text/plain')
            || hasMime(mimeTypes, 'UTF8_STRING')
            || hasMime(mimeTypes, 'STRING');
        const hasUri = hasMime(mimeTypes, 'text/uri-list');
        const hasPng = hasMime(mimeTypes, 'image/png');

        if (hasUri) {
            const uriMime = pickMime(mimeTypes, 'text/uri-list');
            const raw = uriMime ? await this._transferMime(uriMime, MAX_TEXT_BYTES) : null;
            if (!raw || raw.length === 0)
                return;
            this._sendJson({
                cmd: 'ingest',
                mime_types: mimeTypes,
                uri_list: TEXT_DECODER.decode(raw),
                source_app: sourceApp,
                source_app_id: sourceAppId,
                password_secret: false,
            });
            return;
        }

        if (hasPng && !hasText) {
            const pngMime = pickMime(mimeTypes, 'image/png');
            const raw = pngMime ? await this._transferMime(pngMime, MAX_IMAGE_BYTES) : null;
            if (!raw || raw.length === 0 || raw.length > MAX_IMAGE_BYTES)
                return;
            const dir = tempImageDir();
            GLib.mkdir_with_parents(dir, 0o700);
            this._seq += 1;
            const path = GLib.build_filenamev([
                dir,
                `incoming-${Date.now()}-${this._seq}.png`,
            ]);
            try {
                const file = Gio.File.new_for_path(path);
                const stream = file.replace(
                    null,
                    false,
                    Gio.FileCreateFlags.PRIVATE | Gio.FileCreateFlags.REPLACE_DESTINATION,
                    this._cancellable
                );
                stream.write_all(raw, this._cancellable);
                stream.close(null);
                this._sendJson({
                    cmd: 'ingest',
                    mime_types: mimeTypes,
                    image_temp_path: path,
                    source_app: sourceApp,
                    source_app_id: sourceAppId,
                    password_secret: false,
                });
            } catch (err) {
                console.error('[ClipRune] failed to save temp image:', err);
            }
            return;
        }

        if (hasText) {
            let text = null;
            for (const mime of collectTextMimes(mimeTypes)) {
                const raw = await this._transferMime(mime, MAX_TEXT_BYTES);
                if (!raw || raw.length === 0)
                    continue;
                const decoded = TEXT_DECODER.decode(raw);
                if (decoded.trim().length > 0) {
                    text = decoded;
                    break;
                }
            }
            if (text === null)
                return;
            let html = null;
            if (hasMime(mimeTypes, 'text/html')) {
                const htmlMime = pickMime(mimeTypes, 'text/html');
                const hRaw = htmlMime ? await this._transferMime(htmlMime, MAX_HTML_BYTES) : null;
                if (hRaw && hRaw.length > 0 && hRaw.length <= MAX_HTML_BYTES)
                    html = TEXT_DECODER.decode(hRaw);
            }
            this._sendJson({
                cmd: 'ingest',
                mime_types: mimeTypes,
                text,
                html,
                source_app: sourceApp,
                source_app_id: sourceAppId,
                password_secret: false,
            });
        }
    }
}
