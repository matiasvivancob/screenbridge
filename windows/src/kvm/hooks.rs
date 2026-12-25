use super::*;
pub(super) const NORM: [(u32, i32); 85] = [
    (0x01, 0x29), (0x02, 0x1E), (0x03, 0x1F), (0x04, 0x20), (0x05, 0x21), (0x06, 0x22), (0x07, 0x23), (0x08, 0x24), (0x09, 0x25), (0x0A, 0x26),
    (0x0B, 0x27), (0x0C, 0x2D), (0x0D, 0x2E), (0x0E, 0x2A), (0x0F, 0x2B), (0x10, 0x14), (0x11, 0x1A), (0x12, 0x08), (0x13, 0x15), (0x14, 0x17),
    (0x15, 0x1C), (0x16, 0x18), (0x17, 0x0C), (0x18, 0x12), (0x19, 0x13), (0x1A, 0x2F), (0x1B, 0x30), (0x1C, 0x28), (0x1D, 0xE0), (0x1E, 0x04),
    (0x1F, 0x16), (0x20, 0x07), (0x21, 0x09), (0x22, 0x0A), (0x23, 0x0B), (0x24, 0x0D), (0x25, 0x0E), (0x26, 0x0F), (0x27, 0x33), (0x28, 0x34),
    (0x29, 0x35), (0x2A, 0xE1), (0x2B, 0x31), (0x2C, 0x1D), (0x2D, 0x1B), (0x2E, 0x06), (0x2F, 0x19), (0x30, 0x05), (0x31, 0x11), (0x32, 0x10),
    (0x33, 0x36), (0x34, 0x37), (0x35, 0x38), (0x36, 0xE5), (0x37, 0x55), (0x38, 0xE3), (0x39, 0x2C), (0x3A, 0x39), (0x3B, 0x3A), (0x3C, 0x3B),
    (0x3D, 0x3C), (0x3E, 0x3D), (0x3F, 0x3E), (0x40, 0x3F), (0x41, 0x40), (0x42, 0x41), (0x43, 0x42), (0x44, 0x43), (0x45, 0x53), (0x46, 0x47),
    (0x47, 0x5F), (0x48, 0x60), (0x49, 0x61), (0x4A, 0x56), (0x4B, 0x5C), (0x4C, 0x5D), (0x4D, 0x5E), (0x4E, 0x57), (0x4F, 0x59), (0x50, 0x5A),
    (0x51, 0x5B), (0x52, 0x62), (0x53, 0x63), (0x56, 0x64), (0x57, 0x44),
];
pub(super) const NORM_LAST: (u32, i32) = (0x58, 0x45);
/// Extended (E0) keys.
pub(super) const EXT: [(u32, i32); 22] = [
    (0x1C, 0x58), (0x1D, 0xE4), (0x35, 0x54), (0x36, 0xE5), (0x37, 0x46), (0x38, 0xE7), (0x45, 0x53), (0x47, 0x4A), (0x48, 0x52), (0x49, 0x4B), (0x4B, 0x50),
    (0x4D, 0x4F), (0x4F, 0x4D), (0x50, 0x51), (0x51, 0x4E), (0x52, 0x49), (0x53, 0x4C), (0x5B, 0xE2), (0x5C, 0xE6), (0x5D, 0x65), (0, 0), (0, 0),
];
pub(super) const MOD_L: [i32; 3] = [0xE0, 0xE2, 0xE3]; // Control, Option, Command
pub(super) const MOD_R: [i32; 3] = [0xE4, 0xE6, 0xE7];

pub(super) fn key_usage(scan: u32, e: bool) -> Option<i32> {
    let table: &[(u32, i32)] = if e { &EXT[..20] } else { &NORM };
    table.iter().chain(if e { None } else { Some(&NORM_LAST) }).find(|k| k.0 == scan).map(|k| k.1)
}

