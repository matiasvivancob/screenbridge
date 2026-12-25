//! ScreenBridge for Linux (KDE Wayland): shows a Mac's extra displays on this machine's monitors, and takes
//! keyboard and mouse from the seat or a computer named in kvm.json (kvm.rs), which can also show an extra monitor of this one (share.rs).
//!   screenbridge                  link to the Mac; turn displays on from the Mac's menu
//!   screenbridge --on             same, and turn every display on once linked
//!   screenbridge --view PORT N    one bare viewer on monitor N, for testing with tools/test_sender.py
//! Add --windowed to --view for a window. SB_VERBOSE=1 prints statistics. Settings: ~/.config/ScreenBridge/config.json
//! Updates itself from GitHub releases at start and hourly (windows/src/update.rs); to check now, restart the service.

#[path = "../../windows/src/config.rs"]
#[allow(dead_code)]
mod config;
#[path = "../../windows/src/cursor.rs"]
#[allow(dead_code)]
mod cursor;
mod kvm;
#[path = "../../windows/src/loss.rs"]
mod loss;
#[path = "../../windows/src/probe.rs"]
#[allow(dead_code)] // statistics are Windows-only for now; Linux uses the probe reply
mod probe;
#[path = "../../windows/src/session.rs"]
#[allow(dead_code)]
mod session;
mod share;
#[path = "../../windows/src/update.rs"]
#[allow(dead_code)]
mod update;
mod video;
mod viewer;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

fn main() {
    // session.rs introduces this machine by COMPUTERNAME. Set before any other thread exists.
    if let Ok(h) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
        // In a distrobox the name is "<container>.<host>"; keep the host's.
        let h = std::env::var("CONTAINER_ID").ok().and_then(|c| h.trim().strip_prefix(&format!("{c}.")).map(str::to_string)).unwrap_or_else(|| h.trim().into());
        // A Steam Deck says so (Bazzite and SteamOS name it "bazzite"/"steamdeck"); "Jupiter" LCD, "Galileo" OLED.
        let deck = std::fs::read_to_string("/sys/devices/virtual/dmi/id/product_name").is_ok_and(|p| matches!(p.trim(), "Jupiter" | "Galileo"));
        unsafe { std::env::set_var("COMPUTERNAME", if deck { "Steam Deck".into() } else { h }) };
    }
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--check") {
        return println!("{}", update::VERSION); // the updater: does this build start here? Nothing else may run first
    }
    let rx = viewer::init();
    if let Some(i) = args.iter().position(|a| a == "--view") {
        let port = args.get(i + 1).and_then(|p| p.parse().ok()).unwrap_or(config::FIRST_VIDEO_PORT);
        let monitors = config::monitors();
        let m = args.get(i + 2).and_then(|n| n.parse::<usize>().ok()).and_then(|n| monitors.get(n)).or(monitors.first()).expect("no monitors");
        let cfg = config::Config::load();
        let settings = viewer::Settings {
            mbps: cfg.mbps,
            codec: cfg.codec,
            fps120: cfg.fps == 120,
            speed: cfg.speed,
            low_latency_rc: cfg.low_latency_rc,
            cursor_overlay: cfg.cursor_overlay,
        };
        let spec = viewer::Spec { id: 0, display: 0, port, peer: None, monitor: m.rect, fullscreen: !args.iter().any(|a| a == "--windowed"), title: format!("ScreenBridge :{port}"), settings, cursors: Arc::default() };
        let (tx, _closed) = mpsc::channel();
        let _h = viewer::open(spec, tx).expect("UDP port in use");
        viewer::run(rx, true);
        return;
    }

    println!("ScreenBridge {}", update::VERSION);
    // linux/service.sh restarts the service if this file doesn't appear after a start.
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR") {
        let _ = std::fs::write(std::path::Path::new(&d).join("screenbridge.ready"), update::VERSION);
    }
    kvm::start();
    let (cmd, cmds) = mpsc::channel();
    let state = session::new_state();
    let quit = cmd.clone();
    let st = state.clone();
    let sharing = move || {
        let s = st.lock().unwrap();
        matches!(s.status, session::Status::Linked(_)) && s.displays.iter().any(|d| d.on) || kvm::IN_USE.load(Ordering::Relaxed) || share::showing()
    };
    update::start(sharing, move || {
        let _ = quit.send(session::Command::Quit); // the Mac drops this machine's displays cleanly
        std::thread::sleep(std::time::Duration::from_secs(1));
        update::reexec();
    });
    let macs = session::Macs::default();
    let (m, s, c) = (macs.clone(), state.clone(), cmd.clone());
    std::thread::spawn(move || session::discover(m));
    let turn_on = AtomicBool::new(args.iter().any(|a| a == "--on"));
    let link = std::thread::spawn(move || {
        session::run(macs, cmds, s.clone(), || {
            let mut s = s.lock().unwrap();
            println!("{:?} {:?}", s.status, s.displays);
            if let Some((title, text)) = s.balloon.take() {
                println!("{title}: {text}");
            }
            if matches!(s.status, session::Status::Linked(_)) && turn_on.swap(false, Ordering::Relaxed) {
                let _ = c.send(session::Command::SetAll(true));
            }
        })
    });
    viewer::run(rx, false); // until Ctrl+C
    let _ = cmd.send(session::Command::Quit);
    let _ = link.join();
}
