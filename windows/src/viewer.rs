//! One viewer = one window on one monitor showing one Mac display, or a Linux machine's extra monitor (`open_tcp`).
//! View-only: it never sends mouse or keyboard.
//! F11 fullscreen, F10 or right-click menu, Alt+F4 close. Each viewer runs its window and its network/render
//! loop on their own threads, so several can run in one process. Wire format: docs/PROTOCOL.md.

use crate::cursor::{self, CursorImage, CursorState, CursorStore};
use crate::loss;
use crate::pointer;
use crate::probe::{self, Probe};
use crate::video;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F10, VK_F11};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const HDR: usize = 9;

/// Starting stream settings; the menu changes them live.
#[derive(Clone, Debug)]
pub struct Settings {
    pub mbps: u32,
    pub codec: crate::config::Codec,
    pub fps120: bool,
    pub speed: bool,
    pub low_latency_rc: bool,
    pub cursor_overlay: bool,
}

pub struct Spec {
    pub id: usize,
    /// The ScreenBridge display shown (0-based), kept on the window for the KVM's computer-switch hotkey.
    pub display: usize,
    pub port: u16,
    /// Only datagrams from this address are accepted (the Mac). None accepts any source.
    pub peer: Option<IpAddr>,
    pub monitor: RECT,
    pub fullscreen: bool,
    pub title: String,
    pub settings: Settings,
    pub cursors: Arc<CursorStore>,
}

/// The Mac's experimental settings as back-channel messages (config.json `experimental`), set by the session; every
/// viewer sends them with its other settings.
static EXPERIMENTAL: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn set_experimental(map: &std::collections::BTreeMap<String, serde_json::Value>) {
    *EXPERIMENTAL.lock().unwrap() = crate::config::experimental_messages(map);
}

fn experimental() -> Vec<String> {
    EXPERIMENTAL.lock().unwrap().clone()
}

/// Lets the owner close a viewer from another thread.
pub struct Handle {
    hwnd: isize,
}