/// Ctrl / Alt / Win (left or right) -> the Mac modifier chosen in settings. AltGr's fake LCtrl (scan 0x21D) is not
/// 0x1D, so it is dropped as before.
pub(super) fn mod_usage(scan: u32, e: bool) -> Option<i32> {
    let kind = match scan {
        0x1D => 0,
        0x38 => 1,
        0x5B | 0x5C if e => 2,
        _ => return None,
    };
    let right = if kind == 2 { scan == 0x5C } else { e };
    // The Deck gets the keys as they are: Ctrl, Alt, Win.
    let m = if DECK.load(SeqCst) { kind } else { cfg().mods[kind].min(2) };
    Some((if right { MOD_R } else { MOD_L })[m])
}

pub(super) fn consumer_usage(vk: u32) -> Option<i32> {
    Some(match vk {
        0xAD => 0xE2, // mute
        0xAE => 0xEA, // volume down
        0xAF => 0xE9, // volume up
        0xB0 => 0xB5, // next track
        0xB1 => 0xB6, // previous track
        0xB2 => 0xB7, // stop
        0xB3 => 0xCD, // play/pause
        _ => return None,
    })
}

// ---------------------------------------------------------------- cursor

pub(super) const CURSOR_IDS: [u32; 14] = [32512, 32513, 32514, 32515, 32516, 32642, 32643, 32644, 32645, 32646, 32648, 32649, 32650, 32651];

/// Hides the parked PC cursor while the Mac has the input: every system cursor becomes a blank one.
pub(super) fn hide_cursor(hide: bool) {
    unsafe {
        if !hide {
            _ = SystemParametersInfoW(SPI_SETCURSORS, 0, None, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)); // reload the user's cursors
            return;
        }
        let and = [0xFFu8; 128];
        let xor = [0u8; 128];
        for id in CURSOR_IDS {
            if let Ok(c) = CreateCursor(None, 0, 0, 32, 32, and.as_ptr() as _, xor.as_ptr() as _) {
                _ = SetSystemCursor(c, SYSTEM_CURSOR_ID(id));
            }
        }
    }
}

pub(super) fn park() {
    let (x, y) = link().park;
    PARK_X.store(x, SeqCst);
    PARK_Y.store(y, SeqCst);
    unsafe { _ = SetCursorPos(x, y) };
}

/// Back from the Mac at fraction f of its box: cursor a few pixels inside the outermost monitor on the linked edge,
/// so it doesn't bounce straight out.
pub(super) fn place_at(f: f64) {
    let l = link();
    let pos = (l.mac_start + f * l.mac_len).min((l.o1 - 1) as f64).max(l.o0 as f64) as i32;
    let h = hz(&l.edge);
    let best = l
        .mons
        .iter()
        .filter(|r| if h { pos >= r.x && pos < r.right() } else { pos >= r.y && pos < r.bottom() })
        .max_by_key(|r| match l.edge.as_str() {
            "top" => -r.y,
            "left" => -r.x,
            "right" => r.right(),
            _ => r.bottom(),
        });
    let Some(b) = best else { return park() };
    let (x, y) = match l.edge.as_str() {
        "top" => (pos, b.y + 3),
        "left" => (b.x + 3, pos),
        "right" => (b.right() - 4, pos),
        _ => (pos, b.bottom() - 4),
    };
    unsafe { _ = SetCursorPos(x, y) };
}

// ---------------------------------------------------------------- hooks

#[derive(Default)]
pub(super) struct Hooks {
    mouse: HHOOK,
    key: HHOOK,
    /// Keys/buttons sent to the Mac.
    down: HashSet<i32>,
    buttons: HashSet<i32>,
    /// Keys held on this PC (id -> vk), and those held when we crossed: their repeats/ups stay on this PC.
    local: HashMap<u32, u32>,
    held: HashSet<u32>,
    wheel_v: i32,
    wheel_h: i32,
    /// Virtual keys physically down (left/right modifiers apart), whichever computer has them.
    phys: HashSet<u32>,
    /// The hotkey's key is down after switching: its repeats and release are swallowed.
    hot: bool,
    /// Where the PC cursor was when the hotkey switched to the Mac.
    back_to: Option<POINT>,
    /// Cursor events on the last row of the main screen: how many, since when, and the latest (ms).
    push_n: u32,
    push_t0: u64,
    push_last: u64,
    push_x: i32,
}

