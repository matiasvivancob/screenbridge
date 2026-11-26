//! KVM: drives the Mac (and, through Universal Control, the iPad) with this PC's mouse and keyboard via the Mac
//! ScreenBridge app (`KVM.swift`, port 47812), which replays them as real HID through its root helper. The protocol
//! is documented in the `KVM.swift` header and docs/PROTOCOL.md; "the daemon" below means that app.
//!
//! To the daemon (TCP, one line each): m dx dy | b n 0/1 | w v h | k usage 0/1 | C usage 0/1 (consumer page) |
//! e f [display x y] (crossed onto the Mac at fraction f of its linked edge; with the computer-switch hotkey, at
//! fraction x, y of the Mac screen shown by that ScreenBridge display) | l (back to the PC) | h (heartbeat) |
//! c <macEdge> <a> <b> <clip> (layout) | t <base64> (clipboard) | La id,x,y;... (new Mac display origins).
//! From the daemon: l | x f (Mac pushed back at f) | g x,y,w,h,id;... (Mac screens) | t <base64> (Mac clipboard) |
//! Li <displayId> <edge> <f> (where the iPad sits, learned from a Universal Control crossing) | X (the iPad trip ended:
//! cursor back where it left). The PC sends E f (pushed through the configured iPad edge, kvm.json ipad_side/ipad_screen, at fraction f: the Mac
//! carries the pointer through its own screen to the iPad).
//! KvmBridge's Synergy helper mode is not ported.
//!
//! Threads: hooks (LL mouse/keyboard hooks and their message loop), reader (connection), sender (ordered writes),
//! flusher (motion every 4 ms, heartbeats, lease checks, settings reload) and clipboard (its own window).

use crate::config::{self, Monitor};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Input::{GetRawInputData, GetRawInputDeviceInfoW, RIDI_DEVICENAME, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIM_TYPEMOUSE, RegisterRawInputDevices};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Most a clipboard payload (text, PNG or file container) may be, like KvmBridge.
const CLIP_MAX: usize = 8_000_000;

// ---------------------------------------------------------------- settings

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct KvmCfg {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    /// Pointer speed multiplier on top of Windows' own acceleration.
    pub gain: f64,
    /// Send the mouse's raw counts (no Windows acceleration); the Mac applies its own pointer settings.
    pub raw: bool,
    /// Share the clipboard (text, PNG, files) with the Mac.
    pub clip: bool,
    /// Side of the PC screens the Mac sits on: top, bottom, left or right.
    pub side: String,
    /// Mac start along that side, px from the start of the PC box; None = aligned to its end.
    pub offset: Option<i32>,
    /// What Ctrl, Alt and Win send: 0 Control, 1 Option, 2 Command.
    pub mods: [usize; 3],
    /// Switches computers: brings the Mac screens' viewers up and the keyboard and mouse to the Mac, or back.
    /// Like "Ctrl+Shift+Alt+Home"; empty = off.
    pub hotkey: String,
    /// Pushing this side of PC screen `ipad_screen` (index as in Layout; None = primary) jumps straight to the
    /// iPad: top, bottom, left, right or off.
    pub ipad_side: String,
    pub ipad_screen: Option<usize>,
    /// Crossing the linked edge switches computers (both ways); off = only the hotkey and Pause/Break.
    pub edge_continuity: bool,
    /// With edge continuity off, the purple iPad edge still jumps.
    pub ipad_without_edge: bool,
    /// Edge crossings and returns raise/minimize the viewers; the hotkey always does.
    pub screen_change: bool,
    /// Raw motion send interval while remote, ms (1 = 1000 Hz).
    pub poll_ms: u64,
}

impl Default for KvmCfg {
    fn default() -> Self {
        KvmCfg { enabled: false, host: "auto".into(), port: 47812, gain: 1.0, raw: true, clip: true, side: "bottom".into(), offset: None, mods: [0, 2, 1], hotkey: "Ctrl+Shift+Alt+Home".into(), ipad_side: "bottom".into(), ipad_screen: None, edge_continuity: true, ipad_without_edge: false, screen_change: true, poll_ms: 1 }
    }
}

/// What the Mac told us, kept across runs. Written only by the KVM engine.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct KvmState {
    /// Last "g" from the Mac, without the "g ".
    pub mac_geo: String,
    /// Last "Li" args: Mac display, edge, fraction.
    pub ipad: String,
}

fn path(name: &str) -> PathBuf {
    config::dir().join(name)
}

fn write_atomic(name: &str, s: &str) -> std::io::Result<()> {
    let tmp = path(&format!("{name}.tmp"));
    std::fs::write(&tmp, s)?;
    std::fs::rename(tmp, path(name))
}

impl KvmCfg {
    /// kvm.json; on first run, the layout and keys from KvmBridge's kvm.ini (left disabled, so the two never hook at once).
    pub fn load() -> KvmCfg {
        if let Some(c) = std::fs::read_to_string(path("kvm.json")).ok().and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()) {
            return c;
        }
        let mut c = KvmCfg::default();
        let mut st = KvmState::default();
        for (k, v) in kvmbridge_ini() {
            match k.as_str() {
                "host" => c.host = v,
                "port" => c.port = v.parse().unwrap_or(c.port),
                "gain" => c.gain = v.parse().unwrap_or(c.gain),
                "clip" => c.clip = v == "1",
                "side" if ["top", "bottom", "left", "right"].contains(&v.as_str()) => c.side = v,
                "offset" => c.offset = v.parse().ok().filter(|&o| o != i32::MIN),
                "mods" => {
                    let p: Vec<usize> = v.split(',').filter_map(|n| n.parse().ok()).collect();
                    if p.len() == 3 {
                        c.mods = [p[0].min(2), p[1].min(2), p[2].min(2)];
                    }
                }
                "macgeo" => st.mac_geo = v,
                "ipad" => st.ipad = v,
                _ => {}
            }
        }
        let _ = c.save();
        if load_state() == KvmState::default() {
            save_state(&st);
        }
        c
    }

    pub fn save(&self) -> std::io::Result<()> {
        write_atomic("kvm.json", &serde_json::to_string_pretty(self).unwrap())
    }
}

fn kvmbridge_ini() -> Vec<(String, String)> {
    let ini = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("KvmBridge").join("kvm.ini");
    let s = std::fs::read_to_string(ini).unwrap_or_default();
    s.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect()
}

pub fn load_state() -> KvmState {
    std::fs::read_to_string(path("kvm-state.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_state(s: &KvmState) {
    let _ = write_atomic("kvm-state.json", &serde_json::to_string_pretty(s).unwrap());
}

/// Settings window -> running engine: a line to send to the Mac (the engine picks it up within a second).
pub fn request(line: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path("kvm-cmd.txt")) {
        let _ = writeln!(f, "{line}");
    }
}

// ---------------------------------------------------------------- geometry

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    fn from(r: &RECT) -> Rect {
        Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
    }
}

pub fn union(rs: impl IntoIterator<Item = Rect>) -> Rect {
    rs.into_iter()
        .reduce(|u, r| {
            let (x, y) = (u.x.min(r.x), u.y.min(r.y));
            Rect { x, y, w: u.right().max(r.right()) - x, h: u.bottom().max(r.bottom()) - y }
        })
        .unwrap_or_default()
}