impl Handle {
    pub fn close(&self) {
        unsafe { _ = PostMessageW(Some(HWND(self.hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

/// Window-thread state, stored in GWLP_USERDATA. Shared references only: SetWindowPos and friends re-enter the
/// window procedure synchronously, so fields that change use Cell/RefCell and are never borrowed across a Win32 call.
struct State {
    fullscreen: Cell<bool>,
    minimized: Cell<bool>,
    saved: Cell<(isize, RECT)>,
    s: RefCell<Settings>,
    display: usize,
    cmd: mpsc::Sender<Vec<u8>>,
    size: Arc<AtomicU64>, // client size w << 32 | h, read by the render thread
    active: Cell<bool>,
}

/// Opens a viewer and returns once its window exists. `closed` gets the spec id when the user closes it.
/// Fails if the UDP port is taken.
pub fn open(spec: Spec, closed: mpsc::Sender<usize>) -> std::io::Result<Handle> {
    static MEDIA_FOUNDATION: std::sync::Once = std::sync::Once::new();
    MEDIA_FOUNDATION.call_once(|| unsafe {
        use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFStartup};
        _ = MFStartup(MF_VERSION, MFSTARTUP_FULL); // kept for the process lifetime; costs nothing until a viewer exists
    });
    let sock = UdpSocket::bind(("0.0.0.0", spec.port))?;
    window(spec, Source::Udp(sock), closed)
}

/// A Linux machine's extra monitor (linux/src/share.rs): H.264 over TCP from `addr`, sized to this window's monitor.
/// `blank`: that machine's own screens go off while it shows here.
/// Runs once, when a Linux screen's viewer (open_tcp) draws its first picture: tray.rs moves the keyboard and mouse
/// there only then, never onto a screen that isn't showing.
pub static ON_FIRST_PICTURE: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>> = std::sync::Mutex::new(None);

pub fn open_tcp(spec: Spec, addr: SocketAddr, blank: bool, closed: mpsc::Sender<usize>) -> std::io::Result<Handle> {
    window(spec, Source::Tcp(addr, blank), closed)
}

enum Source {
    Udp(UdpSocket),
    Tcp(SocketAddr, bool),
}

fn window(spec: Spec, src: Source, closed: mpsc::Sender<usize>) -> std::io::Result<Handle> {
    static MEDIA_FOUNDATION: std::sync::Once = std::sync::Once::new();
    MEDIA_FOUNDATION.call_once(|| unsafe {
        use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFStartup};
        _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    });
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || window_thread(spec, src, closed, tx));
    Ok(Handle { hwnd: rx.recv().map_err(|_| std::io::Error::other("viewer window failed"))? })
}

fn window_thread(spec: Spec, src: Source, closed: mpsc::Sender<usize>, created: mpsc::Sender<isize>) {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let s = &spec.settings;
    for c in [
        format!("B{}", s.mbps),
        s.codec.wire().into(),
        if s.fps120 { "F120" } else { "F60" }.into(),
        if s.speed { "S1" } else { "S0" }.into(),
        if s.low_latency_rc { "L1" } else { "L0" }.into(),
        if s.cursor_overlay { "P1" } else { "P0" }.into(),
    ] {
        let _ = cmd_tx.send(c.into_bytes());
    }
    let size = Arc::new(AtomicU64::new(0));
    let m = spec.monitor;
    let (mw, mh) = (m.right - m.left, m.bottom - m.top);
    unsafe {
        let inst = GetModuleHandleW(None).unwrap();
        let class = w!("ScreenBridgeViewer");
        static REGISTER: std::sync::Once = std::sync::Once::new();
        REGISTER.call_once(|| {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: inst.into(),
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
                hIcon: LoadIconW(Some(inst.into()), PCWSTR(1 as _)).unwrap_or_default(),
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                ..Default::default()
            };
            RegisterClassW(&wc);
        });
        // Created as a normal window (60% of the monitor, centered) so F11 has somewhere to return to.
        let (ww, wh) = (mw * 3 / 5, mh * 3 / 5);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &HSTRING::from(&spec.title),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            m.left + (mw - ww) / 2,
            m.top + (mh - wh) / 2,
            ww,
            wh,
            None,
            None,
            Some(inst.into()),
            None,
        )
        .unwrap();
        let state = Box::into_raw(Box::new(State {
            fullscreen: Cell::new(false),
            minimized: Cell::new(false),
            saved: Cell::new((0, RECT::default())),
            s: RefCell::new(spec.settings.clone()),
            display: spec.display,
            cmd: cmd_tx,
            size: size.clone(),
            active: Cell::new(false),
        }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
        _ = SetPropW(hwnd, w!("ScreenBridgeDisplay"), Some(HANDLE((spec.display + 1) as _)));
        let mut r = RECT::default();
        _ = GetClientRect(hwnd, &mut r);
        size.store((r.right as u64) << 32 | r.bottom as u64, Ordering::Relaxed);
        if spec.fullscreen {
            set_fullscreen(hwnd, &*state, true);
        }

        let stop = Arc::new(AtomicBool::new(false));
        let h = hwnd.0 as isize;
        let render = {
            let (stop, size, title, peer_ip) = (stop.clone(), size.clone(), spec.title.clone(), spec.peer);
            let screen = (m.right - m.left, m.bottom - m.top);
            std::thread::spawn(move || match src {
                Source::Udp(sock) => receive(sock, h, title, size, cmd_rx, stop, peer_ip, spec.cursors, spec.settings.cursor_overlay),
                Source::Tcp(addr, blank) => receive_tcp(addr, blank, h, title, size, stop, screen),
            })
        };
        let _ = created.send(h);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        stop.store(true, Ordering::Relaxed);
        let _ = render.join(); // releases the swapchain before the window state goes away
        let st = Box::from_raw(state);
        crate::priority::set_viewer_active(&st.active, false);
        drop(st);
    }
    let _ = closed.send(spec.id);
}

struct FrameBuffer {
    active: bool,
    id: u32,
    flags: u8,
    count: usize,
    got: usize,
    chunk_size: usize,
    last_len: usize,
    /// When the last new chunk arrived: the deadline counts from here, so a big keyframe that is still arriving on a
    /// busy link is not thrown away (and re-requested, making the link busier).
    progress: Instant,
    data: Vec<u8>,
    seen: Vec<bool>,
    last_tmp: Vec<u8>,
    /// FEC parity received for this frame, by group (docs/PROTOCOL.md "Loss recovery").
    parity: Vec<Option<loss::Parity>>,
}

impl FrameBuffer {
    fn new() -> Self {
        Self {
            active: false,
            id: 0,
            flags: 0,
            count: 0,
            got: 0,
            chunk_size: 0,
            last_len: 0,
            progress: Instant::now(),
            data: Vec::new(),
            seen: Vec::new(),
            last_tmp: Vec::new(),
            parity: Vec::new(),
        }
    }

    fn reset(&mut self, id: u32, flags: u8, count: usize, at: Instant) {
        self.active = true;
        self.id = id;
        self.flags = flags;
        self.count = count;
        self.got = 0;
        self.chunk_size = 0;
        self.last_len = 0;
        self.progress = at;
        self.seen.clear();
        self.seen.resize(count, false);
        self.last_tmp.clear();
        self.parity.clear();
    }

    /// The bytes of chunk `idx`, if it arrived.
    fn chunk(&self, idx: usize) -> Option<&[u8]> {
        if idx >= self.count || !self.seen[idx] {
            return None;
        }
        if idx + 1 < self.count {
            let off = idx * self.chunk_size;
            Some(&self.data[off..off + self.chunk_size])
        } else if !self.last_tmp.is_empty() {
            Some(&self.last_tmp) // arrived before the chunk size was known; `finish` moves it into place
        } else {
            let off = idx * self.chunk_size;
            Some(&self.data[off..off + self.last_len])
        }
    }

    /// Keeps a parity packet of this frame and rebuilds what it can. Returns the number of chunks rebuilt (0 or 1).
    fn add_parity(&mut self, p: loss::Parity) -> u32 {
        if p.count != self.count || self.parity.first().is_some_and(|_| self.parity.len() != p.groups) {
            return 0;
        }
        if self.count > 1 && self.chunk_size == 0 {
            // Only the last chunk (kept in last_tmp) or nothing arrived so far: the parity says how big the others are.
            self.chunk_size = p.chunk;
            let need = self.count * p.chunk;
            if self.data.len() < need {
                self.data.resize(need, 0);
            }
        } else if self.count > 1 && self.chunk_size != p.chunk {
            return 0; // not this frame's layout
        }
        if self.parity.is_empty() {
            self.parity.resize(p.groups, None);
        }
        let g = p.group;
        self.parity[g] = Some(p);
        self.recover(g)
    }

    /// Rebuilds the one missing chunk of group `g`, if its parity is here and exactly one is missing.
    fn recover(&mut self, g: usize) -> u32 {
        let Some(p) = self.parity.get(g).and_then(|p| p.as_ref()) else { return 0 };
        let Some((idx, bytes)) = p.recover(|i| self.chunk(i)) else { return 0 };
        self.push(idx, &bytes) as u32
    }

    fn push(&mut self, idx: usize, payload: &[u8]) -> bool {
        if idx >= self.count || self.seen[idx] {
            return false;
        }
        self.seen[idx] = true;
        self.got += 1;
        self.progress = Instant::now();
        if idx + 1 < self.count {
            if self.chunk_size == 0 {
                self.chunk_size = payload.len();
                let need = self.count * self.chunk_size;
                if self.data.len() < need {
                    self.data.resize(need, 0);
                }
            }
            let off = idx * self.chunk_size;
            let end = off + payload.len();
            if end > self.data.len() {
                self.data.resize(end, 0);
            }
            self.data[off..end].copy_from_slice(payload);
        } else {
            self.last_len = payload.len();
            if self.chunk_size != 0 || self.count == 1 {
                let off = idx * self.chunk_size;
                let end = off + payload.len();
                if end > self.data.len() {
                    self.data.resize(end, 0);
                }
                self.data[off..end].copy_from_slice(payload);
            } else {
                self.last_tmp.clear();
                self.last_tmp.extend_from_slice(payload);
            }
        }
        true
    }

    /// `push` of a received chunk, then FEC for its group (parity normally comes last, but UDP may reorder).
    fn push_and_recover(&mut self, idx: usize, payload: &[u8]) -> Option<u32> {
        if !self.push(idx, payload) {
            return None;
        }
        Some(if self.parity.is_empty() { 0 } else { self.recover(idx % self.parity.len()) })
    }

    fn finish(&mut self) -> &[u8] {
        if !self.last_tmp.is_empty() && self.count > 1 && self.chunk_size != 0 {
            let off = (self.count - 1) * self.chunk_size;
            let end = off + self.last_tmp.len();
            if end > self.data.len() {
                self.data.resize(end, 0);
            }
            self.data[off..end].copy_from_slice(&self.last_tmp);
            self.last_tmp.clear();
        }
        self.active = false;
        let total = if self.count == 1 { self.last_len } else { (self.count - 1) * self.chunk_size + self.last_len };
        &self.data[..total]
    }
}

fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

#[derive(Default)]
struct CursorView {
    seq: Option<u16>,
    x: i16,
    y: i16,
    visible: bool,
    on_display: bool,
    shape: u16,
    last_heard: Option<Instant>,
    image: Option<(u16, Arc<CursorImage>)>,
    /// Local prediction (src/pointer.rs): None = use the Mac's position; Some(None) = the pointer is on another
    /// display; Some(Some(p)) = draw it at p.
    pred: Option<Option<(i16, i16)>>,
}

impl CursorView {
    fn update(&mut self, state: CursorState, now: Instant) -> bool {
        // After a silent second any sequence number is accepted: a sender that restarted counts from zero again.
        let recent = self.last_heard.is_some_and(|t| now.duration_since(t) < Duration::from_secs(1));
        if recent && self.seq.is_some_and(|seq| !cursor::seq_newer(state.seq, seq)) {
            return false;
        }
        let changed = (self.x, self.y, self.visible, self.on_display, self.shape) != (state.x, state.y, state.visible, state.on_display, state.shape);
        self.seq = Some(state.seq);
        (self.x, self.y, self.visible, self.on_display, self.shape) = (state.x, state.y, state.visible, state.on_display, state.shape);
        self.last_heard = Some(now);
        changed
    }

    fn set_prediction(&mut self, pred: Option<Option<(i16, i16)>>) -> bool {
        let changed = self.pred != pred;
        self.pred = pred;
        changed
    }

    fn resolve(&mut self, store: &CursorStore) -> bool {
        if self.last_heard.is_some() && let Some(image) = store.get(self.shape) {
            if self.image.as_ref().is_none_or(|(id, old)| *id != self.shape || !Arc::ptr_eq(old, &image)) {
                self.image = Some((self.shape, image));
                return true;
            }
        }
        false
    }

    fn drawing(&self, overlay: bool, now: Instant) -> Option<video::Cursor<'_>> {
        if !overlay || !self.visible || self.last_heard.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1)) {
            return None;
        }
        let (x, y) = match self.pred {
            Some(p) => p?,
            None if self.on_display => (self.x, self.y),
            None => return None,
        };
        self.image.as_ref().map(|(shape, image)| video::Cursor { image, shape: *shape, x, y })
    }
}