thread_local! {
    static HOOKS: RefCell<Hooks> = RefCell::new(Hooks::default());
}

pub(super) fn on_screen(l: &Link, x: i32, y: i32) -> bool {
    l.mons.iter().any(|r| r.contains(x, y))
}

/// Physical pixels, per monitor, so non-rectangular setups work.
pub(super) fn at_edge(l: &Link, p: POINT) -> Option<i32> {
    let pos = if hz(&l.edge) { p.x } else { p.y };
    if !l.ok || pos < l.o0 || pos >= l.o1 {
        return None;
    }
    let r = l.mons.iter().find(|r| r.contains(p.x, p.y))?;
    let at = match l.edge.as_str() {
        "top" => p.y <= r.y && !on_screen(l, p.x, r.y - 1),
        "left" => p.x <= r.x && !on_screen(l, r.x - 1, p.y),
        "right" => p.x >= r.right() - 1 && !on_screen(l, r.right(), p.y),
        _ => p.y >= r.bottom() - 1 && !on_screen(l, p.x, r.bottom()),
    };
    at.then_some(pos)
}

/// Pushing the iPad edge: the fraction along it once the cursor has stayed on the last row, still moving, long
/// enough that it isn't a fling to the taskbar.
pub(super) fn ipad_push(h: &mut Hooks, l: &Link, p: POINT) -> Option<f64> {
    let r = l.ipad;
    let (along, a0, a1) = if hz(&l.ipad_side) { (p.x, r.x, r.right()) } else { (p.y, r.y, r.bottom()) };
    let at = r.w > 0
        && along >= a0
        && along < a1
        && match l.ipad_side.as_str() {
            "top" => p.y <= r.y && !on_screen(l, p.x, r.y - 1),
            "left" => p.x <= r.x && !on_screen(l, r.x - 1, p.y),
            "right" => p.x >= r.right() - 1 && !on_screen(l, r.right(), p.y),
            "bottom" => p.y >= r.bottom() - 1 && !on_screen(l, p.x, r.bottom()),
            _ => false,
        };
    let now = now_ms();
    if !at || now.saturating_sub(h.push_last) > 250 {
        h.push_n = 0;
    }
    if !at {
        return None;
    }
    if h.push_n > 0 && (along - h.push_x).abs() > 120 {
        h.push_n = 0; // sliding along the row toward something else, not pushing down
    }
    if h.push_n == 0 {
        h.push_t0 = now;
        h.push_x = along;
    }
    h.push_n += 1;
    h.push_last = now;
    (h.push_n >= 8 && now - h.push_t0 >= 400).then(|| (along - a0) as f64 / (a1 - a0) as f64)
}

pub(super) fn buttons_down() -> bool {
    [1, 2, 4, 5, 6].iter().any(|&vk| unsafe { GetAsyncKeyState(vk) } < 0)
}

/// Keys still physically down on this PC stay with it until released.
pub(super) fn hold_local(h: &mut Hooks) {
    h.held = h.local.iter().filter(|(_, vk)| unsafe { GetAsyncKeyState(**vk as i32) } < 0).map(|(id, _)| *id).collect();
    h.local = h.held.iter().map(|&id| (id, 0)).collect();
}

/// Cursor pushed through the edge at pos.
pub(super) fn enter_at(h: &mut Hooks, l: &Link, pos: i32) {
    let f = ((pos as f64 - l.mac_start) / l.mac_len).clamp(0.0, 1.0);
    if cfg().screen_change {
        show_viewers(true);
    }
    enter(h, format!("e {f:.4}"));
}

