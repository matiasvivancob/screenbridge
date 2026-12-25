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


mod clipboard;
mod hooks;
mod net;
mod profile;

use clipboard::*;
use hooks::*;
use net::*;
use profile::*;
pub use profile::mouse_profile;

use crate::config::{self, Monitor};
use crate::pointer;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, AtomicUsize, Ordering::SeqCst};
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
    /// Linux machines (Steam Deck, ...) the keyboard and mouse can switch to, each with its own hotkey (Machines tab).
    pub machines: Vec<Target>,
    /// Before the Machines tab: one machine's address and hotkey. Read once, moved into `machines`.
    #[serde(skip_serializing)]
    deck: String,
    #[serde(skip_serializing)]
    deck_hotkey: String,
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
    /// While driving the Mac, the viewers draw the pointer where this PC's moves put it, before the Mac reports it
    /// (needs a Mac that sends cursor state v2; older Macs keep the reported pointer). src/pointer.rs.
    pub local_cursor: bool,
}

impl Default for KvmCfg {
    fn default() -> Self {
        KvmCfg { host: "auto".into(), port: 47812, gain: 1.0, raw: true, clip: true, side: "bottom".into(), offset: None, mods: [0, 2, 1], hotkey: "Ctrl+Shift+Alt+Home".into(), machines: Vec::new(), deck: String::new(), deck_hotkey: String::new(), ipad_side: "bottom".into(), ipad_screen: None, edge_continuity: true, ipad_without_edge: false, screen_change: true, poll_ms: 1, local_cursor: true }
    }
}

/// A Linux machine this PC's keyboard and mouse can switch to.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Target {
    /// Its announced id (machines.json); empty = only `address` is known.
    pub id: String,
    pub name: String,
    /// Last known IP, or "ip:port"; used while it isn't announcing.
    pub address: String,
    /// Switches the keyboard and mouse to it and back, like "Ctrl+Shift+Alt+End"; empty = off.
    pub hotkey: String,
}

/// Machines saved by IP only take the id and name they announce from that IP, and two entries for one id become one
/// (keeping a hotkey either had). True if any changed.
pub fn adopt(targets: &mut Vec<Target>, heard: &[config::Machine]) -> bool {
    let mut changed = false;
    for t in targets.iter_mut().filter(|t| t.id.is_empty()) {
        let ip = t.address.rsplit_once(':').map_or(t.address.as_str(), |(h, _)| h);
        if let Some(m) = heard.iter().find(|m| m.ip == ip) {
            t.id = m.id.clone();
            t.name = m.name.clone();
            changed = true;
        }
    }
    let mut i = 0;
    while i < targets.len() {
        match (0..i).find(|&j| !targets[i].id.is_empty() && targets[j].id == targets[i].id) {
            Some(j) => {
                let t = targets.remove(i);
                if targets[j].hotkey.is_empty() {
                    targets[j].hotkey = t.hotkey;
                }
                changed = true;
            }
            None => i += 1,
        }
    }
    changed
}

/// Where to reach a target's keyboard and mouse: its announced IP and port, else its saved address.
fn target_addr(t: &Target) -> (String, u16) {
    target_addr_in(t, &config::load_machines())
}

