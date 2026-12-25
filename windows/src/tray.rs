//! Notification-area app. Nothing connects on its own: the user starts sharing this PC's screens, keyboard and mouse
//! with a client (a Mac) from the main window or this menu, and stops it the same way. The menu also turns each
//! display on or off while sharing. Double-click the icon: open the main window.

use crate::session::{self, Command, LinkState, Macs, Shared, Status};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_STATUS: u32 = WM_APP + 2;
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// From the main window (settings.rs): start sharing with the Mac saved as `mac_name`, or stop.
pub const WM_START: u32 = WM_APP + 4;
pub const WM_STOP: u32 = WM_APP + 5;

const ID_ALL: usize = 1;
const ID_SETTINGS: usize = 2;
const ID_AUTOSTART: usize = 3;
const ID_QUIT: usize = 4;
const ID_LINK: usize = 5;
const ID_RESTART: usize = 7;
const WM_RESTART: u32 = WM_APP + 3;
const ID_UPDATE: usize = 8;
const ID_CHANNEL_BASE: usize = 90; // + 0 stable, 1 testing, 2 off
static TRAY: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
const ID_DISPLAY_BASE: usize = 100;

struct App {
    state: Shared,
    link: Sender<Command>,
    thread: Option<std::thread::JoinHandle<()>>,
}

static APP: Mutex<Option<App>> = Mutex::new(None);
/// The Linux client's screen while sharing with one, and its name.
static LINUX_VIEW: Mutex<Option<(crate::viewer::Handle, String)>> = Mutex::new(None);

pub fn run() {
    unsafe {
        // One tray icon per settings folder: a second launch (e.g. autostart + manual) just exits, while a portable
        // copy with its own data folder can run next to an installed one.
        let name = instance_name("ScreenBridgeTray");
        // After a restart the old process may still be exiting: wait for it a few seconds.
        let wait = std::env::args().any(|a| a == "--restart");
        let mut tries = 0;
        let _guard = loop {
            let g = CreateMutexW(None, true, &name);
            if GetLastError() != ERROR_ALREADY_EXISTS {
                break g;
            }
            if let Ok(h) = g {
                _ = CloseHandle(h);
            }
            tries += 1;
            if !wait || tries > 50 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        let inst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: w!("ScreenBridgeTray"), ..Default::default() };
        RegisterClassW(&wc);
        // A hidden top-level window, not message-only: only top-level windows receive the TaskbarCreated broadcast
        // that tells us Explorer restarted and the icon must be added again.
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, w!("ScreenBridgeTray"), w!("ScreenBridge Tray"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst.into()), None).unwrap();
        add_icon(hwnd);
        TRAY.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);

        let macs: Macs = Arc::new(Mutex::new(Vec::new()));
        let m = macs.clone();
        std::thread::spawn(move || session::discover(m));

        let state = session::new_state();
        let (tx, rx) = std::sync::mpsc::channel();
        let (s, h) = (state.clone(), hwnd.0 as isize);
        let thread = std::thread::spawn(move || {
            session::run(macs, rx, s, move || {
                _ = PostMessageW(Some(HWND(h as _)), WM_STATUS, WPARAM(0), LPARAM(0));
            })
        });
        *APP.lock().unwrap() = Some(App { state, link: tx, thread: Some(thread) });
        // Old duplicates in kvm.json (a Deck saved by IP and again by id) become one before the engine reads it.
        let mut k = crate::kvm::KvmCfg::load();
        if crate::kvm::adopt(&mut k.machines, &crate::config::current_machines()) {
            _ = k.save();
        }
        crate::kvm::start(move || {
            _ = PostMessageW(Some(HWND(h as _)), WM_STATUS, WPARAM(0), LPARAM(0));
        });
        crate::update::start(|| sharing(&snapshot()) || LINUX_VIEW.lock().unwrap().is_some(), restart);
        crate::update::start_menu_entry();
        on_status(hwnd); // status.json from a previous run must not say "sharing"
        if !std::env::args().any(|a| a == "--restart") {
            open_window(); // started by hand: show the main window (an update restart stays in the tray)
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
    }
}