pub fn hz(side: &str) -> bool {
    side == "top" || side == "bottom"
}

fn opp(side: &str) -> &'static str {
    match side {
        "top" => "bottom",
        "bottom" => "top",
        "left" => "right",
        _ => "left",
    }
}

pub fn pc_screens(mons: &[Monitor]) -> Vec<Rect> {
    mons.iter().map(|m| Rect::from(&m.rect)).collect()
}

/// Mac screens relative to their bounding box, in Mac points (drawn 1 point = 1 PC px), their macOS display ids
/// (0 if the Mac didn't send them) and the box's top-left in Mac coordinates.
pub fn mac_screens(geo: &str) -> (Vec<Rect>, Vec<i64>, (i32, i32)) {
    let mut l = Vec::new();
    let mut ids = Vec::new();
    for part in geo.split(';') {
        let n: Vec<&str> = part.split(',').collect();
        if n.len() != 4 && n.len() != 5 {
            continue;
        }
        let v: Vec<i32> = n[..4].iter().filter_map(|s| s.parse().ok()).collect();
        let id = if n.len() == 5 { n[4].parse::<i64>().ok() } else { Some(0) };
        if let (4, Some(id)) = (v.len(), id)
            && v[2] > 0
            && v[3] > 0
        {
            l.push(Rect { x: v[0], y: v[1], w: v[2], h: v[3] });
            ids.push(id);
        }
    }
    if l.is_empty() {
        l.push(Rect { x: 0, y: 0, w: 1512, h: 982 });
        ids.push(0);
    }
    let u = union(l.iter().copied());
    for r in &mut l {
        r.x -= u.x;
        r.y -= u.y;
    }
    (l, ids, (u.x, u.y))
}

/// Side of `fixed` that a box of size (mw, mh) with top-left (x, y) snaps to, and its offset along that side:
/// starts/ends align within `snap`, and the two always touch.
pub fn snap(fixed: Rect, mw: i32, mh: i32, x: i32, y: i32, snap: i32) -> (&'static str, i32) {
    let dx = (x as f64 + mw as f64 / 2.0 - (fixed.x as f64 + fixed.w as f64 / 2.0)) / (fixed.w + mw) as f64;
    let dy = (y as f64 + mh as f64 / 2.0 - (fixed.y as f64 + fixed.h as f64 / 2.0)) / (fixed.h + mh) as f64;
    let side = if dx.abs() > dy.abs() {
        if dx > 0.0 { "right" } else { "left" }
    } else if dy > 0.0 {
        "bottom"
    } else {
        "top"
    };
    let (len, mlen) = if hz(side) { (fixed.w, mw) } else { (fixed.h, mh) };
    let mut off = if hz(side) { x - fixed.x } else { y - fixed.y };
    let min = 50.min(len.min(mlen));
    if off.abs() < snap {
        off = 0;
    } else if (off + mlen - len).abs() < snap {
        off = len - mlen;
    }
    (side, off.min(len - min).max(min - mlen))
}

pub fn place(pc: Rect, mw: i32, mh: i32, side: &str, off: Option<i32>) -> Rect {
    let off = off.unwrap_or(if hz(side) { (pc.w - mw).max(0) } else { (pc.h - mh).max(0) });
    match side {
        "top" => Rect { x: pc.x + off, y: pc.y - mh, w: mw, h: mh },
        "left" => Rect { x: pc.x - mw, y: pc.y + off, w: mw, h: mh },
        "right" => Rect { x: pc.right(), y: pc.y + off, w: mw, h: mh },
        _ => Rect { x: pc.x + off, y: pc.bottom(), w: mw, h: mh },
    }
}

/// The iPad's block next to the Mac block m (PC coordinates), from KvmState::ipad. Nominal 1180x820 pt.
pub fn ipad_rect(st: &KvmState, m: Rect) -> Option<Rect> {
    let p: Vec<&str> = st.ipad.split(' ').collect();
    let [id, edge, f] = p[..] else { return None };
    let (id, f) = (id.parse::<i64>().ok()?, f.parse::<f64>().ok()?);
    let (macs, ids, _) = mac_screens(&st.mac_geo);
    let s = macs[ids.iter().position(|&i| i == id)?];
    let s = Rect { x: s.x + m.x, y: s.y + m.y, ..s };
    let (w, h) = (1180, 820);
    Some(match edge {
        "top" => Rect { x: s.x + (f * s.w as f64) as i32 - w / 2, y: s.y - h, w, h },
        "bottom" => Rect { x: s.x + (f * s.w as f64) as i32 - w / 2, y: s.bottom(), w, h },
        "left" => Rect { x: s.x - w, y: s.y + (f * s.h as f64) as i32 - h / 2, w, h },
        "right" => Rect { x: s.right(), y: s.y + (f * s.h as f64) as i32 - h / 2, w, h },
        _ => return None,
    })
}

/// The PC <-> Mac link computed from the layout. Immutable; the hook thread reads it.
#[derive(Clone, Debug, Default)]
pub struct Link {
    pub edge: String,
    /// The "c" line for the Mac.
    pub line: String,
    pub desc: String,
    /// Linked span of the PC edge, absolute px along it.
    pub o0: i32,
    pub o1: i32,
    /// Mac box along the same axis, PC px.
    mac_start: f64,
    mac_len: f64,
    pub ok: bool,
    mons: Vec<Rect>,
    /// The screen whose `ipad_side` jumps to the iPad.
    pub ipad: Rect,
    pub ipad_side: String,
    pub edge_continuity: bool,
    pub ipad_edge_ok: bool,
    /// Where the PC cursor waits while the Mac has the input: the middle of the primary monitor.
    park: (i32, i32),
}

pub fn build(cfg: &KvmCfg, geo: &str, monitors: &[Monitor]) -> Link {
    let mons = pc_screens(monitors);
    let pc = union(mons.iter().copied());
    let mac = union(mac_screens(geo).0);
    let m = place(pc, mac.w, mac.h, &cfg.side, cfg.offset);
    let h = hz(&cfg.side);
    let (p0, p1, m0, m1) = if h { (pc.x, pc.right(), m.x, m.right()) } else { (pc.y, pc.bottom(), m.y, m.bottom()) };
    let (o0, o1) = (p0.max(m0), p1.min(m1));
    let mac_len = (m1 - m0).max(1) as f64;
    let ok = o1 > o0;
    let (a, b) = if ok { ((o0 - m0) as f64 / mac_len, (o1 - m0) as f64 / mac_len) } else { (0.0, 0.0) };
    let me = opp(&cfg.side);
    let desc = if ok {
        let span = (p1 - p0) as f64;
        format!(
            "PC {} edge {:.0}–{:.0}%   <->   Mac {me} edge {:.0}–{:.0}%",
            cfg.side,
            100.0 * (o0 - p0) as f64 / span,
            100.0 * (o1 - p0) as f64 / span,
            a * 100.0,
            b * 100.0
        )
    } else {
        "Not linked: drag the Mac so it touches the PC screens.".into()
    };
    let main = monitors.iter().position(|m| m.primary).and_then(|i| mons.get(i)).or(mons.first()).copied().unwrap_or_default();
    Link {
        edge: cfg.side.clone(),
        line: format!("c {me} {a:.4} {b:.4} {} {}", cfg.clip as i32, cfg.edge_continuity as i32),
        desc,
        o0,
        o1,
        mac_start: m0 as f64,
        mac_len,
        ok,
        ipad: cfg.ipad_screen.and_then(|i| mons.get(i)).copied().unwrap_or(main),
        ipad_side: cfg.ipad_side.clone(),
        edge_continuity: cfg.edge_continuity,
        ipad_edge_ok: cfg.edge_continuity || cfg.ipad_without_edge,
        mons,
        park: (main.x + main.w / 2, main.y + main.h / 2),
    }
}