fn target_addr_in(t: &Target, heard: &[config::Machine]) -> (String, u16) {
    if let Some(m) = heard.iter().find(|m| !t.id.is_empty() && m.id == t.id) {
        return (m.ip.clone(), if m.input == 0 { 47812 } else { m.input });
    }
    match t.address.rsplit_once(':').and_then(|(h, p)| Some((h.to_string(), p.parse().ok()?))) {
        Some(a) => a,
        None => (t.address.clone(), 47812),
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
    config::write_atomic(&path(name), s)
}

impl KvmCfg {
    /// kvm.json; on first run, the layout and keys from KvmBridge's kvm.ini (left disabled, so the two never hook at once).
    pub fn load() -> KvmCfg {
        match config::read_settings::<KvmCfg>(&path("kvm.json")) {
            config::Read::Good(mut c) => {
                c.migrate();
                return c;
            }
            config::Read::Unreadable => return KvmCfg::default(),
            config::Read::Missing => {}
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

    /// An old `deck`/`deck_hotkey` becomes a machine, found by IP until `adopt` gives it the id it announces.
    fn migrate(&mut self) {
        if !self.deck.is_empty() && self.machines.is_empty() {
            let hotkey = if self.deck_hotkey.is_empty() { "Ctrl+Shift+Alt+End".into() } else { self.deck_hotkey.clone() };
            self.machines.push(Target { id: String::new(), name: "Steam Deck".into(), address: self.deck.clone(), hotkey });
        }
        self.deck.clear();
        self.deck_hotkey.clear();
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
/// On only while the user is sharing (Start sharing in the main window or tray); never saved, so a start is always off.
static SHARING: AtomicBool = AtomicBool::new(false);
static REMOTE: AtomicBool = AtomicBool::new(false);
static CONNECTED: AtomicBool = AtomicBool::new(false);
/// The connection is (or is about to be) to the Deck instead of the Mac; WAIT: until it answers.
static DECK: AtomicBool = AtomicBool::new(false);
static DECK_WAIT: AtomicBool = AtomicBool::new(false);
/// While sharing with a Linux machine instead of the Mac: its id (machines.json / cfg().machines). No Mac link then;
/// the switch hotkey goes to it.
static CLIENT: Mutex<Option<String>> = Mutex::new(None);
/// Which of cfg().machines DECK means.
static TARGET: AtomicUsize = AtomicUsize::new(0);
static STREAM: Mutex<Option<Arc<TcpStream>>> = Mutex::new(None);
static LAST_RX: AtomicU64 = AtomicU64::new(0);
/// Accumulated motion, flushed every 4 ms; also the lock that keeps a click from overtaking the move before it.
static ACC: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));
pub(super) enum KvmEvent {
    Motion(i32, i32),
    Key(i32, bool),
    Consumer(i32, bool),
    Button(i32, bool),
    Wheel(i32, i32),
    Line(String),
}

impl From<&str> for KvmEvent {
    fn from(s: &str) -> Self { Self::Line(s.to_owned()) }
}

impl From<String> for KvmEvent {
    fn from(s: String) -> Self { Self::Line(s) }
}

static QUEUE: OnceLock<SyncSender<KvmEvent>> = OnceLock::new();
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
static LOCAL_CURSOR: AtomicBool = AtomicBool::new(true);
/// +1 each time STREAM gets a new connection; the sender restarts the move numbering when it sees a new one.
static STREAM_GEN: AtomicU64 = AtomicU64::new(0);
/// `m` lines written on the current connection (the Mac counts the ones it reads) and the pointer prediction.
static MOVES: LazyLock<Mutex<pointer::MoveLog>> = LazyLock::new(|| Mutex::new(pointer::MoveLog::default()));
static PREDICT: LazyLock<Mutex<pointer::Predictor>> = LazyLock::new(|| {
    let mut p = pointer::Predictor::default();
    p.rects = pointer::parse_geometry(&STATE.lock().unwrap().mac_geo);
    Mutex::new(p)
});
/// UDP ports of the open viewers: poked after each move so they draw the predicted pointer at once.
static WAKE_PORTS: Mutex<Vec<u16>> = Mutex::new(Vec::new());
static WAKE_SOCK: OnceLock<Option<std::net::UdpSocket>> = OnceLock::new();

fn sync_fast(c: &KvmCfg) {
    LOCAL_CURSOR.store(c.local_cursor, SeqCst);
    RAW_MODE.store(c.raw, SeqCst);
    GAIN_BITS.store(c.gain.to_bits(), SeqCst);
    POLL_MS.store(c.poll_ms.clamp(1, 16), SeqCst);
}

// Hook-thread messages. WM_LEAVE wParam 1 = tell the Mac; WM_RETURN wParam = f * 1e6.
const WM_LEAVE: u32 = WM_APP + 1;
const WM_RETURN: u32 = WM_APP + 2;
const WM_REHOOK: u32 = WM_APP + 3;
const WM_BACK: u32 = WM_APP + 4;
const WM_DECK: u32 = WM_APP + 5;
const WM_GO_CLIENT: u32 = WM_APP + 6;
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
    FORCE.load(SeqCst) || SHARING.load(SeqCst)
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

pub fn status_text() -> String {
    match status() {
        "off" => "Off".into(),
        "wait" if linux_client().is_some() && !DECK.load(SeqCst) => "On the PC (the switch hotkey goes to it)".into(),
        "wait" if DECK_WAIT.load(SeqCst) => "Connecting…".into(),
        "wait" => "Connecting to the Mac…".into(),
        "pc" => "Connected · on the PC".into(),
        _ if DECK.load(SeqCst) => format!("On {}", cfg().machines.get(TARGET.load(SeqCst)).map_or("another machine", |t| &t.name)),
        _ => "On the Mac".into(),
    }
}

pub fn is_enabled() -> bool {
    enabled()
}

fn enqueue(s: KvmEvent) {
    if CONNECTED.load(SeqCst)
        && !(DECK.load(SeqCst) && net::for_mac(&s))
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
        enqueue(KvmEvent::Motion(dx, dy));
    }
}

/// Buffered motion goes out first, so a click never overtakes the move before it.
fn post(s: KvmEvent) {
    let mut a = ACC.lock().unwrap();
    flush_motion(&mut a);
    enqueue(s);
}

fn reconnect(why: &str) {
    if let Some(s) = STREAM.lock().unwrap().as_ref() {
        klog(&format!("close {}: {why}", s.peer_addr().map(|a| a.to_string()).unwrap_or_default()));
        let _ = s.shutdown(Shutdown::Both);
    }
}

/// One line in kvm.log (UTC time): why links open and close. Kept under ~1 MB.
fn klog(msg: &str) {
    let ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let (s, ms) = (ms / 1000, ms % 1000);
    let line = format!("{:02}:{:02}:{:02}.{ms:03}Z deck={} {msg}\n", s / 3600 % 24, s / 60 % 60, s % 60, DECK.load(SeqCst) as u8);
    let p = path("kvm.log");
    if std::fs::metadata(&p).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&p, path("kvm.log.old"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Rebuilds the link from the settings, the Mac's screens and this PC's monitors; sends it if it changed (or `force`).
fn apply(force: bool) {
    let l = build(&cfg(), &STATE.lock().unwrap().mac_geo, &config::monitors());
    let changed = force || l.line != link().line;
    let line = l.line.clone();
    *LINK.write().unwrap() = Arc::new(l);
    if changed {
        enqueue(KvmEvent::Line(line));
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
            reconnect("disabled");
        });
    } else if old.host != new.host || old.port != new.port || (DECK.load(SeqCst) && old.machines != new.machines) {
        reconnect("settings changed");
    }
    post_hook(WM_REHOOK, 0);
    apply(false);
    notify();
}

/// Start/Stop sharing. The Mac to drive is the one whose screens are linked (net::linked_mac).
pub fn set_enabled(on: bool) {
    if !SHARING.swap(on, SeqCst) && !on {
        return;
    }
    if on {
        reconnect("sharing started"); // also when already sharing: the user may have picked another Mac
    } else {
        post_hook(WM_LEAVE, 1);
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            reconnect("sharing stopped");
        });
    }
    post_hook(WM_REHOOK, 0);
    apply(false);
    notify();
}