/// Network + decode + present loop for one viewer. No queues: each frame is shown as soon as it decodes.
/// Largest datagram we accept: our 9-byte header plus a chunk (the sender uses 1200). Bigger is not our protocol.
const MAX_DATAGRAM: usize = HDR + 1500;
/// Most chunks one frame may have (~9.8 MB): far above any real keyframe, far below memory exhaustion.
const MAX_CHUNKS: usize = 8192;
/// A frame that has received no new chunk for this long is abandoned.
const FRAME_DEADLINE: Duration = Duration::from_millis(100);
/// If handling one datagram takes longer than this, the socket buffer holds stale video: drop it and resync.
const STALL: Duration = Duration::from_millis(80);

fn receive(sock: UdpSocket, hwnd: isize, title: String, size: Arc<AtomicU64>, cmds: mpsc::Receiver<Vec<u8>>, stop: Arc<AtomicBool>, peer_ip: Option<IpAddr>, cursors: Arc<CursorStore>, mut cursor_overlay: bool) {
    let hwnd = HWND(hwnd as _);
    unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut task_idx = 0u32;
    let mmcss = unsafe { windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW(w!("DisplayPostProcessing"), &mut task_idx) }.ok();
    crate::priority::set_thread_above_normal(true);
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let size = || {
        let s = size.load(Ordering::Relaxed);
        ((s >> 32) as u32, s as u32)
    };
    let set_title = |s: &str| unsafe { _ = SetWindowTextW(hwnd, &HSTRING::from(format!("{title} — {s}   [F10 menu · F11 fullscreen]"))) };
    // The GPU can be busy or resetting (driver update, sleep); keep trying instead of leaving a dead window.
    let mut gpu = loop {
        match video::Gpu::new(hwnd, monitor, size()) {
            Ok(g) => break g,
            Err(e) => {
                set_title(&format!("graphics error: {e}. Retrying…"));
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    };
    let mut dec: Option<video::Decoder> = None;
    let mut last: Option<video::Picture> = None;
    let mut drawn = size();
    let mut cursor = CursorView::default();
    let mut cursor_dirty = false;
    let mut cursor_drawn = false;
    let mut last_present = Instant::now() - Duration::from_millis(3);
    // This display's place among the Mac's (cursor state v2): where the predicted pointer lands on it.
    let mut geom: Option<pointer::Geom> = None;
    let port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
    crate::kvm::wake_on_move(port, true);

    sock.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
    // Keyframe bursts are hundreds of packets back to back; the default 64 KB buffer drops them.
    unsafe {
        use std::os::windows::io::AsRawSocket;
        use windows::Win32::Networking::WinSock::*;
        let n = (16i32 << 20).to_ne_bytes();
        setsockopt(SOCKET(sock.as_raw_socket() as usize), SOL_SOCKET, SO_RCVBUF, Some(&n));
    }
    let mut buf = [0u8; 65536];
    let mut cur = FrameBuffer::new();
    let mut last_done: Option<u32> = None;
    let mut need_key = true;
    let mut peer: Option<SocketAddr> = None;
    let mut settings: BTreeMap<u8, Vec<u8>> = BTreeMap::new(); // menu choices, replayed if the sender restarts
    let mut settings_sent: Option<Instant> = None; // settings ride on UDP with no ack, so they are repeated every 2 s
    let mut last_req = Instant::now() - Duration::from_secs(1);
    let mut key_tries = 0u32;
    let mut user_key = false; // the user asked for a refresh: a keyframe, never an LTR refresh
    let mut ltr = loss::Ltr::default();
    // Tell the Mac we take FEC parity and LTR refresh (docs/PROTOCOL.md "Loss recovery"); older Macs ignore it.
    // Bit 2: cursor state v2 for the local predicted pointer (kvm.json `local_cursor`).
    let capabilities = || if crate::kvm::local_cursor() { pointer::CAPABILITIES } else { loss::CAPABILITIES };
    settings.insert(b'X', capabilities().as_bytes().to_vec());
    let mut exp = experimental(); // `E<key>=<value>`, sent with the settings
    let mut probe = Probe::new();
    probe.set_bench(crate::config::dir().join("bench.txt").exists());
    let (mut frames, mut bytes, mut dec_time, mut stat_t) = (0u32, 0usize, Duration::ZERO, Instant::now());
    let (mut present_time, mut lost, mut repaired, mut refreshes) = (Duration::ZERO, 0u32, 0u32, 0u32);
    let mut status = String::from("waiting for the Mac…");
    let mut mac = String::new();
    set_title(&status);

    let mut last_timeout = Duration::from_millis(10);
    let mut rebuild_gpu = false;
    while !stop.load(Ordering::Relaxed) {
        for c in cmds.try_iter() {
            if c == b"K" {
                need_key = true;
                user_key = true;
                key_tries = 0;
                last_req = Instant::now() - Duration::from_secs(1);
            } else if let Some(&key) = c.first() {
                if key == b'P' {
                    cursor_overlay = c == b"P1";
                    cursor_dirty = true;
                }
                settings.insert(key, c);
                settings_sent = None;
            }
        }
        if !cursor_overlay && cursor_drawn && !rebuild_gpu && let Some(p) = &last {
            match gpu.present(p, size(), None, true) {
                Ok(true) => {
                    drawn = size();
                    cursor_drawn = false;
                    cursor_dirty = false;
                    last_present = Instant::now();
                    probe.cursor_present(false);
                }
                Ok(false) => probe.cursor_present(true), // retried on the next pass
                Err(_) => rebuild_gpu = true,
            }
        }
        let mut worked = Instant::now();
        // Side channels and rejected packets must still run the timers and settings below.
        'packet: {
            match sock.recv_from(&mut buf) {
                Ok((n, from)) if n > HDR && n <= MAX_DATAGRAM && peer_ip.is_none_or(|ip| ip == from.ip()) => {
                    worked = Instant::now();
                    let at = worked;
                    if peer != Some(from) {
                        settings_sent = None; // new sender (or restarted): send our settings right away
                    }
                    peer = Some(from);
                    bytes += n;
                    probe.bytes(n);
                    let id = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
                    let idx = u16::from_be_bytes([buf[4], buf[5]]) as usize;
                    let count = u16::from_be_bytes([buf[6], buf[7]]) as usize;
                    if count == 0 {
                        match buf[HDR] {
                            0x01 => {
                                if let Ok(text) = std::str::from_utf8(&buf[HDR + 1..n]) {
                                    mac = text.into();
                                }
                            }
                            0x02 => {
                                if let Some(state) = cursor::parse_state(&buf[HDR..n]) {
                                    cursor_dirty |= cursor.update(state, Instant::now());
                                }
                            }
                            pointer::KIND => {
                                if let Some(s) = pointer::parse_v2(&buf[HDR..n]) {
                                    geom = Some(s.geom);
                                    let state = CursorState { seq: s.seq, visible: s.visible, on_display: s.on_display, x: s.x, y: s.y, shape: s.shape };
                                    cursor_dirty |= cursor.update(state, Instant::now());
                                    crate::kvm::cursor_report(&s);
                                }
                            }
                            0x03 => {
                                if let Some((cap, enc)) = probe::parse_mac(&buf[HDR..n])
                                    && let Some(t) = probe.mac(id, cap, enc, at)
                                {
                                    let _ = sock.send_to(t.as_bytes(), from);
                                }
                            }
                            loss::KIND => {
                                // FEC parity (sent after the frame's chunks): may complete the current frame, or
                                // rebuild a frame whose only chunk was lost.
                                let Some(p) = loss::Parity::parse(&buf[HDR..n]) else { break 'packet };
                                if last_done.is_some_and(|l| !newer(id, l)) || cur.active && newer(cur.id, id) {
                                    break 'packet; // a frame already finished or dropped
                                }
                                if !cur.active || cur.id != id {
                                    if cur.active {
                                        need_key = true; // previous frame never completed
                                        lost += 1;
                                        probe.dropped();
                                    }
                                    cur.reset(id, p.flags, p.count, at);
                                    probe.first(id, at);
                                }
                                let r = cur.add_parity(p);
                                repaired += r;
                                probe.recovered(r);
                            }
                            _ => {}
                        }
                        if buf[HDR] != loss::KIND {
                            break 'packet;
                        }
                    } else {
                        if idx >= count || count > MAX_CHUNKS {
                            break 'packet;
                        }
                        if let Some(l) = last_done {
                            if !newer(id, l) {
                                if l.wrapping_sub(id) > 64 {
                                    // far in the past: the sender restarted, resync on its next keyframe
                                    last_done = None;
                                    cur.active = false;
                                    need_key = true;
                                } else {
                                    break 'packet; // late packet of a frame we already finished or dropped
                                }
                            }
                        }
                        if cur.active && newer(cur.id, id) {
                            break 'packet;
                        }
                        if !cur.active || cur.id != id {
                            if cur.active {
                                need_key = true; // previous frame never completed
                                lost += 1;
                                probe.dropped();
                            }
                            cur.reset(id, buf[8], count, at);
                            probe.first(id, at);
                        }
                        if cur.count != count {
                            break 'packet;
                        }
                        let Some(r) = cur.push_and_recover(idx, &buf[HDR..n]) else { break 'packet };
                        repaired += r;
                        probe.recovered(r);
                    }
                    if cur.active && cur.got == cur.count {
                        let fid = cur.id;
                        let fflags = cur.flags;
                        let au = cur.finish();
                        if last_done.is_some_and(|l| fid != l.wrapping_add(1)) {
                            need_key = true; // whole frames went missing
                            lost += 1;
                        }
                        last_done = Some(fid);
                        let (key, codec) = (fflags & 1 != 0, (fflags >> 1) & 7);
                        probe.complete(fid, at, key);
                        if key {
                            need_key = false;
                            key_tries = 0;
                            user_key = false;
                            ltr.reset(); // an IDR empties the decoder's references
                            if dec.as_ref().is_none_or(|d| d.codec != codec) {
                                dec = match video::Decoder::new(&gpu.device, codec) {
                                    Ok(d) => Some(d),
                                    Err(e) => {
                                        status = format!("decoder error: {e}");
                                        None
                                    }
                                };
                                // Creating a decoder can take longer than STALL; that is not stale video to throw away.
                                worked = Instant::now();
                            }
                        }
                        if need_key && !key && !user_key && dec.is_some() && ltr.accepts(fflags) {
                            // LTR refresh: references only pictures this decoder acknowledged, so it ends the wait.
                            need_key = false;
                            key_tries = 0;
                            refreshes += 1;
                            probe.refresh();
                        }
                        if need_key || dec.is_none() {
                            probe.dropped(); // complete, but undecodable until the next keyframe
                        }
                        if let (false, Some(d)) = (need_key, dec.as_mut()) {
                            let t = Instant::now();
                            let ok = match d.decode(au, fid) {
                                Ok(Some(pic)) => {
                                    let decoded = Instant::now();
                                    dec_time += decoded - t;
                                    probe.decoded(pic.tag, decoded);
                                    drawn = size();
                                    cursor.resolve(&cursors);
                                    let sprite = cursor.drawing(cursor_overlay, decoded);
                                    cursor_drawn = sprite.is_some();
                                    if probe.bench() {
                                        gpu.scan_times(|us| probe.scan(us));
                                    }
                                    if gpu.present(&pic, drawn, sprite, false).is_err() {
                                        rebuild_gpu = true; // device removed/reset, or a resize failed
                                    }
                                    cursor_dirty = false;
                                    last_present = Instant::now();
                                    present_time += last_present - decoded;
                                    if !rebuild_gpu && let Some(t) = probe.presented(pic.tag, last_present) {
                                        let _ = sock.send_to(t.as_bytes(), from);
                                    }
                                    last = Some(pic);
                                    frames += 1;
                                    true
                                }
                                Ok(None) => true,
                                Err(e) => {
                                    need_key = true;
                                    ltr.reset();
                                    probe.dropped();
                                    // Kept in the title (the "decoder error" prefix survives the once-a-second refresh).
                                    status = format!("decoder error: {e}");
                                    false
                                }
                            };
                            if ok && let Some(a) = ltr.decoded(fid, fflags) {
                                let _ = sock.send_to(a.as_bytes(), from);
                            }
                        }
                    }
                }
                Ok(_) => {} // wrong size or not from the Mac
                Err(_) => {} // timeout, or e.g. ICMP-induced WSAECONNRESET after the sender went away
            }
        }
        // Checked on every pass, not only when idle: a stream of unrelated packets must not keep a stale frame alive.
        if cur.active && cur.progress.elapsed() > FRAME_DEADLINE {
            cur.active = false;
            need_key = true;
            lost += 1;
            probe.dropped();
        }
        // A stall (GPU hiccup, window drag) leaves seconds of old video in the socket buffer; decoding it all would
        // show the past. Throw it away and resync on the next keyframe.
        if worked.elapsed() > STALL {
            let _ = sock.set_nonblocking(true);
            while sock.recv_from(&mut buf).is_ok() {}
            let _ = sock.set_nonblocking(false);
            if cur.active {
                probe.dropped();
            }
            cur.active = false;
            need_key = true;
            lost += 1;
            probe.stall();
        }
        // While this PC drives the Mac: the pointer where our own moves put it, on whichever display that is.
        let pred = geom.filter(|_| cursor_overlay).and_then(|g| crate::kvm::predicted().map(|p| g.contains(p).then(|| g.pixels(p))));
        let predicting = pred.is_some();
        cursor_dirty |= cursor.set_prediction(pred);
        cursor_dirty |= cursor.resolve(&cursors);
        cursor_dirty |= cursor.drawing(cursor_overlay, Instant::now()).is_some() != cursor_drawn;
        if !cursor_overlay {
            cursor_dirty = false;
        }
        // Cursor-only updates reuse the decoded picture; coalesce until the next allowed present.
        // Pointer-only presents never wait for the display (try_only): a skipped one is retried 1 ms later.
        if !rebuild_gpu && (size() != drawn || (cursor_dirty && last_present.elapsed() >= Duration::from_millis(3))) {
            if let Some(p) = &last {
                let sprite = cursor.drawing(cursor_overlay, Instant::now());
                let shown = sprite.is_some();
                match gpu.present(p, size(), sprite, true) {
                    Ok(true) => {
                        drawn = size();
                        cursor_drawn = shown;
                        cursor_dirty = false;
                        last_present = Instant::now();
                        probe.cursor_present(false);
                    }
                    Ok(false) => {
                        last_present = Instant::now() - Duration::from_millis(2);
                        probe.cursor_present(true);
                    }
                    Err(_) => rebuild_gpu = true,
                }
            } else {
                drawn = size();
            }
        }
        if rebuild_gpu {
            // The decoder holds the old device, so it goes too; the next keyframe brings everything back.
            match video::Gpu::new(hwnd, monitor, size()) {
                Ok(g) => {
                    gpu = g;
                    dec = None;
                    ltr.reset();
                    last = None;
                    cursor_drawn = false;
                    need_key = true;
                    rebuild_gpu = false;
                }
                Err(e) => {
                    set_title(&format!("graphics error: {e}"));
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
        let timeout = if cursor_dirty && last.is_some() {
            Duration::from_millis(3).saturating_sub(last_present.elapsed()).max(Duration::from_millis(1))
        } else if predicting {
            Duration::from_millis(4) // moves wake us; this only plays out the blend after one
        } else {
            Duration::from_millis(10)
        };
        if timeout != last_timeout {
            let _ = sock.set_read_timeout(Some(timeout));
            last_timeout = timeout;
        }
        if let Some(p) = peer {
            if settings_sent.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                for s in settings.values() {
                    let _ = sock.send_to(s, p);
                }
                for e in &exp {
                    let _ = sock.send_to(e.as_bytes(), p);
                }
                settings_sent = Some(Instant::now());
            }
            // Each keyframe is a burst of hundreds of packets on a link the three displays share, so: none while a
            // keyframe is still arriving, and 200, 400, then every 800 ms while one is missing. With LTR the first two
            // requests are `R` (a small refresh frame), then `K`.
            let key_arriving = cur.active && cur.flags & 1 != 0;
            if need_key && !key_arriving && last_req.elapsed() > Duration::from_millis(200 << key_tries.min(2)) {
                let req = ltr.request(key_tries, user_key);
                let _ = sock.send_to(req.as_bytes(), p);
                last_req = Instant::now();
                key_tries += 1;
                if req == "K" {
                    probe.key_request();
                } else {
                    probe.refresh_request();
                }
            }
        }
        if stat_t.elapsed() >= Duration::from_secs(1) {
            let secs = stat_t.elapsed().as_secs_f64();
            if frames > 0 {
                let codec = dec.as_ref().map_or("H.264", |d| crate::config::Codec::from_id(d.codec).label());
                status = format!(
                    "{:.0} fps · {mac} · decode {:.1} ms · present {:.1} ms · {:.1} Mbps · {codec}{}{}",
                    frames as f64 / secs,
                    dec_time.as_secs_f64() * 1000.0 / frames as f64,
                    present_time.as_secs_f64() * 1000.0 / frames as f64,
                    bytes as f64 * 8.0 / secs / 1e6,
                    if lost > 0 { format!(" · {lost} lost") } else { String::new() },
                    if repaired + refreshes > 0 { format!(" · {repaired} repaired, {refreshes} refreshed") } else { String::new() }
                );
            } else if peer.is_some() && !status.starts_with("decoder error") {
                status = "idle (screen unchanged)".into();
            }
            if std::env::var_os("SB_VERBOSE").is_some() {
                println!("{title}: {status}");
            }
            if settings.get(&b'X').map(Vec::as_slice) != Some(capabilities().as_bytes()) {
                settings.insert(b'X', capabilities().as_bytes().to_vec()); // kvm.json `local_cursor` changed
                settings_sent = None;
            }
            if *EXPERIMENTAL.lock().unwrap() != exp {
                exp = experimental(); // saved on the Experimental page
                settings_sent = None;
            }
            // Benchmark: with a bench.txt in the settings folder, keep every statistics line plus a `video,` row
            // (probe::Probe::HEADER names its columns; the header is written when the file is new).
            let bench = crate::config::dir().join("bench.txt").exists();
            let mode = if probe.bench() { gpu.composition_mode() } else { "" };
            let row = probe.second(&title, mode);
            probe.set_bench(bench);
            if bench && (frames > 0 || row.is_some()) {
                use std::io::Write;
                let path = crate::config::dir().join("bench.csv");
                let new = !path.exists();
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                    if new {
                        let _ = writeln!(f, "{}", Probe::HEADER);
                    }
                    if frames > 0 {
                        let _ = writeln!(f, "{title}|{status}");
                    }
                    if let Some(row) = row {
                        let _ = writeln!(f, "{row}");
                    }
                }
            }
            set_title(&status);
            (frames, bytes, dec_time, present_time, lost, repaired, refreshes, stat_t) = (0, 0, Duration::ZERO, Duration::ZERO, 0, 0, 0, Instant::now());
        }
    }
    crate::kvm::wake_on_move(port, false);
}

/// The Linux side of `open_tcp`: says who we are and our screen size, then reads NAL units behind a 4-byte length
/// (SPS, PPS, then one slice per picture) and shows each picture. Reconnects until the window closes.
fn receive_tcp(addr: SocketAddr, blank: bool, hwnd: isize, title: String, size: Arc<AtomicU64>, stop: Arc<AtomicBool>, screen: (i32, i32)) {
    use std::io::{Read, Write};
    let hwnd = HWND(hwnd as _);
    unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
    crate::priority::set_thread_above_normal(true);
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let size = || {
        let s = size.load(Ordering::Relaxed);
        ((s >> 32) as u32, s as u32)
    };
    let set_title = |s: &str| unsafe { _ = SetWindowTextW(hwnd, &HSTRING::from(format!("{title} — {s}   [F11 fullscreen]"))) };
    let gpu_new = || loop {
        match video::Gpu::new(hwnd, monitor, size()) {
            Ok(g) => break Some(g),
            Err(e) => {
                set_title(&format!("graphics error: {e}. Retrying…"));
                if stop.load(Ordering::Relaxed) {
                    break None;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    };
    let Some(mut gpu) = gpu_new() else { return };
    let pc_id = crate::config::Config::load().pc_id;
    // share.rs takes 640..=4096 x 480..=4096; H.264 wants the width a multiple of 8.
    let (w, h) = ((screen.0.clamp(640, 4096) & !7) as u32, (screen.1.clamp(480, 4096) & !1) as u32);
    let sc = [0u8, 0, 0, 1];
    while !stop.load(Ordering::Relaxed) {
        set_title("connecting…");
        let s = match TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
            Ok(s) => s,
            Err(e) => {
                set_title(&format!("can't reach {addr}: {e}. Retrying…"));
                for _ in 0..20 {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                continue;
            }
        };
        let _ = s.set_nodelay(true);
        let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
        if (&s).write_all(format!("i {pc_id}\ns {w} {h} {w} {}\n", blank as u8).as_bytes()).is_err() {
            continue;
        }
        set_title("waiting for the picture (the first time, allow it on that screen)…");
        let (mut dec, mut sps, mut pps): (Option<video::Decoder>, Vec<u8>, Vec<u8>) = (None, Vec::new(), Vec::new());
        let mut last: Option<video::Picture> = None;
        let mut drawn = size();
        let mut data: Vec<u8> = Vec::new();
        let mut tmp = vec![0u8; 1 << 16];
        let mut beat = Instant::now();
        let (mut frames, mut bytes, mut stat_t) = (0u32, 0usize, Instant::now());
        let mut total = 0usize; // bytes received on this connection
        let why = 'conn: loop {
            if stop.load(Ordering::Relaxed) {
                break "closed".to_string();
            }
            if beat.elapsed() > Duration::from_secs(1) {
                if (&s).write_all(b"h\n").is_err() {
                    break "send failed".into();
                }
                beat = Instant::now();
            }
            match (&s).read(&mut tmp) {
                Ok(0) => break "closed there".into(),
                Ok(n) => {
                    data.extend_from_slice(&tmp[..n]);
                    bytes += n;
                    total += n;
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => break e.to_string(),
            }
            let mut at = 0;
            while data.len() - at >= 4 {
                if at == 0 && total == data.len() && data.starts_with(&[0xFF; 4]) {
                    break 'conn REPLACED.into(); // linux/src/share.rs: another computer has this screen now
                }
                let n = u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
                if n == 0 || n >= 1 << 24 {
                    break 'conn "not a ScreenBridge stream".into();
                }
                if data.len() - at < 4 + n {
                    break;
                }
                let nal = &data[at + 4..at + 4 + n];
                at += 4 + n;
                match nal[0] & 31 {
                    7 => sps = nal.to_vec(),
                    8 => pps = nal.to_vec(),
                    kind @ (1 | 5) => {
                        let idr = kind == 5;
                        if idr && dec.is_none() {
                            dec = video::Decoder::new(&gpu.device, 0).map_err(|e| set_title(&format!("decoder error: {e}"))).ok();
                        }
                        let Some(d) = dec.as_mut() else { continue };
                        let mut au = Vec::with_capacity(n + sps.len() + pps.len() + 12);
                        if idr {
                            for p in [&sps, &pps] {
                                au.extend_from_slice(&sc);
                                au.extend_from_slice(p);
                            }
                        }
                        au.extend_from_slice(&sc);
                        au.extend_from_slice(nal);
                        if let Ok(Some(pic)) = d.decode(&au, 0) {
                            drawn = size();
                            if gpu.present(&pic, drawn, None, false).is_err() {
                                let Some(g) = gpu_new() else { break 'conn "closed".into() };
                                gpu = g;
                                // The decoder went with the old device, and the next keyframe can be many minutes
                                // away (share.py sends almost none): a new connection starts with one.
                                break 'conn "graphics restarted".into();
                            }
                            last = Some(pic);
                            if let Some(f) = ON_FIRST_PICTURE.lock().unwrap().take() {
                                f();
                            }
                            frames += 1;
                        }
                    }
                    _ => {}
                }
            }
            data.drain(..at);
            if size() != drawn
                && let Some(p) = &last
            {
                drawn = size();
                let _ = gpu.present(p, drawn, None, false);
            }
            if stat_t.elapsed() >= Duration::from_secs(1) {
                let secs = stat_t.elapsed().as_secs_f64();
                if frames > 0 {
                    set_title(&format!("{:.0} fps · {:.1} Mbps · H.264", frames as f64 / secs, bytes as f64 * 8.0 / secs / 1e6));
                } else if last.is_some() {
                    set_title("idle (screen unchanged)");
                }
                (frames, bytes, stat_t) = (0, 0, Instant::now());
            }
        };
        let _ = s.shutdown(std::net::Shutdown::Both);
        if why == REPLACED {
            // Reconnecting would take the screen back from the other computer, which would take it back again.
            set_title("another computer is showing this screen now. Start sharing again to take it back");
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
            return;
        }
        if !stop.load(Ordering::Relaxed) {
            set_title(&format!("disconnected ({why}). Reconnecting…"));
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

const REPLACED: &str = "replaced";

unsafe fn set_fullscreen(hwnd: HWND, st: &State, on: bool) {
    unsafe {
        // The flag is set first: the Win32 calls below re-enter wndproc and may read it.
        let was = st.fullscreen.replace(on);
        if on {
            let mut rect = RECT::default();
            _ = GetWindowRect(hwnd, &mut rect);
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            if !was {
                st.saved.set((style, rect));
            }
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            let m = mi.rcMonitor;
            SetWindowLongPtrW(hwnd, GWL_STYLE, (style & !(WS_OVERLAPPEDWINDOW.0 as isize)) | WS_POPUP.0 as isize);
            _ = SetWindowPos(hwnd, Some(HWND_TOP), m.left, m.top, m.right - m.left, m.bottom - m.top, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
        } else {
            let (style, r) = st.saved.get();
            SetWindowLongPtrW(hwnd, GWL_STYLE, style);
            _ = SetWindowPos(hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
        }
    }
}

/// Native popup menu at the cursor (or the window corner if the cursor is elsewhere).
fn show_menu(hwnd: HWND, st: &State) {
    let s = st.s.borrow().clone();
    let id = unsafe {
        let item = |m: HMENU, on: bool, id: usize, text: &str| {
            let flags = MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED };
            _ = AppendMenuW(m, flags, id, &HSTRING::from(text));
        };
        let sub = |m: HMENU, s: HMENU, label: &str| _ = AppendMenuW(m, MF_POPUP, s.0 as usize, &HSTRING::from(label));
        let m = CreatePopupMenu().unwrap();
        let b = CreatePopupMenu().unwrap();
        for v in [5u32, 10, 15, 20, 30, 50, 80] {
            item(b, s.mbps == v, (100 + v) as usize, &format!("{v} Mbps"));
        }
        sub(m, b, "Bitrate");
        let c = CreatePopupMenu().unwrap();
        use crate::config::Codec;
        item(c, s.codec == Codec::H264, 201, "H.264 (hardware encode on the Mac)");
        item(c, s.codec == Codec::Hevc, 202, "HEVC (hardware encode on the Mac)");
        item(c, s.codec == Codec::Av1, 203, "AV1 (software encode: uses Mac CPU)");
        item(c, s.codec == Codec::Vp9, 204, "VP9 (software encode: uses Mac CPU)");
        sub(m, c, "Codec");
        let f = CreatePopupMenu().unwrap();
        item(f, !s.fps120, 301, "60 fps");
        item(f, s.fps120, 302, "120 fps");
        sub(m, f, "Frame rate");
        let e = CreatePopupMenu().unwrap();
        item(e, !s.speed, 401, "Quality");
        item(e, s.speed, 402, "Speed");
        sub(m, e, "Encoder priority");
        let r = CreatePopupMenu().unwrap();
        item(r, s.low_latency_rc, 501, "Low-latency (Apple)");
        item(r, !s.low_latency_rc, 502, "Standard");
        sub(m, r, "Rate control");
        item(m, s.cursor_overlay, if s.cursor_overlay { 602 } else { 601 }, "Draw the cursor on the PC (lower pointer lag)");
        _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        item(m, st.fullscreen.get(), 1, "Fullscreen\tF11");
        item(m, false, 2, "Refresh picture");
        _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        item(m, false, 3, "Close\tAlt+F4");

        let mut wr = RECT::default();
        _ = GetWindowRect(hwnd, &mut wr);
        let mut p = POINT::default();
        _ = GetCursorPos(&mut p);
        if p.x < wr.left || p.x >= wr.right || p.y < wr.top || p.y >= wr.bottom {
            p = POINT { x: wr.left + 40, y: wr.top + 40 };
        }
        _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None).0 as u32;
        _ = DestroyMenu(m); // also destroys the submenus
        id
    };
    let msg = match id {
        1 => {
            let on = !st.fullscreen.get();
            unsafe { set_fullscreen(hwnd, st, on) };
            None
        }
        2 => Some("K".to_string()),
        3 => {
            unsafe { _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            None
        }
        101..=199 => {
            st.s.borrow_mut().mbps = id - 100;
            remember(|c| if let Some(d) = c.displays.get_mut(st.display) { d.mbps = Some(id - 100) });
            Some(format!("B{}", id - 100))
        }
        201..=204 => {
            let codec = crate::config::Codec::from_id((id - 201) as u8);
            st.s.borrow_mut().codec = codec;
            remember(|c| if let Some(d) = c.displays.get_mut(st.display) { d.codec = Some(codec) });
            Some(codec.wire().into())
        }
        301 | 302 => {
            st.s.borrow_mut().fps120 = id == 302;
            remember(|c| if let Some(d) = c.displays.get_mut(st.display) { d.fps = Some(if id == 302 { 120 } else { 60 }) });
            Some(if id == 302 { "F120" } else { "F60" }.into())
        }
        401 | 402 => {
            st.s.borrow_mut().speed = id == 402;
            remember(|c| c.speed = id == 402);
            Some(if id == 402 { "S1" } else { "S0" }.into())
        }
        501 | 502 => {
            st.s.borrow_mut().low_latency_rc = id == 501;
            remember(|c| c.low_latency_rc = id == 501);
            Some(if id == 501 { "L1" } else { "L0" }.into())
        }
        601 | 602 => {
            st.s.borrow_mut().cursor_overlay = id == 601;
            remember(|c| c.cursor_overlay = id == 601);
            Some(if id == 601 { "P1" } else { "P0" }.into())
        }
        _ => None,
    };
    if let Some(m) = msg {
        let _ = st.cmd.send(m.into_bytes());
    }
}

/// Menu choices become the defaults for the next connection (bitrate, codec and frame rate: for this display only).
fn remember(f: impl FnOnce(&mut crate::config::Config)) {
    let mut c = crate::config::Config::load();
    f(&mut c);
    let _ = c.save();
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let st = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if st.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp); // messages sent during CreateWindowExW
        }
        let st = &*st;
        match msg {
            // Minimized reports 0x0; keep the last real size so the swapchain isn't rebuilt at zero (black on restore).
            // The Mac stops encoding this display while minimized (V0) and sends a fresh keyframe on restore (V1, K).
            WM_SIZE if wp.0 == 1 => {
                crate::priority::set_viewer_active(&st.active, false);
                if !st.minimized.replace(true) {
                    let _ = st.cmd.send(b"V0".to_vec());
                }
                LRESULT(0)
            } // SIZE_MINIMIZED
            WM_SIZE => {
                crate::priority::set_viewer_active(&st.active, true);
                if st.minimized.replace(false) {
                    let _ = st.cmd.send(b"V1".to_vec());
                    let _ = st.cmd.send(b"K".to_vec());
                }
                let (w, h) = (lp.0 as u64 & 0xffff, (lp.0 as u64 >> 16) & 0xffff);
                st.size.store(w << 32 | h, Ordering::Relaxed);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            // From the KVM's computer-switch hotkey.
            m if m == WM_APP + 10 => {
                if wp.0 != 0 {
                    _ = ShowWindow(hwnd, SW_RESTORE);
                    set_fullscreen(hwnd, st, true); // always: the flag can say fullscreen while the window isn't
                    // Above whatever app is in front, once: topmost then back to normal leaves it on top of the normal band.
                    let f = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE;
                    _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, f);
                    _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, f);
                } else {
                    _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
                LRESULT(0)
            }
            WM_KEYDOWN if wp.0 == VK_F11.0 as usize => {
                let on = !st.fullscreen.get();
                set_fullscreen(hwnd, st, on);
                LRESULT(0)
            }
            // F10 arrives as a system key; handling it here also stops Windows from entering menu mode.
            WM_SYSKEYDOWN if wp.0 == VK_F10.0 as usize => {
                show_menu(hwnd, st);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_menu(hwnd, st);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0); // ends this viewer's own message loop only
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> CursorImage {
        CursorImage { w: 1, h: 1, hx: 0, hy: 0, bgra: vec![255; 4] }
    }

    /// Every single lost chunk is rebuilt by FEC, whatever the arrival order and wherever the parity lands
    /// (the last chunk first, before the chunk size is known, is the awkward case).
    #[test]
    fn frame_buffer_fec() {
        for n in [1usize, 700, 1401, 5000, 41_234] {
            let f: Vec<u8> = (0..n).map(|i| (i * 13 + 1) as u8).collect();
            let count = n.div_ceil(1400);
            let parity: Vec<_> = loss::encode(&f, 1400, 20, 3).iter().map(|p| loss::Parity::parse(p).unwrap()).collect();
            for lost in 0..count {
                for rev in [false, true] {
                    let mut order: Vec<usize> = (0..count).filter(|&i| i != lost).collect();
                    if rev {
                        order.reverse();
                    }
                    for at in [0, order.len()] {
                        let mut fb = FrameBuffer::new();
                        fb.reset(1, 3, count, Instant::now());
                        for (k, &i) in order.iter().enumerate() {
                            if k == at {
                                parity.iter().for_each(|p| _ = fb.add_parity(p.clone()));
                            }
                            fb.push_and_recover(i, &f[i * 1400..(i * 1400 + 1400).min(n)]);
                        }
                        if at == order.len() {
                            parity.iter().for_each(|p| _ = fb.add_parity(p.clone()));
                        }
                        assert_eq!(fb.got, count, "n {n} lost {lost} rev {rev} parity at {at}");
                        assert_eq!(fb.finish(), &f[..]);
                    }
                }
            }
        }
    }

    #[test]
    fn cursor_fallback_and_shape_replacement() {
        let store = CursorStore::default();
        let mut view = CursorView::default();
        let now = Instant::now();
        let mut state = CursorState { seq: 65535, visible: true, on_display: true, x: 20, y: 30, shape: 7 };
        view.update(state, now);
        assert!(!view.resolve(&store));
        assert!(view.drawing(true, now).is_none());
        store.insert(7, image());
        assert!(view.resolve(&store));
        assert_eq!(view.drawing(true, now).unwrap().shape, 7);
        state.seq = 0;
        state.shape = 8;
        state.x = 40;
        assert!(view.update(state, now));
        assert!(!view.resolve(&store));
        let sprite = view.drawing(true, now).unwrap();
        assert_eq!((sprite.shape, sprite.x, sprite.y), (7, 40, 30));
        store.insert(8, image());
        assert!(view.resolve(&store));
        let first = view.image.as_ref().unwrap().1.clone();
        store.insert(8, image());
        assert!(view.resolve(&store));
        assert!(!Arc::ptr_eq(&first, &view.image.as_ref().unwrap().1));
        assert!(!view.resolve(&store));
    }

    #[test]
    fn stale_state_visibility_and_timeout() {
        let store = CursorStore::default();
        store.insert(7, image());
        let mut view = CursorView::default();
        let now = Instant::now();
        let state = CursorState { seq: 4, visible: true, on_display: true, x: 20, y: 30, shape: 7 };
        view.update(state, now);
        view.resolve(&store);
        assert!(view.drawing(true, now).is_some());
        assert!(view.drawing(false, now).is_none());
        assert!(!view.update(CursorState { seq: 3, x: 99, ..state }, now + Duration::from_millis(500)));
        assert!(!view.update(state, now + Duration::from_millis(500)));
        assert_eq!(view.x, 20);
        assert!(view.drawing(true, now + Duration::from_millis(999)).is_some());
        assert!(view.drawing(true, now + Duration::from_secs(1)).is_none());
        // An unchanged heartbeat brings the pointer back after a timeout.
        view.update(CursorState { seq: 5, ..state }, now + Duration::from_secs(1));
        assert!(view.drawing(true, now + Duration::from_secs(1)).is_some());
        view.update(CursorState { seq: 6, visible: false, ..state }, now);
        assert!(view.drawing(true, now).is_none());
        view.update(CursorState { seq: 7, on_display: false, ..state }, now);
        assert!(view.drawing(true, now).is_none());
    }
}