pub(super) fn enter(h: &mut Hooks, e: String) {
    *ACC.lock().unwrap() = (0.0, 0.0);
    h.down.clear();
    h.buttons.clear();
    hold_local(h);
    LAST_RX.store(now_ms(), SeqCst);
    if DECK.load(SeqCst) {
        klog(&format!("enter the Deck: {e}"));
    }
    REMOTE.store(true, SeqCst);
    let mut e = e;
    if !DECK.load(SeqCst)
        && let Ok(bytes) = std::fs::read(path("mouse-profile.json"))
    {
        if let Ok(mut p) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if p.is_object() {
                p["raw"] = cfg().raw.into();
                p["gain"] = cfg().gain.into();
                e.push_str(&format!("\nP {}", p));
            }
        }
    }
    enqueue(KvmEvent::Line(e));
    park();
    hide_cursor(true);
    post_hook(WM_REHOOK, 0);
    notify();
}

pub(super) fn leave(h: &mut Hooks, tell_mac: bool) {
    if !REMOTE.load(SeqCst) {
        return;
    }
    if tell_mac {
        // Release what the Mac still has down first, so a modifier can't stay stuck there.
        for &u in &h.down {
            post(if u & 0x10000 != 0 { KvmEvent::Consumer(u & 0xFFFF, false) } else { KvmEvent::Key(u, false) });
        }
        for &b in &h.buttons {
            post(KvmEvent::Button(b, false));
        }
        post("r".into());
        post("l".into());
    }
    REMOTE.store(false, SeqCst);
    if DECK.load(SeqCst) {
        klog(&format!("leaving the Deck (tell={tell_mac})"));
        // Back to the Mac's connection once the "l" is out.
        CONNECTED.store(false, SeqCst); // first: nothing for the Mac may reach the Deck
        DECK.store(false, SeqCst);
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            reconnect("left the Deck");
        });
        if linux_client().is_some() {
            show_viewers(false); // its screen's viewer
        }
    } else if cfg().screen_change {
        show_viewers(false);
    }
    hide_cursor(false);
    h.down.clear();
    h.buttons.clear();
    h.held.clear();
    h.wheel_v = 0;
    h.wheel_h = 0;
    if !on_default_desktop() {
        // lock/UAC desktop: the hook won't see these keys go up. (`hot` stays otherwise: switch() sets it, then leaves.)
        h.phys.clear();
        h.hot = false;
    }
    notify();
}