/// Which of cfg().machines is the Linux client, if sharing with one.
fn linux_client() -> Option<usize> {
    let id = CLIENT.lock().unwrap().clone()?;
    cfg().machines.iter().position(|t| t.id == id)
}

/// Share with a Linux machine (its announced id) instead of the Mac, or None for the Mac. Call before `set_enabled`.
pub fn set_client(id: Option<String>) {
    let changed = *CLIENT.lock().unwrap() != id;
    *CLIENT.lock().unwrap() = id;
    reload(KvmCfg::load()); // the window may have just added the machine to kvm.json
    if changed {
        reconnect("client changed");
    }
}

/// Moves the keyboard and mouse to the Linux client now (Start sharing).
pub fn go_client() {
    post_hook(WM_GO_CLIENT, 0);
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

// ---------------------------------------------------------------- local predicted pointer

/// kvm.json `local_cursor`: viewers announce cursor state v2 (`X` bit 2) only when on.
pub fn local_cursor() -> bool {
    LOCAL_CURSOR.load(SeqCst)
}

/// This PC drives the Mac now, so viewers may draw the predicted pointer.
fn predicting() -> bool {
    LOCAL_CURSOR.load(SeqCst) && REMOTE.load(SeqCst) && CONNECTED.load(SeqCst) && !DECK.load(SeqCst)
}

/// A cursor state v2 report from a viewer (any display).
pub fn cursor_report(s: &pointer::StateV2) {
    let mut p = PREDICT.lock().unwrap();
    let log = MOVES.lock().unwrap();
    p.observe(s, &log, Instant::now());
}

/// The predicted Mac pointer in Mac global points, or None (not driving the Mac, prediction off, no v2 reports).
pub fn predicted() -> Option<(f64, f64)> {
    if !predicting() {
        return None;
    }
    let p = PREDICT.lock().unwrap();
    let log = MOVES.lock().unwrap();
    p.predict(&log, Instant::now())
}

/// A viewer listening on `port` opens (true) or closes.
pub fn wake_on_move(port: u16, on: bool) {
    let mut w = WAKE_PORTS.lock().unwrap();
    w.retain(|&p| p != port);
    if on {
        w.push(port);
    }
}

/// Sender thread, after an `m` line went out on connection `generation`.
fn moved(dx: i32, dy: i32, generation: u64, seen: &mut u64) {
    {
        let mut log = MOVES.lock().unwrap();
        if *seen != generation {
            *seen = generation;
            log.reset();
        }
        log.push(dx, dy, Instant::now());
    }
    if predicting()
        && let Some(sock) = WAKE_SOCK.get_or_init(|| std::net::UdpSocket::bind(("127.0.0.1", 0)).ok())
    {
        for &port in WAKE_PORTS.lock().unwrap().iter() {
            let _ = sock.send_to(&[0], ("127.0.0.1", port));
        }
    }
}

/// Once a second with bench.txt: `cursor,time_ms,acked,lag_p50_ms,lag_p95_ms,lag_max_ms,jump_p50_pt,jump_p95_pt,
/// jump_max_pt,corr0,corr1,corr2,corr3`. lag = move sent → the Mac's report that includes it (the pointer lag
/// without prediction); jump = how far the prediction was off when that report came.
fn cursor_bench() {
    let (mut st, corr) = {
        let mut p = PREDICT.lock().unwrap();
        (std::mem::take(&mut p.stats), p.corr)
    };
    if st.lags.is_empty() && st.jumps.is_empty() || !config::dir().join("bench.txt").exists() {
        return;
    }
    let n = st.lags.len();
    let (l50, l95, lmax) = pointer::percentiles(&mut st.lags);
    let (j50, j95, jmax) = pointer::percentiles(&mut st.jumps);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path("bench.csv")) {
        let _ = writeln!(f, "cursor,{},{n},{l50:.2},{l95:.2},{lmax:.2},{j50:.2},{j95:.2},{jmax:.2},{:.3},{:.3},{:.3},{:.3}", now_ms(), corr[0], corr[1], corr[2], corr[3]);
    }
}