// ---------------------------------------------------------------- engine state

static CFG: LazyLock<RwLock<KvmCfg>> = LazyLock::new(|| RwLock::new(KvmCfg::load()));
static STATE: LazyLock<Mutex<KvmState>> = LazyLock::new(|| Mutex::new(load_state()));
static LINK: LazyLock<RwLock<Arc<Link>>> = LazyLock::new(|| RwLock::new(Arc::new(Link::default())));
/// --kvm: run whatever kvm.json says.
static FORCE: AtomicBool = AtomicBool::new(false);
static REMOTE: AtomicBool = AtomicBool::new(false);
static CONNECTED: AtomicBool = AtomicBool::new(false);
static STREAM: Mutex<Option<Arc<TcpStream>>> = Mutex::new(None);
static LAST_RX: AtomicU64 = AtomicU64::new(0);
/// Accumulated motion, flushed every 4 ms; also the lock that keeps a click from overtaking the move before it.
static ACC: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));
static QUEUE: OnceLock<SyncSender<String>> = OnceLock::new();
static HOOK_TID: AtomicU32 = AtomicU32::new(0);
static CLIP_HWND: AtomicIsize = AtomicIsize::new(0);
/// Clipboard payloads from the Mac, waiting for the clipboard thread.
static CLIP_IN: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
static NOTIFY: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
/// Blocked motion events report Windows' own accelerated position relative to this point.
static PARK_X: AtomicI32 = AtomicI32::new(0);
static PARK_Y: AtomicI32 = AtomicI32::new(0);
/// Copies of cfg raw/gain/poll_ms for the raw-input and hook paths (no lock per event).
static RAW_MODE: AtomicBool = AtomicBool::new(true);
static GAIN_BITS: AtomicU64 = AtomicU64::new(0x3FF0_0000_0000_0000); // 1.0
static POLL_MS: AtomicU64 = AtomicU64::new(1);
static LAST_FLUSH_US: AtomicU64 = AtomicU64::new(0);

fn sync_fast(c: &KvmCfg) {
    RAW_MODE.store(c.raw, SeqCst);
    GAIN_BITS.store(c.gain.to_bits(), SeqCst);
    POLL_MS.store(c.poll_ms.clamp(1, 16), SeqCst);
}

// Hook-thread messages. WM_LEAVE wParam 1 = tell the Mac; WM_RETURN wParam = f * 1e6.
const WM_LEAVE: u32 = WM_APP + 1;
const WM_RETURN: u32 = WM_APP + 2;
const WM_REHOOK: u32 = WM_APP + 3;
const WM_BACK: u32 = WM_APP + 4;
// Clipboard window: payloads waiting in CLIP_IN.
const WM_CLIP_IN: u32 = WM_APP + 1;

static T0: LazyLock<Instant> = LazyLock::new(Instant::now);

fn now_ms() -> u64 {
    T0.elapsed().as_millis() as u64
}

fn now_us() -> u64 {
    T0.elapsed().as_micros() as u64
}

fn cfg() -> std::sync::RwLockReadGuard<'static, KvmCfg> {
    CFG.read().unwrap()
}

fn enabled() -> bool {
    FORCE.load(SeqCst) || cfg().enabled
}

fn link() -> Arc<Link> {
    LINK.read().unwrap().clone()
}

fn notify() {
    if let Some(n) = NOTIFY.get() {
        n();
    }
}

fn post_hook(msg: u32, w: usize) {
    unsafe { _ = PostThreadMessageW(HOOK_TID.load(SeqCst), msg, WPARAM(w), LPARAM(0)) };
}

/// "off", "wait" (connecting), "pc" or "mac".
pub fn status() -> &'static str {
    if !enabled() {
        "off"
    } else if !CONNECTED.load(SeqCst) {
        "wait"
    } else if REMOTE.load(SeqCst) {
        "mac"
    } else {
        "pc"
    }
}

pub fn status_text() -> &'static str {
    match status() {
        "off" => "Off",
        "wait" => "Connecting to the Mac…",
        "pc" => "Connected · on the PC",
        _ => "On the Mac",
    }
}

pub fn is_enabled() -> bool {
    enabled()
}

fn enqueue(s: String) {
    if CONNECTED.load(SeqCst)
        && let Some(q) = QUEUE.get()
    {
        let _ = q.try_send(s);
    }
}

fn flush_motion(a: &mut (f64, f64)) {
    let (dx, dy) = (a.0 as i32, a.1 as i32);
    a.0 -= dx as f64;
    a.1 -= dy as f64;
    if dx != 0 || dy != 0 {
        enqueue(format!("m {dx} {dy}"));
    }
}

/// Buffered motion goes out first, so a click never overtakes the move before it.
fn post(s: String) {
    let mut a = ACC.lock().unwrap();
    flush_motion(&mut a);
    enqueue(s);
}

fn reconnect() {
    if let Some(s) = STREAM.lock().unwrap().as_ref() {
        let _ = s.shutdown(Shutdown::Both);
    }
}

/// Rebuilds the link from the settings, the Mac's screens and this PC's monitors; sends it if it changed (or `force`).
fn apply(force: bool) {
    let l = build(&cfg(), &STATE.lock().unwrap().mac_geo, &config::monitors());
    let changed = force || l.line != link().line;
    let line = l.line.clone();
    *LINK.write().unwrap() = Arc::new(l);
    if changed {
        enqueue(line);
    }
}

/// New settings (from kvm.json or the tray); acts on what changed.
fn reload(new: KvmCfg) {
    sync_fast(&new);
    let old = std::mem::replace(&mut *CFG.write().unwrap(), new.clone());
    if old == new {
        return;
    }
    if !enabled() {
        post_hook(WM_LEAVE, 1);
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            reconnect();
        });
    } else if old.host != new.host || old.port != new.port || !old.enabled {
        reconnect();
    }
    post_hook(WM_REHOOK, 0);
    apply(false);
    notify();
}

/// Tray toggle.
pub fn set_enabled(on: bool) {
    let mut c = cfg().clone();
    c.enabled = on;
    let _ = c.save();
    reload(c);
}

/// Asks the Mac app to restart too; false when the Mac isn't linked.
pub fn restart_mac() -> bool {
    let linked = CONNECTED.load(SeqCst);
    enqueue("R".into());
    linked
}

/// Before the process exits: give the input back and restore the cursor.
pub fn shutdown() {
    if REMOTE.load(SeqCst) {
        post("l".into());
        std::thread::sleep(Duration::from_millis(150));
    }
    hide_cursor(false);
}