unsafe extern "system" fn mouse_proc(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let next = || CallNextHookEx(None, n, w, l);
        if n < 0 {
            return next();
        }
        let m = &*(l.0 as *const MSLLHOOKSTRUCT);
        if m.flags & LLMHF_INJECTED != 0 {
            return next();
        }
        if w.0 as u32 == WM_MOUSEMOVE && REMOTE.load(SeqCst) { bench_hook(); }
        let msg = w.0 as u32;
        HOOKS.with(|h| {
            let Ok(mut h) = h.try_borrow_mut() else { return next() };
            let h = &mut *h;
            if !REMOTE.load(SeqCst) {
                let l = link();
                if msg == WM_MOUSEMOVE
                    && l.edge_continuity
                    && enabled()
                    && CONNECTED.load(SeqCst)
                    && !DECK.load(SeqCst)
                    && let Some(pos) = at_edge(&l, m.pt)
                    && !buttons_down()
                {
                    enter_at(h, &l, pos);
                    return LRESULT(1);
                }
                if msg == WM_MOUSEMOVE
                    && l.ipad_edge_ok
                    && enabled()
                    && CONNECTED.load(SeqCst)
                    && !DECK.load(SeqCst)
                    && let Some(f) = ipad_push(h, &l, m.pt)
                    && !buttons_down()
                    && !STATE.lock().unwrap().ipad.is_empty()
                {
                    let r = l.ipad;
                    h.back_to = Some(match l.ipad_side.as_str() {
                        "top" => POINT { x: m.pt.x, y: r.y + 60 },
                        "left" => POINT { x: r.x + 60, y: m.pt.y },
                        "right" => POINT { x: r.right() - 60, y: m.pt.y },
                        _ => POINT { x: m.pt.x, y: r.bottom() - 60 },
                    });
                    h.push_n = 0;
                    enter(h, format!("E {f:.4}"));
                    return LRESULT(1);
                }
                return next();
            }
            let x = (m.mouseData >> 16) as i16 as i32;
            let (b, press) = match msg {
                WM_MOUSEMOVE => {
                    if RAW_MODE.load(SeqCst) {
                        return LRESULT(1); // raw_proc sends the motion
                    }
                    // pt = parked cursor + Windows-accelerated delta (pointer speed and precision settings), like
                    // Synergy. The delta is relative to where the cursor really is; if something moved it off the
                    // park point, put it back.
                    let (px, py) = (PARK_X.load(SeqCst), PARK_Y.load(SeqCst));
                    let mut cur = POINT::default();
                    let (ox, oy) = if GetCursorPos(&mut cur).is_ok() {
                        if (cur.x - px).abs() > 2 || (cur.y - py).abs() > 2 {
                            _ = SetCursorPos(px, py);
                        }
                        (cur.x, cur.y)
                    } else {
                        (px, py)
                    };
                    let c = cfg();
                    if !c.raw {
                        let mut a = ACC.lock().unwrap();
                        a.0 += (m.pt.x - ox) as f64 * c.gain;
                        a.1 += (m.pt.y - oy) as f64 * c.gain;
                    }
                    return LRESULT(1);
                }
                WM_LBUTTONDOWN => (1, true),
                WM_LBUTTONUP => (1, false),
                WM_RBUTTONDOWN => (2, true),
                WM_RBUTTONUP => (2, false),
                WM_MBUTTONDOWN => (3, true),
                WM_MBUTTONUP => (3, false),
                WM_XBUTTONDOWN => (x + 3, true),
                WM_XBUTTONUP => (x + 3, false),
                WM_MOUSEWHEEL => {
                    h.wheel_v += x;
                    if h.wheel_v / 120 != 0 {
                        post(KvmEvent::Wheel(h.wheel_v / 120, 0));
                        h.wheel_v %= 120;
                    }
                    return LRESULT(1);
                }
                WM_MOUSEHWHEEL => {
                    h.wheel_h += x;
                    if h.wheel_h / 120 != 0 {
                        post(KvmEvent::Wheel(0, h.wheel_h / 120));
                        h.wheel_h %= 120;
                    }
                    return LRESULT(1);
                }
                _ => return LRESULT(1),
            };
            if press {
                h.buttons.insert(b);
                post(KvmEvent::Button(b, true));
            } else if h.buttons.remove(&b) {
                post(KvmEvent::Button(b, false));
            } else {
                return next(); // pressed on this PC before crossing
            }
            LRESULT(1)
        })
    }
}

unsafe extern "system" fn key_proc(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let next = || CallNextHookEx(None, n, w, l);
        if n < 0 {
            return next();
        }
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        if k.flags.0 & LLKHF_INJECTED.0 != 0 {
            return next();
        }
        let is_down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let e = k.flags.0 & 1 != 0;
        let id = k.scanCode | ((k.flags.0 & 1) << 8);
        let Ok(r) = HOOKS.with(|h| {
            let Ok(mut h) = h.try_borrow_mut() else { return Err(()) };
            let h = &mut *h;
            if is_down {
                h.phys.insert(k.vkCode);
            } else {
                h.phys.remove(&k.vkCode);
            }
            let keys: Vec<String> = { let c = cfg(); std::iter::once(c.hotkey.clone()).chain(c.machines.iter().map(|t| t.hotkey.clone())).collect() };
            for (i, key) in keys.iter().enumerate() {
                let Some((mods, vk)) = parse_hotkey(key) else { continue };
                if k.vkCode != vk || !enabled() {
                    continue;
                }
                if !is_down || h.hot {
                    let swallow = h.hot;
                    h.hot &= is_down;
                    if swallow {
                        return Ok(true);
                    }
                } else if mods.iter().all(|m| m.iter().any(|vk| h.phys.contains(vk))) {
                    h.hot = true;
                    if i == 0 { switch(h) } else { to_deck(h, i - 1) }
                    return Ok(true);
                }
            }
            if !REMOTE.load(SeqCst) {
                if is_down {
                    h.local.insert(id, k.vkCode);
                } else {
                    h.local.remove(&id);
                }
                return Ok(false);
            }
            if h.held.contains(&id) {
                // held down on this PC when we crossed: keep it here
                if !is_down {
                    h.held.remove(&id);
                    h.local.remove(&id);
                }
                return Ok(false);
            }
            if k.vkCode == 0x13 {
                // Pause/Break: back to the PC
                if is_down {
                    klog("Pause pressed");
                    leave(h, true);
                }
                return Ok(true);
            }
            if k.vkCode == 0xA6 || k.vkCode == 0xA7 {
                // Browser Back/Forward (mouse drivers that map side buttons to keys)
                let sb = if k.vkCode == 0xA6 { 4 } else { 5 };
                if is_down && h.buttons.insert(sb) {
                    post(KvmEvent::Button(sb, true));
                } else if !is_down && h.buttons.remove(&sb) {
                    post(KvmEvent::Button(sb, false));
                }
                return Ok(true);
            }
            if let Some(cu) = consumer_usage(k.vkCode) {
                // media / volume keys -> consumer page
                if is_down && h.down.insert(0x10000 | cu) {
                    post(KvmEvent::Consumer(cu, true));
                } else if !is_down && h.down.remove(&(0x10000 | cu)) {
                    post(KvmEvent::Consumer(cu, false));
                }
                return Ok(true);
            }
            if let Some(u) = mod_usage(k.scanCode, e).or_else(|| key_usage(k.scanCode, e)) {
                if is_down && h.down.insert(u) {
                    post(KvmEvent::Key(u, true));
                } else if !is_down && h.down.remove(&u) {
                    post(KvmEvent::Key(u, false));
                }
            }
            Ok(true)
        }) else {
            return next();
        };
        if r { LRESULT(1) } else { next() }
    }
}