// ---------------------------------------------------------------- keys

/// Scan code set 1 -> HID usage (page 7). The LL hook also flags Right Shift and Num Lock as extended.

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
    fn old_deck_setting_becomes_a_machine_with_its_id() {
        let mut c: KvmCfg = serde_json::from_str(r#"{"enabled": true, "deck": "192.168.1.110", "deck_hotkey": "Ctrl+Shift+Alt+End"}"#).unwrap();
        c.migrate();
        assert_eq!(c.machines, vec![Target { id: "".into(), name: "Steam Deck".into(), address: "192.168.1.110".into(), hotkey: "Ctrl+Shift+Alt+End".into() }]);
        let heard = [config::Machine { id: "abc123".into(), name: "steamdeck".into(), ip: "192.168.1.110".into(), input: 47812, screen: 47813, last_seen: 0 }];
        assert!(adopt(&mut c.machines, &heard));
        assert_eq!((c.machines[0].id.as_str(), c.machines[0].name.as_str()), ("abc123", "steamdeck"));
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("\"deck\"") && !json.contains("deck_hotkey"));
        // A second entry for the same machine merges into the first and keeps the hotkey.
        let mut two = vec![Target { id: "abc123".into(), name: "bazzite".into(), ..Default::default() }, Target { address: "192.168.1.110".into(), hotkey: "Ctrl+End".into(), ..Default::default() }];
        assert!(adopt(&mut two, &heard));
        assert_eq!((two.len(), two[0].hotkey.as_str()), (1, "Ctrl+End"));
        // Found by id at its new IP from then on.
        assert_eq!(target_addr_in(&c.machines[0], &[config::Machine { ip: "192.168.1.120".into(), ..heard[0].clone() }]), ("192.168.1.120".into(), 47812));
    }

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

    #[test]
    fn protocol_c_line_format() {
        let cfg = KvmCfg::default();
        let mons = vec![Monitor { name: "M1".into(), device: String::new(), friendly: String::new(), rect: windows::Win32::Foundation::RECT { left: 0, top: 0, right: 1920, bottom: 1080 }, primary: true }];
        let l = build(&cfg, "1920x1080@0,0", &mons);
        assert!(l.line.starts_with("c "), "unexpected c line: {}", l.line);
        let parts: Vec<&str> = l.line.split_whitespace().collect();
        assert_eq!(parts.len(), 6);
    }

    #[test]
    fn kvmfiles_unpack_bounds_and_roundtrip() {
        assert!(unpack_files(b"NOTKVM\n").is_none());
        assert!(unpack_files(b"KVMFILES\n999999999\n").is_none());

    }

    #[test]
    fn kvmevent_formatting() {
        let mut out = String::new();
        format_event(&KvmEvent::Motion(12, -5), &mut out);
        assert_eq!(out, "m 12 -5\n");
        format_event(&KvmEvent::Key(4, true), &mut out);
        assert_eq!(out, "k 4 1\n");
        format_event(&KvmEvent::Consumer(0xE9, false), &mut out);
        assert_eq!(out, "C 233 0\n");
        format_event(&KvmEvent::Button(1, true), &mut out);
        assert_eq!(out, "b 1 1\n");
        format_event(&KvmEvent::Wheel(1, -1), &mut out);
        assert_eq!(out, "w 1 -1\n");
        format_event(&KvmEvent::Line("h".into()), &mut out);
        assert_eq!(out, "h\n");
    }

    #[test]
    fn ipad_rect_placement() {
        let m = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        assert!(ipad_rect(&KvmState::default(), m).is_none());
    }
}