/// A per-settings-folder name for a single-instance mutex.
pub fn instance_name(prefix: &str) -> HSTRING {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new(); // fixed keys: same value in every process
    crate::config::dir().to_string_lossy().to_lowercase().hash(&mut h);
    HSTRING::from(format!("Local\\{prefix}-{:016x}", h.finish()))
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

fn copy(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

unsafe fn add_icon(hwnd: HWND) {
    unsafe {
        let inst = GetModuleHandleW(None).unwrap();
        let mut d = icon_data(hwnd);
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = LoadIconW(Some(inst.into()), PCWSTR(1 as _)).unwrap_or_default();
        copy(&mut d.szTip, "ScreenBridge");
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
    }
}

fn status_text(s: &LinkState) -> String {
    let on = s.displays.iter().filter(|d| d.on).count();
    match &s.status {
        Status::Off => "Not sharing".into(),
        Status::Searching => "Looking for the Mac…".into(),
        Status::WaitingForApproval(mac) => format!("Click Allow on {mac}"),
        Status::Linked(mac) if on == 0 => format!("Connected to {mac} · no displays on"),
        Status::Linked(mac) => format!("Connected to {mac} · {on} display{} on", if on == 1 { "" } else { "s" }),
        Status::Retrying(why) => format!("{why}. Trying again…"),
    }
}

/// Link thread -> tray: new tooltip, and a balloon if the user needs to know something.
unsafe fn on_status(hwnd: HWND) {
    let (text, balloon) = {
        let g = APP.lock().unwrap();
        let mut s = g.as_ref().unwrap().state.lock().unwrap();
        (status_text(&s), s.balloon.take())
    };
    write_status(&text);
    let mut d = icon_data(hwnd);
    d.uFlags = NIF_TIP;
    copy(&mut d.szTip, &format!("ScreenBridge: {text}\nKVM: {}", crate::kvm::status_text()));
    if let Some((title, body)) = balloon {
        d.uFlags |= NIF_INFO;
        d.dwInfoFlags = NIIF_INFO;
        copy(&mut d.szInfoTitle, &title);
        copy(&mut d.szInfo, &body);
    }
    unsafe { _ = Shell_NotifyIconW(NIM_MODIFY, &d) };
}

/// status.json, read by the main window: whether we are sharing and what the link and keyboard/mouse are doing.
fn write_status(link: &str) {
    let link = match LINUX_VIEW.lock().unwrap().as_ref() {
        Some((_, name)) => format!("{name}'s screen is on this PC"),
        None => link.to_string(),
    };
    let v = serde_json::json!({"sharing": sharing(&snapshot()), "link": link, "kvm": crate::kvm::status_text()});
    let p = crate::config::dir().join("status.json");
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

fn sharing(s: &LinkState) -> bool {
    crate::kvm::is_enabled() || !matches!(s.status, Status::Off)
}

/// Screens and keyboard/mouse together, with the Mac saved as `mac_name` (a running link to another Mac is dropped).
fn start_sharing() {
    send(Command::Disconnect);
    close_linux_view();
    let cfg = crate::config::Config::load();
    let machine = crate::config::load_machines().into_iter().find(|m| !cfg.linux_client.is_empty() && m.id == cfg.linux_client);
    let Some(m) = machine else {
        crate::kvm::set_client(None);
        send(Command::Start);
        crate::kvm::set_enabled(true);
        return;
    };
    // A Linux machine: its screen in a viewer on the first display's monitor, and the keyboard and mouse go to it.
    crate::kvm::set_client(Some(m.id.clone()));
    crate::kvm::set_enabled(true);
    if m.screen != 0
        && let Ok(ip) = m.ip.parse::<std::net::IpAddr>()
    {
        let monitors = crate::config::monitors();
        let want = cfg.displays.iter().find(|d| d.enabled).map(|d| d.monitor.clone()).unwrap_or_default();
        if let Some(mon) = monitors.iter().find(|x| x.device == want).or(monitors.iter().find(|x| x.primary)).or(monitors.first()) {
            let spec = crate::viewer::Spec {
                id: 0,
                display: 0,
                port: 0,
                peer: None,
                monitor: mon.rect,
                fullscreen: true,
                title: format!("ScreenBridge · {}", m.name),
                settings: crate::viewer::Settings { mbps: cfg.mbps, codec: cfg.codec, fps120: false, speed: cfg.speed, low_latency_rc: false, cursor_overlay: false },
                cursors: Default::default(),
            };
            let (tx, _closed) = std::sync::mpsc::channel();
            // The keyboard and mouse go there once its picture shows (not onto a screen that stays black).
            *crate::viewer::ON_FIRST_PICTURE.lock().unwrap() = Some(Box::new(crate::kvm::go_client));
            if let Ok(h) = crate::viewer::open_tcp(spec, std::net::SocketAddr::new(ip, m.screen), cfg.blank_screen.contains(&m.id), tx) {
                *LINUX_VIEW.lock().unwrap() = Some((h, m.name.clone()));
                return;
            }
            crate::viewer::ON_FIRST_PICTURE.lock().unwrap().take();
        }
    }
    crate::kvm::go_client(); // it offers no screen (or the viewer couldn't open): the hotkey and keys only
}

fn close_linux_view() {
    crate::viewer::ON_FIRST_PICTURE.lock().unwrap().take();
    if let Some((h, _)) = LINUX_VIEW.lock().unwrap().take() {
        h.close();
    }
}

fn stop_sharing() {
    send(Command::Disconnect);
    close_linux_view();
    crate::kvm::set_enabled(false);
    crate::kvm::set_client(None);
}

fn send(c: Command) {
    if let Some(app) = APP.lock().unwrap().as_ref() {
        let _ = app.link.send(c);
    }
}

fn snapshot() -> LinkState {
    APP.lock().unwrap().as_ref().unwrap().state.lock().unwrap().clone()
}

fn linked(s: &LinkState) -> bool {
    matches!(s.status, Status::Linked(_))
}

/// Stops the link thread (closing viewers and telling the Mac) before the process goes away.
fn shutdown() {
    crate::kvm::shutdown();
    let t = {
        let mut g = APP.lock().unwrap();
        let app = g.as_mut().unwrap();
        let _ = app.link.send(Command::Quit);
        app.thread.take()
    };
    if let Some(t) = t {
        let _ = t.join();
    }
}

/// From any thread (the Mac asked for it): restart on the tray thread.
pub fn restart() {
    let h = TRAY.load(std::sync::atomic::Ordering::Relaxed);
    if h != 0 {
        unsafe { _ = PostMessageW(Some(HWND(h as _)), WM_RESTART, WPARAM(0), LPARAM(0)) };
    }
}

/// A fresh process takes over once this one is gone. After an update that is the new exe at the same path.
fn relaunch() {
    shutdown();
    let _ = std::process::Command::new(crate::update::exe()).arg("--restart").spawn();
    unsafe { PostQuitMessage(0) };
}

const CHANNELS: [(crate::config::Channel, &str); 3] = [
    (crate::config::Channel::Stable, "Install stable releases automatically"),
    (crate::config::Channel::Testing, "Install testing releases (pre-releases) too"),
    (crate::config::Channel::Off, "Don't install automatically"),
];

fn autostart() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, w!("ScreenBridge"), RRF_RT_REG_SZ, None, None, None).is_ok() }
}