/// "Ctrl+Shift+Alt+Home" -> (each modifier's left/right virtual keys, the key's virtual key).
pub(super) fn parse_hotkey(s: &str) -> Option<(Vec<[u32; 2]>, u32)> {
    let mut mods = Vec::new();
    let mut key = None;
    for p in s.split('+').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()) {
        match p.as_str() {
            "ctrl" | "control" => mods.push([0xA2, 0xA3]),
            "shift" => mods.push([0xA0, 0xA1]),
            "alt" => mods.push([0xA4, 0xA5]),
            "win" => mods.push([0x5B, 0x5C]),
            "home" => key = Some(0x24),
            "end" => key = Some(0x23),
            "insert" => key = Some(0x2D),
            "delete" => key = Some(0x2E),
            "pageup" => key = Some(0x21),
            "pagedown" => key = Some(0x22),
            "pause" => key = Some(0x13),
            "scrolllock" => key = Some(0x91),
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => key = Some(k.as_bytes()[0].to_ascii_uppercase() as u32),
            k if k.starts_with('f') => key = Some(0x6F + k[1..].parse::<u32>().ok().filter(|n| (1..=24).contains(n))?),
            _ => return None,
        }
    }
    Some((mods, key?))
}

pub(super) const WM_VIEWER_SHOW: u32 = WM_APP + 10; // handled by viewer.rs: wParam 1 = up and fullscreen, 0 = minimized

/// Our viewer windows and the ScreenBridge display each shows.
pub(super) fn viewers() -> Vec<(HWND, usize)> {
    let mut v = Vec::new();
    let mut after = None;
    unsafe {
        while let Ok(w) = FindWindowExW(None, after, w!("ScreenBridgeViewer"), None) {
            let d = GetPropW(w, w!("ScreenBridgeDisplay")).0 as usize;
            if d > 0 {
                v.push((w, d - 1));
            }
            after = Some(w);
        }
    }
    v
}

/// Viewers up and fullscreen, or minimized.
pub(super) fn show_viewers(on: bool) {
    for (w, _) in viewers() {
        unsafe { _ = PostMessageW(Some(w), WM_VIEWER_SHOW, WPARAM(on as usize), LPARAM(0)) };
    }
}