// ---------------------------------------------------------------- keys

/// Scan code set 1 -> HID usage (page 7). The LL hook also flags Right Shift and Num Lock as extended.
const NORM: [(u32, i32); 85] = [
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
const NORM_LAST: (u32, i32) = (0x58, 0x45);
/// Extended (E0) keys.
const EXT: [(u32, i32); 22] = [
    (0x1C, 0x58), (0x1D, 0xE4), (0x35, 0x54), (0x36, 0xE5), (0x37, 0x46), (0x38, 0xE7), (0x45, 0x53), (0x47, 0x4A), (0x48, 0x52), (0x49, 0x4B), (0x4B, 0x50),
    (0x4D, 0x4F), (0x4F, 0x4D), (0x50, 0x51), (0x51, 0x4E), (0x52, 0x49), (0x53, 0x4C), (0x5B, 0xE2), (0x5C, 0xE6), (0x5D, 0x65), (0, 0), (0, 0),
];
const MOD_L: [i32; 3] = [0xE0, 0xE2, 0xE3]; // Control, Option, Command
const MOD_R: [i32; 3] = [0xE4, 0xE6, 0xE7];

fn key_usage(scan: u32, e: bool) -> Option<i32> {
    let table: &[(u32, i32)] = if e { &EXT[..20] } else { &NORM };
    table.iter().chain(if e { None } else { Some(&NORM_LAST) }).find(|k| k.0 == scan).map(|k| k.1)
}

/// Ctrl / Alt / Win (left or right) -> the Mac modifier chosen in settings. AltGr's fake LCtrl (scan 0x21D) is not
/// 0x1D, so it is dropped as before.
fn mod_usage(scan: u32, e: bool) -> Option<i32> {
    let kind = match scan {
        0x1D => 0,
        0x38 => 1,
        0x5B | 0x5C if e => 2,
        _ => return None,
    };
    let right = if kind == 2 { scan == 0x5C } else { e };
    Some((if right { MOD_R } else { MOD_L })[cfg().mods[kind].min(2)])
}

fn consumer_usage(vk: u32) -> Option<i32> {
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

const CURSOR_IDS: [u32; 14] = [32512, 32513, 32514, 32515, 32516, 32642, 32643, 32644, 32645, 32646, 32648, 32649, 32650, 32651];

/// Hides the parked PC cursor while the Mac has the input: every system cursor becomes a blank one.
fn hide_cursor(hide: bool) {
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

fn park() {
    let (x, y) = link().park;
    PARK_X.store(x, SeqCst);
    PARK_Y.store(y, SeqCst);
    unsafe { _ = SetCursorPos(x, y) };
}

/// Back from the Mac at fraction f of its box: cursor a few pixels inside the outermost monitor on the linked edge,
/// so it doesn't bounce straight out.
fn place_at(f: f64) {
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
struct Hooks {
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

fn on_screen(l: &Link, x: i32, y: i32) -> bool {
    l.mons.iter().any(|r| r.contains(x, y))
}

/// Physical pixels, per monitor, so non-rectangular setups work.
fn at_edge(l: &Link, p: POINT) -> Option<i32> {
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
fn ipad_push(h: &mut Hooks, l: &Link, p: POINT) -> Option<f64> {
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

fn buttons_down() -> bool {
    [1, 2, 4, 5, 6].iter().any(|&vk| unsafe { GetAsyncKeyState(vk) } < 0)
}

/// Keys still physically down on this PC stay with it until released.
fn hold_local(h: &mut Hooks) {
    h.held = h.local.iter().filter(|(_, vk)| unsafe { GetAsyncKeyState(**vk as i32) } < 0).map(|(id, _)| *id).collect();
    h.local = h.held.iter().map(|&id| (id, 0)).collect();
}

/// Cursor pushed through the edge at pos.
fn enter_at(h: &mut Hooks, l: &Link, pos: i32) {
    let f = ((pos as f64 - l.mac_start) / l.mac_len).clamp(0.0, 1.0);
    if cfg().screen_change {
        show_viewers(true);
    }
    enter(h, format!("e {f:.4}"));
}

fn enter(h: &mut Hooks, e: String) {
    *ACC.lock().unwrap() = (0.0, 0.0);
    h.down.clear();
    h.buttons.clear();
    hold_local(h);
    LAST_RX.store(now_ms(), SeqCst);
    REMOTE.store(true, SeqCst);
    let mut e = e;
    if let Ok(bytes) = std::fs::read(path("mouse-profile.json")) {
        if let Ok(mut p) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if p.is_object() {
                p["raw"] = cfg().raw.into();
                p["gain"] = cfg().gain.into();
                e.push_str(&format!("\nP {}", p));
            }
        }
    }
    enqueue(e);
    park();
    hide_cursor(true);
    post_hook(WM_REHOOK, 0);
    notify();
}

fn leave(h: &mut Hooks, tell_mac: bool) {
    if !REMOTE.load(SeqCst) {
        return;
    }
    if tell_mac {
        // Release what the Mac still has down first, so a modifier can't stay stuck there.
        for &u in &h.down {
            post(if u & 0x10000 != 0 { format!("C {} 0", u & 0xFFFF) } else { format!("k {u} 0") });
        }
        for &b in &h.buttons {
            post(format!("b {b} 0"));
        }
        post("r".into());
        post("l".into());
    }
    REMOTE.store(false, SeqCst);
    if cfg().screen_change {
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
                        post(format!("w {} 0", h.wheel_v / 120));
                        h.wheel_v %= 120;
                    }
                    return LRESULT(1);
                }
                WM_MOUSEHWHEEL => {
                    h.wheel_h += x;
                    if h.wheel_h / 120 != 0 {
                        post(format!("w 0 {}", h.wheel_h / 120));
                        h.wheel_h %= 120;
                    }
                    return LRESULT(1);
                }
                _ => return LRESULT(1),
            };
            if press {
                h.buttons.insert(b);
                post(format!("b {b} 1"));
            } else if h.buttons.remove(&b) {
                post(format!("b {b} 0"));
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
            if let Some((mods, vk)) = parse_hotkey(&cfg().hotkey)
                && k.vkCode == vk
                && enabled()
            {
                if !is_down || h.hot {
                    let swallow = h.hot;
                    h.hot &= is_down;
                    if swallow {
                        return Ok(true);
                    }
                } else if mods.iter().all(|m| m.iter().any(|vk| h.phys.contains(vk))) {
                    h.hot = true;
                    switch(h);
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
                    leave(h, true);
                }
                return Ok(true);
            }
            if k.vkCode == 0xA6 || k.vkCode == 0xA7 {
                // Browser Back/Forward (mouse drivers that map side buttons to keys)
                let sb = if k.vkCode == 0xA6 { 4 } else { 5 };
                if is_down && h.buttons.insert(sb) {
                    post(format!("b {sb} 1"));
                } else if !is_down && h.buttons.remove(&sb) {
                    post(format!("b {sb} 0"));
                }
                return Ok(true);
            }
            if let Some(cu) = consumer_usage(k.vkCode) {
                // media / volume keys -> consumer page
                if is_down && h.down.insert(0x10000 | cu) {
                    post(format!("C {cu} 1"));
                } else if !is_down && h.down.remove(&(0x10000 | cu)) {
                    post(format!("C {cu} 0"));
                }
                return Ok(true);
            }
            if let Some(u) = mod_usage(k.scanCode, e).or_else(|| key_usage(k.scanCode, e)) {
                if is_down && h.down.insert(u) {
                    post(format!("k {u} 1"));
                } else if !is_down && h.down.remove(&u) {
                    post(format!("k {u} 0"));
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
fn parse_hotkey(s: &str) -> Option<(Vec<[u32; 2]>, u32)> {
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

const WM_VIEWER_SHOW: u32 = WM_APP + 10; // handled by viewer.rs: wParam 1 = up and fullscreen, 0 = minimized

/// Our viewer windows and the ScreenBridge display each shows.
fn viewers() -> Vec<(HWND, usize)> {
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
fn show_viewers(on: bool) {
    for (w, _) in viewers() {
        unsafe { _ = PostMessageW(Some(w), WM_VIEWER_SHOW, WPARAM(on as usize), LPARAM(0)) };
    }
}

/// The hotkey: to the Mac with the viewers brought up, the cursor landing on the Mac screen under the PC cursor;
/// or back to the PC with the viewers minimized and the cursor where it was.
fn switch(h: &mut Hooks) {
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
    if !CONNECTED.load(SeqCst) {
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

/// (Re)installs the hooks so ours sit in front of other programs' (Synergy, ...) in the chain; none while disabled.
fn hook(h: &mut Hooks) {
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
        if !old_m.is_invalid() {
            _ = UnhookWindowsHookEx(old_m);
        }
        if !old_k.is_invalid() {
            _ = UnhookWindowsHookEx(old_k);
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

fn raw_window() {
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW { lpfnWndProc: Some(raw_proc), hInstance: inst.into(), lpszClassName: w!("ScreenBridgeKvmRaw"), ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("ScreenBridgeKvmRaw"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(inst.into()), None) else { return };
        let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
        _ = RegisterRawInputDevices(&[d], size_of::<RAWINPUTDEVICE>() as u32);
    }
}

fn hook_thread(ready: SyncSender<()>) {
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

/// Host "auto" follows the Mac that ScreenBridge discovered (the preferred one if set, else the most recently seen),
/// so changing the Mac's network interface needs no edit here.
fn resolve_host(host: &str) -> String {
    if host != "auto" {
        return host.to_string();
    }
    let want = config::Config::load().mac_name;
    let macs = config::load_discovered();
    let m = macs.iter().filter(|m| want.is_empty() || m.name == want).max_by_key(|m| m.last_seen).or_else(|| macs.iter().max_by_key(|m| m.last_seen));
    m.and_then(|m| m.address.rsplit_once(':').map(|(ip, _)| ip.to_string())).unwrap_or_else(|| host.to_string())
}

fn reader() {
    loop {
        if !enabled() {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        notify();
        let (host, port) = {
            let c = cfg();
            (c.host.clone(), c.port)
        };
        let host = resolve_host(&host);
        let s = (host.as_str(), port).to_socket_addrs().ok().and_then(|mut a| a.next()).and_then(|a| TcpStream::connect_timeout(&a, Duration::from_secs(3)).ok());
        if let Some(s) = s
            && let Ok(w) = s.try_clone()
        {
            let _ = s.set_nodelay(true);
            let _ = s.set_write_timeout(Some(Duration::from_secs(2))); // a stuck Mac fails the write, not the sender
            *STREAM.lock().unwrap() = Some(Arc::new(w));
            LAST_RX.store(now_ms(), SeqCst);
            CONNECTED.store(true, SeqCst);
            enqueue(link().line.clone()); // layout + clipboard switch for the Mac
            notify();
            let mut rd = BufReader::new(s);
            let mut buf = Vec::new();
            // Lines are capped at 12 MB (clipboard is 8 MB before base64); a longer one drops the link.
            while matches!(rd.by_ref().take(12_000_000).read_until(b'\n', &mut buf), Ok(n) if n > 0) && buf.ends_with(b"\n") {
                LAST_RX.store(now_ms(), SeqCst);
                let line = String::from_utf8_lossy(&buf);
                on_line(line.trim_end_matches(['\r', '\n']));
                buf.clear();
            }
        }
        CONNECTED.store(false, SeqCst);
        *STREAM.lock().unwrap() = None;
        post_hook(WM_LEAVE, 0);
        notify();
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn on_line(line: &str) {
    if line == "R" {
        crate::tray::restart(); // the Mac's "Restart ScreenBridge (Mac and PC)"
    } else if line == "l" {
        post_hook(WM_LEAVE, 0);
    } else if line == "X" {
        post_hook(WM_BACK, 0);
    } else if let Some(f) = line.strip_prefix("x ").and_then(|f| f.parse::<f64>().ok()).filter(|f| (0.0..=1.0).contains(f)) {
        post_hook(WM_RETURN, (f * 1e6) as usize);
    } else if let Some(g) = line.strip_prefix("g ") {
        let mut st = STATE.lock().unwrap();
        if st.mac_geo != g {
            st.mac_geo = g.to_owned();
            save_state(&st);
            drop(st);
            apply(true);
        }
    } else if let Some(li) = line.strip_prefix("Li ") {
        let mut st = STATE.lock().unwrap();
        if st.ipad != li {
            st.ipad = li.to_owned();
            save_state(&st);
        }
    } else if let Some(b64) = line.strip_prefix("t ")
        && cfg().clip
        && let Ok(d) = STANDARD.decode(b64)
    {
        CLIP_IN.lock().unwrap().push(d);
        unsafe { _ = PostMessageW(Some(HWND(CLIP_HWND.load(SeqCst) as _)), WM_CLIP_IN, WPARAM(0), LPARAM(0)) };
    }
}

/// Ordered outgoing lines; hooks only enqueue, this thread does the I/O.
fn sender(rx: Receiver<String>) {
    for s in rx.iter() {
        let mut buf = s + "\n";
        while buf.len() < 1024 {
            let Ok(more) = rx.try_recv() else { break };
            buf.push_str(&more);
            buf.push('\n');
        }
        let st = STREAM.lock().unwrap().clone(); // never hold the lock across a write
        if let Some(st) = st {
            if (&*st).write_all(buf.as_bytes()).is_err() {
                let _ = st.shutdown(Shutdown::Both);
            } else { bench_send(buf.len(), buf.lines().any(|l| l.starts_with("m "))); }
        }
    }
}

fn on_default_desktop() -> bool {
    unsafe {
        let Ok(d) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(0)) else { return false }; // Winlogon / UAC secure desktop
        let mut buf = [0u16; 64];
        let mut needed = 0;
        let ok = GetUserObjectInformationW(HANDLE(d.0), UOI_NAME, Some(buf.as_mut_ptr() as _), (buf.len() * 2) as u32, Some(&mut needed)).is_ok();
        _ = CloseDesktop(d);
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        ok && String::from_utf16_lossy(&buf[..n]) == "Default"
    }
}

fn mtime(name: &str) -> Option<SystemTime> {
    std::fs::metadata(path(name)).and_then(|m| m.modified()).ok()
}

/// Every second: settings saved by the settings window, lines it wants sent, monitor changes.
fn poll_files(seen: &mut Option<SystemTime>) {
    let t = mtime("kvm.json");
    if t != *seen {
        *seen = t;
        reload(KvmCfg::load());
    }
    if let Ok(s) = std::fs::read_to_string(path("kvm-cmd.txt")) {
        let _ = std::fs::remove_file(path("kvm-cmd.txt"));
        s.lines().filter(|l| !l.is_empty()).for_each(|l| enqueue(l.to_owned()));
    }
    apply(false);
}

/// Every 4 ms while the Mac has the input: send accumulated motion. Every 100 ms then: heartbeat, lease and desktop
/// checks. Idle: a ping every 5 s; no reply for 12 s = dead link.
fn flusher() {
    let (mut hb, mut ping, mut poll, mut rehook, mut last) = (Instant::now(), Instant::now(), Instant::now(), Instant::now(), Instant::now());
    let mut seen = mtime("kvm.json");
    let (mut fast, mut desk) = (false, true);
    loop {
        let remote = REMOTE.load(SeqCst);
        if remote != fast {
            fast = remote;
            if fast { precise_timers() } else { unsafe { _ = timeEndPeriod(1) } };
        }
        std::thread::sleep(Duration::from_millis(if remote { POLL_MS.load(SeqCst).clamp(2, 4) } else { 50 }));
        {
            let mut a = ACC.lock().unwrap();
            if remote { flush_motion(&mut a) } else { *a = (0.0, 0.0) }
        }
        if last.elapsed() > Duration::from_secs(5) {
            // woke from sleep: the link and hooks may be stale
            reconnect();
            post_hook(WM_REHOOK, 0);
        }
        last = Instant::now();
        if poll.elapsed() >= Duration::from_secs(1) {
            poll = Instant::now();
            poll_files(&mut seen);
            bench_flush();
            let d = on_default_desktop();
            if d && !desk {
                // unlocked: same as after sleep
                reconnect();
                post_hook(WM_REHOOK, 0);
            }
            desk = d;
        }
        if !enabled() || !CONNECTED.load(SeqCst) {
            continue;
        }
        let since_rx = now_ms().saturating_sub(LAST_RX.load(SeqCst));
        if !remote {
            if ping.elapsed() >= Duration::from_secs(5) {
                ping = Instant::now();
                enqueue("h".into());
                if since_rx > 12000 {
                    reconnect();
                }
            }
            continue;
        }
        if hb.elapsed() < Duration::from_millis(100) {
            continue;
        }
        hb = Instant::now();
        enqueue("h".into());
        if rehook.elapsed() >= Duration::from_secs(2) {
            rehook = Instant::now();
            post_hook(WM_REHOOK, 0); // stay ahead of hooks other programs add later
        }
        if since_rx > 3000 || !on_default_desktop() {
            post_hook(WM_LEAVE, 1);
        }
    }
}

// ---------------------------------------------------------------- clipboard

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

fn png_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("PNG")) }
}

/// Runs `f` with the clipboard open, retrying while another program holds it.
fn with_clipboard<T>(hwnd: HWND, f: impl FnOnce() -> T) -> Option<T> {
    for _ in 0..10 {
        if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
            let r = f();
            unsafe { _ = CloseClipboard() };
            return Some(r);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn get_bytes(fmt: u32) -> Option<Vec<u8>> {
    unsafe {
        let h = GetClipboardData(fmt).ok()?;
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, GlobalSize(g)).to_vec();
        _ = GlobalUnlock(g);
        Some(v)
    }
}

fn set_bytes(fmt: u32, data: &[u8]) {
    unsafe {
        let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, data.len()) else { return };
        let p = GlobalLock(g) as *mut u8;
        if p.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        _ = GlobalUnlock(g);
        _ = SetClipboardData(fmt, Some(HANDLE(g.0)));
    }
}

fn get_text() -> Option<String> {
    let b = get_bytes(CF_UNICODETEXT)?;
    let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    Some(String::from_utf16_lossy(&w))
}

/// Copied files (Explorer) -> "KVMFILES" container: name\n len\n bytes per file. None if too big.
fn get_files() -> Option<Vec<u8>> {
    let h = unsafe { GetClipboardData(CF_HDROP) }.ok()?;
    let drop = HDROP(h.0);
    let n = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    let files: Vec<PathBuf> = (0..n)
        .map(|i| {
            let mut buf = vec![0u16; unsafe { DragQueryFileW(drop, i, None) } as usize + 1];
            let len = unsafe { DragQueryFileW(drop, i, Some(&mut buf)) } as usize;
            PathBuf::from(String::from_utf16_lossy(&buf[..len]))
        })
        .filter(|p| p.is_file())
        .collect();
    let mut out = format!("KVMFILES\n{}\n", files.len()).into_bytes();
    for f in &files {
        let d = std::fs::read(f).ok()?;
        out.extend(format!("{}\n{}\n", f.file_name()?.to_string_lossy(), d.len()).as_bytes());
        out.extend(d);
        if out.len() > CLIP_MAX {
            return None;
        }
    }
    Some(out)
}

/// CF_DIB (24 or 32 bpp) -> PNG.
fn dib_to_png(d: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let size = u32_at(0)? as usize;
    let w = u32_at(4)? as i32;
    let h = u32_at(8)? as i32;
    let bpp = u16::from_le_bytes(d.get(14..16)?.try_into().ok()?) as usize;
    let comp = u32_at(16)?;
    if w <= 0 || h == 0 || !(bpp == 24 || bpp == 32) || !(comp == 0 || comp == 3) {
        return None;
    }
    let colors = u32_at(32)? as usize;
    let off = size.checked_add(if comp == 3 && size == 40 { 12 } else { 0 })?.checked_add(colors.checked_mul(4)?)?;
    let (w, rows) = (w as usize, h.unsigned_abs() as usize);
    let stride = w.checked_mul(bpp)?.div_ceil(32) * 4;
    let px = d.get(off..off.checked_add(stride.checked_mul(rows)?)?)?;
    let mut rgb = Vec::with_capacity(w * rows * 3);
    for y in 0..rows {
        let row = if h > 0 { rows - 1 - y } else { y }; // positive height = bottom-up
        for x in 0..w {
            let p = &px[row * stride + x * bpp / 8..];
            rgb.extend([p[2], p[1], p[0]]);
        }
    }
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, w as u32, rows as u32);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().ok()?.write_image_data(&rgb).ok()?;
    }
    Some(out)
}

/// PNG -> CF_DIB (32 bpp, bottom-up).
fn png_to_dib(data: &[u8]) -> Option<Vec<u8>> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(data));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    let ch = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return None,
    };
    let mut out = Vec::with_capacity(40 + w * h * 4);
    for v in [40u32, w as u32, h as u32] {
        out.extend(v.to_le_bytes());
    }
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend([0u8; 24]); // BI_RGB, rest zero
    for y in (0..h).rev() {
        for x in 0..w {
            let p = &buf[y * info.line_size + x * ch..][..ch];
            let (r, g, b) = if ch >= 3 { (p[0], p[1], p[2]) } else { (p[0], p[0], p[0]) };
            let a = if ch == 2 || ch == 4 { p[ch - 1] } else { 255 };
            out.extend([b, g, r, a]);
        }
    }
    Some(out)
}

fn send_clip(b: Vec<u8>) {
    if !b.is_empty() && b.len() <= CLIP_MAX {
        enqueue(format!("t {}", STANDARD.encode(b)));
    }
}

struct Clip {
    /// Last text we set or sent, so it isn't echoed back.
    last: String,
}

static CLIP: Mutex<Clip> = Mutex::new(Clip { last: String::new() });

/// This PC's clipboard changed: send it, unless we set it ourselves.
fn on_clipboard_update(hwnd: HWND) {
    if !cfg().clip || !CONNECTED.load(SeqCst) || unsafe { GetClipboardOwner() }.ok() == Some(hwnd) {
        return;
    }
    let png = png_format();
    let got = with_clipboard(hwnd, || unsafe {
        if IsClipboardFormatAvailable(CF_HDROP).is_ok() {
            return Some(get_files().map(Err));
        }
        if let Some(t) = get_text() {
            return Some(Some(Ok(t)));
        }
        let img = if IsClipboardFormatAvailable(png).is_ok() { get_bytes(png) } else { get_bytes(CF_DIB).and_then(|d| dib_to_png(&d)) };
        Some(img.map(Err))
    })
    .flatten()
    .flatten();
    match got {
        Some(Ok(t)) => {
            let mut c = CLIP.lock().unwrap();
            if t != c.last {
                c.last = t.clone();
                send_clip(t.into_bytes());
            }
        }
        Some(Err(bytes)) => send_clip(bytes),
        None => {}
    }
}

/// A payload from the Mac: KVMFILES container, PNG or UTF-8 text.
fn set_from_mac(hwnd: HWND, d: Vec<u8>) {
    if d.len() > 9 && d.starts_with(b"KVMFILES\n") {
        let Some(paths) = unpack_files(&d) else { return };
        // DROPFILES: pFiles, pt, fNC, fWide, then the paths, each NUL-terminated, and a final NUL.
        let mut b = Vec::new();
        for v in [20u32, 0, 0, 0, 1] {
            b.extend(v.to_le_bytes());
        }
        for p in &paths {
            b.extend(p.as_os_str().to_string_lossy().encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        }
        b.extend([0, 0]);
        with_clipboard(hwnd, || unsafe {
            _ = EmptyClipboard();
            set_bytes(CF_HDROP, &b);
        });
        CLIP.lock().unwrap().last.clear();
    } else if d.len() > 8 && d.starts_with(&[0x89, b'P', b'N', b'G']) {
        let dib = png_to_dib(&d);
        let png = png_format();
        with_clipboard(hwnd, || unsafe {
            _ = EmptyClipboard();
            set_bytes(png, &d);
            if let Some(dib) = &dib {
                set_bytes(CF_DIB, dib);
            }
        });
        CLIP.lock().unwrap().last.clear();
    } else {
        let s = String::from_utf8_lossy(&d).into_owned();
        let mut c = CLIP.lock().unwrap();
        if s.is_empty() || s == c.last {
            return;
        }
        c.last = s.clone();
        let w: Vec<u8> = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        with_clipboard(hwnd, || unsafe {
            _ = EmptyClipboard();
            set_bytes(CF_UNICODETEXT, &w);
        });
    }
}

/// Writes the files to %TEMP%\kvm-files and returns their paths.
fn unpack_files(d: &[u8]) -> Option<Vec<PathBuf>> {
    let dir = std::env::temp_dir().join("kvm-files");
    let _ = std::fs::remove_dir_all(&dir); // last paste's files go
    std::fs::create_dir_all(&dir).ok()?;
    let mut pos = 9;
    let next_line = |pos: &mut usize| -> Option<String> {
        let e = *pos + d.get(*pos..)?.iter().position(|&c| c == b'\n')?;
        let t = String::from_utf8_lossy(&d[*pos..e]).into_owned();
        *pos = e + 1;
        Some(t)
    };
    let n: usize = next_line(&mut pos)?.parse().ok().filter(|n| (1..=1000).contains(n))?;
    let mut paths = Vec::new();
    for _ in 0..n {
        let name = next_line(&mut pos)?;
        let len: usize = next_line(&mut pos)?.parse().ok()?;
        let body = d.get(pos..pos.checked_add(len)?)?;
        pos += len;
        let name = std::path::Path::new(&name.replace('\\', "/")).file_name()?.to_owned();
        let p = dir.join(name);
        std::fs::write(&p, body).ok()?;
        paths.push(p);
    }
    (!paths.is_empty()).then_some(paths)
}

unsafe extern "system" fn clip_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => on_clipboard_update(hwnd),
        WM_CLIP_IN => {
            let items = std::mem::take(&mut *CLIP_IN.lock().unwrap());
            for d in items {
                set_from_mac(hwnd, d);
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    LRESULT(0)
}

fn clip_thread() {
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW { lpfnWndProc: Some(clip_proc), hInstance: inst.into(), lpszClassName: w!("ScreenBridgeKvmClip"), ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("ScreenBridgeKvmClip"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(inst.into()), None) else { return };
        CLIP_HWND.store(hwnd.0 as isize, SeqCst);
        _ = AddClipboardFormatListener(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

// ---------------------------------------------------------------- start

/// Starts the engine threads; they idle while KVM is disabled. `notify` runs (on any thread) when the status changes.
pub fn start(notify: impl Fn() + Send + Sync + 'static) {
    let _ = NOTIFY.set(Box::new(notify));
    sync_fast(&cfg());
    if enabled() {
        hide_cursor(false); // a previous crash while hidden must not leave the cursor invisible
    }
    let (tx, rx) = sync_channel(4096);
    let _ = QUEUE.set(tx);
    let (ready_tx, ready) = sync_channel(1);
    std::thread::spawn(move || hook_thread(ready_tx));
    let _ = ready.recv();
    apply(false);
    std::thread::spawn(reader);
    std::thread::spawn(move || sender(rx));
    std::thread::spawn(flusher);
    std::thread::spawn(clip_thread);
}

/// `screenbridge.exe --kvm`: only the KVM, on regardless of the setting, until the process is ended.
pub fn run_standalone() {
    unsafe {
        let _guard = windows::Win32::System::Threading::CreateMutexW(None, true, w!("Local\\ScreenBridgeKvm"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
    }
    FORCE.store(true, SeqCst);
    start(|| {});
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {}
    shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map_like_kvmbridge() {
        assert_eq!(key_usage(0x1E, false), Some(0x04)); // A
        assert_eq!(key_usage(0x58, false), Some(0x45)); // F12
        assert_eq!(key_usage(0x48, true), Some(0x52)); // Up
        assert_eq!(key_usage(0x58, true), None);
    }

    #[test]
    fn link_line_matches_kvmbridge_format() {
        let mon = Monitor { device: String::new(), name: String::new(), friendly: String::new(), rect: RECT { left: 0, top: 0, right: 2560, bottom: 1440 }, primary: true };
        let c = KvmCfg { offset: Some(0), ..KvmCfg::default() };
        let l = build(&c, "0,0,1512,982,1", &[mon]);
        assert_eq!(l.line, "c top 0.0000 1.0000 1 1");
        assert!(l.ok);
    }

    #[test]
    fn files_container_round_trips() {
        let d = b"KVMFILES\n2\na.txt\n3\nabcdir/b.txt\n0\n".to_vec();
        let p = unpack_files(&d).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(std::fs::read(&p[0]).unwrap(), b"abc");
        assert!(p[1].ends_with("b.txt"));
    }
}


static CAPTURING: AtomicBool = AtomicBool::new(false);
static PROFILE_SAMPLES: Mutex<Vec<(Instant, f64)>> = Mutex::new(Vec::new());
static PROFILE_DEVICES: Mutex<Vec<(isize, u32)>> = Mutex::new(Vec::new());

fn percentiles(v: &mut [f64]) -> (f64, f64) {
    v.sort_by(f64::total_cmp);
    if v.is_empty() { (0.0, 0.0) } else { (v[(v.len()-1)/2], v[v.len()-1]) }
}

/// Standalone capture: no KVM connection, cursor capture, or registry writes.
/// 1 ms timer resolution. Windows 11 ignores `timeBeginPeriod` for processes whose
/// windows are hidden or minimized unless they opt out of timer coalescing.
fn precise_timers() {
    use windows::Win32::System::Threading::*;
    let s = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    unsafe {
        _ = SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &s as *const _ as _, size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32);
        _ = timeBeginPeriod(1);
    }
}

pub fn mouse_profile() -> std::result::Result<(), Box<dyn std::error::Error>> {
    use windows::Win32::System::Registry::*;
    use windows::core::w;
    let mut speed = 0u32;
    let mut mouse = [0i32; 3];
    unsafe {
        SystemParametersInfoW(SPI_GETMOUSESPEED, 0, Some((&mut speed as *mut u32).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))?;
        SystemParametersInfoW(SPI_GETMOUSE, 0, Some(mouse.as_mut_ptr().cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))?;
    }
    let curve = |name: windows::core::PCWSTR| -> std::result::Result<Vec<f64>, Box<dyn std::error::Error>> {
        let mut b = [0u8; 40];
        let mut n = 40u32;
        unsafe { RegGetValueW(HKEY_CURRENT_USER, w!("Control Panel\\Mouse"), name, RRF_RT_REG_BINARY, None, Some(b.as_mut_ptr().cast()), Some(&mut n)).ok()?; }
        if n != 40 { return Err("Mouse curve must contain five fixed-point values".into()); }
        Ok(b.chunks_exact(8).map(|v| u64::from_le_bytes(v.try_into().unwrap()) as f64 / 65536.0).collect())
    };
    let x = curve(w!("SmoothMouseXCurve"))?;
    let y = curve(w!("SmoothMouseYCurve"))?;
    raw_window();
    precise_timers(); // else 1 ms sleeps round up to the 15.6 ms tick and pace the pump
    CAPTURING.store(true, SeqCst);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    CAPTURING.store(false, SeqCst);
    unsafe { _ = timeEndPeriod(1) };
    let samples = PROFILE_SAMPLES.lock().unwrap();
    if samples.len() < 2 { return Err("Move the mouse throughout the three-second capture and retry".into()); }
    let seconds = start.elapsed().as_secs_f64();
    let mut gaps: Vec<f64> = samples.windows(2).map(|p| p[1].0.duration_since(p[0].0).as_secs_f64()*1000.0).collect();
    let (median, max) = percentiles(&mut gaps);
    let p10 = gaps[gaps.len()/10];
    let devices: Vec<(String, u32)> = PROFILE_DEVICES.lock().unwrap().iter().map(|&(h, n)| {
        let mut name = [0u16; 256];
        let mut len = 256u32;
        let got = unsafe { GetRawInputDeviceInfoW(Some(HANDLE(h as _)), RIDI_DEVICENAME, Some(name.as_mut_ptr().cast()), &mut len) };
        (if got == u32::MAX || got == 0 { format!("{h:#x}") } else { String::from_utf16_lossy(&name[..got as usize]).trim_end_matches('\0').to_string() }, n)
    }).collect();
    let p = serde_json::json!({"speed":speed,"precision":mouse[2]!=0,"threshold1":mouse[0],"threshold2":mouse[1],"x":x,"y":y,
        "raw":true,"gain":1.0,"stats":{"seconds":seconds,"events_s":samples.len() as f64/seconds,"gap_median_ms":median,"gap_p10_ms":p10,"gap_max_ms":max,"devices":devices,"counts_s":samples.iter().map(|p|p.1).sum::<f64>()/seconds}});
    std::fs::write(path("mouse-profile.json"), serde_json::to_vec(&p)?)?;
    let _ = std::fs::remove_file(path("mouse-profile-error.txt"));
    Ok(())
}


#[derive(Default)]
struct MouseTiming {
    enabled: bool,
    hooks: usize,
    pending: Vec<Instant>,
    latencies: Vec<f64>,
    gaps: Vec<f64>,
    last_send: Option<Instant>,
    bytes: usize,
    start: Option<Instant>,
}
static MOUSE_TIMING: Mutex<MouseTiming> = Mutex::new(MouseTiming { enabled: false, hooks: 0, pending: Vec::new(), latencies: Vec::new(), gaps: Vec::new(), last_send: None, bytes: 0, start: None });
fn bench_hook() {
    let mut b = MOUSE_TIMING.lock().unwrap();
    if b.enabled {
        b.hooks += 1;
        if b.pending.len() < 100_000 { b.pending.push(Instant::now()); }
    }
}
fn bench_send(bytes: usize, motion: bool) {
    let mut b = MOUSE_TIMING.lock().unwrap();
    if !b.enabled { return; }
    b.bytes += bytes;
    if !motion { return; }
    let now = Instant::now();
    if let Some(last) = b.last_send { if b.gaps.len() < 100_000 { b.gaps.push(now.duration_since(last).as_secs_f64()*1000.0); } }
    b.last_send = Some(now);
    let pending = std::mem::take(&mut b.pending);
    for at in pending { if b.latencies.len() < 100_000 { b.latencies.push(now.duration_since(at).as_secs_f64()*1000.0); } }
}
fn bench_flush() {
    let enabled = config::dir().join("bench.txt").exists();
    let old = {
        let mut b = MOUSE_TIMING.lock().unwrap();
        std::mem::replace(&mut *b, MouseTiming { enabled, start: Some(Instant::now()), ..Default::default() })
    };
    if !old.enabled || !enabled { return; }
    let mut old = old;
    let seconds = old.start.map(|s|s.elapsed().as_secs_f64()).unwrap_or(1.0);
    let (lp, lm) = percentiles(&mut old.latencies);
    let (gp, gm) = percentiles(&mut old.gaps);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(config::dir().join("bench.csv")) {
        let _ = writeln!(f, "mouse,{},{:.2},{lp:.3},{lm:.3},{gp:.3},{gm:.3},{:.2}", now_ms(), old.hooks as f64/seconds, old.bytes as f64/seconds);
    }
}

#[cfg(test)]
mod mouse_tests {
    #[test]
    fn percentiles() {
        assert_eq!(super::percentiles(&mut []), (0.0,0.0));
        assert_eq!(super::percentiles(&mut [9.0,1.0,4.0]), (4.0,9.0));
    }
}