fn set_autostart(on: bool) {
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let v: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("ScreenBridge"), REG_SZ.0, Some(v.as_ptr() as _), (v.len() * 2) as u32);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("ScreenBridge"));
        }
    }
}

/// The main window (a second process; if it is already open it just comes to the front).
fn open_window() {
    unsafe { _ = AllowSetForegroundWindow(ASFW_ANY) }; // we have the user's click; let the window take the focus
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--settings").spawn();
    }
}

unsafe fn show_menu(hwnd: HWND) {
    unsafe {
        let s = snapshot();
        let m = CreatePopupMenu().unwrap();
        _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 0, &HSTRING::from(status_text(&s)));
        _ = AppendMenuW(m, MF_SEPARATOR, 0, None);

        if linked(&s) {
            if s.displays.is_empty() {
                _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 0, &HSTRING::from("No displays configured (open Settings)"));
            }
            for d in &s.displays {
                let flags = MF_STRING | if d.on { MF_CHECKED } else { MF_UNCHECKED };
                _ = AppendMenuW(m, flags, ID_DISPLAY_BASE + d.id, &HSTRING::from(&d.label));
            }
            if !s.displays.is_empty() {
                let any_on = s.displays.iter().any(|d| d.on);
                _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
                _ = AppendMenuW(m, MF_STRING, ID_ALL, &HSTRING::from(if any_on { "Turn all displays off" } else { "Turn all displays on" }));
            }
            _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        }
        let on = sharing(&s);
        let cfg = crate::config::Config::load();
        let linux = crate::config::load_machines().into_iter().find(|m| !cfg.linux_client.is_empty() && m.id == cfg.linux_client);
        let mac = linux.map_or(cfg.mac_name, |m| m.name);
        let start = if mac.is_empty() { "Start sharing with the Mac".to_string() } else { format!("Start sharing with {mac}") };
        _ = AppendMenuW(m, MF_STRING, ID_LINK, &HSTRING::from(if on { "Stop sharing".to_string() } else { start }.replace('&', "&&")));
        if on {
            _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 0, &HSTRING::from(format!("Keyboard & mouse: {}", crate::kvm::status_text())));
        }
        _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        _ = AppendMenuW(m, MF_STRING, ID_SETTINGS, w!("Open ScreenBridge…"));
        _ = SetMenuDefaultItem(m, ID_SETTINGS as u32, 0); // bold: what a double-click does
        _ = AppendMenuW(m, MF_STRING | if autostart() { MF_CHECKED } else { MF_UNCHECKED }, ID_AUTOSTART, w!("Start with Windows"));
        _ = AppendMenuW(m, MF_STRING, ID_RESTART, w!("Restart ScreenBridge (PC and Mac)"));
        _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let channel = crate::config::Config::load().update_channel;
        let updates = CreatePopupMenu().unwrap();
        let note = crate::update::status_text();
        _ = AppendMenuW(updates, MF_STRING | MF_GRAYED, 0, &HSTRING::from(if note.is_empty() { "Not checked yet".into() } else { note }));
        _ = AppendMenuW(updates, MF_STRING, ID_UPDATE, w!("Check for updates"));
        _ = AppendMenuW(updates, MF_SEPARATOR, 0, None);
        for (i, (c, name)) in CHANNELS.iter().enumerate() {
            _ = AppendMenuW(updates, MF_STRING | if *c == channel { MF_CHECKED } else { MF_UNCHECKED }, ID_CHANNEL_BASE + i, &HSTRING::from(*name));
        }
        _ = AppendMenuW(m, MF_POPUP, updates.0 as usize, &HSTRING::from(format!("ScreenBridge {}", crate::update::VERSION)));
        _ = AppendMenuW(m, MF_STRING, ID_QUIT, w!("Quit ScreenBridge"));

        let mut p = POINT::default();
        _ = GetCursorPos(&mut p);
        _ = SetForegroundWindow(hwnd); // so the menu closes when clicking elsewhere
        let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None).0 as usize;
        _ = DestroyMenu(m);
        match id {
            0 => {}
            ID_ALL => send(Command::SetAll(!s.displays.iter().any(|d| d.on))),
            ID_SETTINGS => open_window(),
            ID_AUTOSTART => set_autostart(!autostart()),
            ID_LINK if on => stop_sharing(),
            ID_LINK => start_sharing(),
            ID_RESTART => {
                if crate::kvm::restart_mac() {
                    std::thread::sleep(std::time::Duration::from_millis(200)); // let the line go out
                }
                relaunch();
            }
            ID_UPDATE => crate::update::check_now(),
            id if (ID_CHANNEL_BASE..ID_CHANNEL_BASE + CHANNELS.len()).contains(&id) => {
                let mut c = crate::config::Config::load();
                c.update_channel = CHANNELS[id - ID_CHANNEL_BASE].0;
                let _ = c.save();
                if c.update_channel != crate::config::Channel::Off {
                    crate::update::check_now();
                }
            }
            ID_QUIT => {
                shutdown();
                PostQuitMessage(0);
            }
            id if id >= ID_DISPLAY_BASE => {
                let want = s.displays.iter().find(|d| d.id == id - ID_DISPLAY_BASE).map(|d| !d.on).unwrap_or(true);
                send(Command::Toggle(id - ID_DISPLAY_BASE, want));
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        static TASKBAR_CREATED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let taskbar_created = *TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
        match msg {
            WM_TRAY => {
                match lp.0 as u32 {
                    WM_LBUTTONDBLCLK => open_window(),
                    WM_RBUTTONUP | WM_LBUTTONUP => show_menu(hwnd),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_START => {
                start_sharing();
                LRESULT(0)
            }
            WM_STOP => {
                stop_sharing();
                LRESULT(0)
            }
            WM_RESTART => {
                relaunch();
                LRESULT(0)
            }
            WM_STATUS => {
                on_status(hwnd);
                LRESULT(0)
            }
            WM_ENDSESSION => {
                shutdown(); // Windows shutting down: remove the Mac's displays cleanly
                LRESULT(0)
            }
            m if m == taskbar_created => {
                add_icon(hwnd); // Explorer restarted
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