/// The hotkey: to the Mac with the viewers brought up, the cursor landing on the Mac screen under the PC cursor;
/// or back to the PC with the viewers minimized and the cursor where it was.
pub(super) fn switch(h: &mut Hooks) {
    let vs = viewers();
    let show = |on: bool| {
        for (w, _) in &vs {
            unsafe { _ = PostMessageW(Some(*w), WM_VIEWER_SHOW, WPARAM(on as usize), LPARAM(0)) };
        }
    };
    if REMOTE.load(SeqCst) {
        leave(h, true);
        show(false);
        if let Some(p) = h.back_to.take() {
            unsafe { _ = SetCursorPos(p.x, p.y) };
        }
        return;
    }
    if let Some(i) = linux_client() {
        to_deck(h, i);
        return;
    }
    if !CONNECTED.load(SeqCst) || DECK.load(SeqCst) {
        return;
    }
    let mut cur = POINT::default();
    unsafe { _ = GetCursorPos(&mut cur) };
    h.back_to = Some(cur);
    show(true);
    let here = unsafe { MonitorFromPoint(cur, MONITOR_DEFAULTTONEAREST) };
    let target = vs.iter().find(|(w, _)| unsafe { MonitorFromWindow(*w, MONITOR_DEFAULTTONEAREST) } == here).or(vs.first());
    let e = match target {
        Some(&(w, d)) => {
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let m = unsafe { MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST) };
            let (x, y) = if m == here && unsafe { GetMonitorInfoW(m, &mut mi) }.as_bool() {
                let r = mi.rcMonitor;
                ((cur.x - r.left) as f64 / (r.right - r.left) as f64, (cur.y - r.top) as f64 / (r.bottom - r.top) as f64)
            } else {
                (0.5, 0.5)
            };
            format!("e 0.5 {d} {x:.4} {y:.4}")
        }
        None => "e 0.5".into(),
    };
    enter(h, e);
}

/// The Deck hotkey: reconnects to the Deck, which gets the input once it answers (WM_DECK); or back to the PC.
fn to_deck(h: &mut Hooks, target: usize) {
    let there = DECK.load(SeqCst);
    let mut cur = POINT::default();
    if REMOTE.load(SeqCst) {
        leave(h, true);
        if let Some(p) = h.back_to.take() {
            unsafe { _ = SetCursorPos(p.x, p.y) };
        }
    }
    if there {
        klog("deck hotkey again: back to the PC");
        return;
    }
    unsafe { _ = GetCursorPos(&mut cur) };
    h.back_to = Some(cur);
    LAST_RX.store(now_ms(), SeqCst);
    TARGET.store(target, SeqCst); // before DECK: the reader reads them in that order
    DECK_WAIT.store(true, SeqCst);
    DECK.store(true, SeqCst);
    CONNECTED.store(false, SeqCst);
    klog(&format!("hotkey for {}", cfg().machines.get(target).map_or("?", |t| &t.name)));
    reconnect("deck hotkey");
}

/// (Re)installs the hooks so ours sit in front of other programs' (Synergy, ...) in the chain; none while disabled.
pub(super) fn hook(h: &mut Hooks) {
    // New hooks go in before the old ones come out: no gap where a key-up could miss us.
    unsafe {
        let (old_m, old_k) = (h.mouse, h.key);
        h.mouse = HHOOK::default();
        h.key = HHOOK::default();
        if enabled() {
            let inst = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
            h.mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), inst, 0).unwrap_or_default();
            h.key = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), inst, 0).unwrap_or_default();
        }
        // Windows can refuse a new hook; the old one keeps working then.
        for (new, old) in [(&mut h.mouse, old_m), (&mut h.key, old_k)] {
            if new.is_invalid() && enabled() {
                *new = old;
            } else if !old.is_invalid() {
                _ = UnhookWindowsHookEx(old);
            }
        }
    }
}

/// Raw mouse counts (WM_INPUT) while the Mac has the input: one count is one count, no Windows pointer curve.
unsafe extern "system" fn raw_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_INPUT && (CAPTURING.load(SeqCst) || (REMOTE.load(SeqCst) && RAW_MODE.load(SeqCst))) {
        let mut buf = [0u64; 12]; // RAWINPUT is 48 bytes on x64; u64 keeps it aligned
        let mut size = size_of_val(&buf) as u32;
        let n = unsafe { GetRawInputData(HRAWINPUT(l.0 as _), RID_INPUT, Some(buf.as_mut_ptr().cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32) };
        let r = unsafe { &*(buf.as_ptr() as *const RAWINPUT) };
        if n == size_of::<RAWINPUT>() as u32 && r.header.dwType == RIM_TYPEMOUSE.0 {
            let m = unsafe { r.data.mouse };
            if m.usFlags.0 & 1 == 0 {
                // relative (MOUSE_MOVE_RELATIVE = 0)
                if CAPTURING.load(SeqCst) && (m.lLastX != 0 || m.lLastY != 0) {
                    let mut samples = PROFILE_SAMPLES.lock().unwrap();
                    if samples.len() < 100_000 { samples.push((Instant::now(), (m.lLastX as f64).hypot(m.lLastY as f64))); }
                    let mut d = PROFILE_DEVICES.lock().unwrap();
                    let h = r.header.hDevice.0 as isize;
                    match d.iter_mut().find(|e| e.0 == h) { Some(e) => e.1 += 1, None => d.push((h, 1)) }
                }
                if !REMOTE.load(SeqCst) || !RAW_MODE.load(SeqCst) { return unsafe { DefWindowProcW(hwnd, msg, w, l) }; }
                let g = f64::from_bits(GAIN_BITS.load(SeqCst));
                let mut a = ACC.lock().unwrap();
                a.0 += m.lLastX as f64 * g;
                a.1 += m.lLastY as f64 * g;
                // Send now (1000 Hz) or once per poll_ms; the flusher sends what's left.
                let (poll, now) = (POLL_MS.load(SeqCst), now_us());
                if poll <= 1 || now.saturating_sub(LAST_FLUSH_US.load(SeqCst)) >= poll * 1000 - 200 {
                    flush_motion(&mut a);
                    LAST_FLUSH_US.store(now, SeqCst);
                }
            }
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

pub(super) fn raw_window() {
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW { lpfnWndProc: Some(raw_proc), hInstance: inst.into(), lpszClassName: w!("ScreenBridgeKvmRaw"), ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("ScreenBridgeKvmRaw"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(inst.into()), None) else { return };
        let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
        _ = RegisterRawInputDevices(&[d], size_of::<RAWINPUTDEVICE>() as u32);
    }
}

pub(super) fn hook_thread(ready: SyncSender<()>) {
    HOOK_TID.store(unsafe { GetCurrentThreadId() }, SeqCst);
    raw_window();
    let mut msg = MSG::default();
    unsafe { _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) }; // create the queue before anyone posts to it
    HOOKS.with_borrow_mut(hook);
    let _ = ready.send(());
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        match msg.message {
            WM_REHOOK => HOOKS.with_borrow_mut(hook),
            WM_LEAVE => HOOKS.with_borrow_mut(|h| leave(h, msg.wParam.0 != 0)),
            WM_DECK if DECK.load(SeqCst) && CONNECTED.load(SeqCst) && !REMOTE.load(SeqCst) => HOOKS.with_borrow_mut(|h| {
                if linux_client().is_some() {
                    show_viewers(true);
                }
                enter(h, "e 0.5".into())
            }),
            WM_GO_CLIENT if !DECK.load(SeqCst) => {
                if let Some(i) = linux_client() {
                    HOOKS.with_borrow_mut(|h| to_deck(h, i));
                }
            }
            WM_BACK if REMOTE.load(SeqCst) => HOOKS.with_borrow_mut(|h| {
                leave(h, false);
                if let Some(p) = h.back_to.take() {
                    unsafe { _ = SetCursorPos(p.x, p.y) };
                }
            }),
            WM_RETURN if REMOTE.load(SeqCst) => {
                HOOKS.with_borrow_mut(|h| leave(h, false));
                place_at(msg.wParam.0 as f64 / 1e6);
            }
            _ => unsafe { _ = DispatchMessageW(&msg) },
        }
    }
}

// ---------------------------------------------------------------- network
