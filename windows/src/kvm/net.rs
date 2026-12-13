use super::*;
use std::fmt::Write as _;

/// The Mac whose display link is approved right now (session.rs), or None: the keyboard, mouse and clipboard go
/// only there, so they can never reach a different Mac from the one on screen.
pub(super) fn linked_mac() -> Option<std::net::IpAddr> {
    *crate::session::LINKED.lock().unwrap()
}

pub(super) fn reader() {
    loop {
        if !enabled() {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        let deck = DECK.load(SeqCst);
        if !deck && linux_client().is_some() {
            std::thread::sleep(Duration::from_millis(100)); // sharing with a Linux machine: no link to the Mac
            continue;
        }
        if !deck && linked_mac().is_none() {
            std::thread::sleep(Duration::from_millis(200)); // the Mac's screens aren't linked (yet)
            continue;
        }
        notify();
        let (host, port) = {
            let c = cfg();
            if deck {
                c.machines.get(TARGET.load(SeqCst)).map(target_addr).unwrap_or_default()
            } else {
                (linked_mac().map(|ip| ip.to_string()).unwrap_or_default(), c.port)
            }
        };
        let s = match (host.as_str(), port).to_socket_addrs().ok().and_then(|mut a| a.next()) {
            None => {
                klog(&format!("can't resolve {host}:{port}"));
                None
            }
            Some(a) => match TcpStream::connect_timeout(&a, Duration::from_secs(3)) {
                Ok(s) => {
                    klog(&format!("connected {a}"));
                    Some(s)
                }
                Err(e) => {
                    if deck {
                        klog(&format!("connect {a} failed: {e}")); // the Mac's retries would flood the log
                    }
                    None
                }
            },
        };
        if let Some(s) = s
            && let Ok(w) = s.try_clone()
            // A Linux machine trusts the first id it hears (its seat) and refuses others (docs/PROTOCOL.md).
            && (!deck || (&s).write_all(format!("i {}\n", config::Config::load().pc_id).as_bytes()).is_ok())
        {
            let _ = s.set_nodelay(true);
            let _ = s.set_write_timeout(Some(Duration::from_secs(2))); // a stuck Mac fails the write, not the sender
            {
                let mut st = STREAM.lock().unwrap();
                *st = Some(Arc::new(w));
                STREAM_GEN.fetch_add(1, SeqCst); // the Mac counts `m` lines per connection: so do we
            }
            LAST_RX.store(now_ms(), SeqCst);
            if deck != DECK.load(SeqCst) {
                klog("switched while connecting");
                continue; // switched while connecting
            }
            CONNECTED.store(true, SeqCst);
            enqueue(KvmEvent::Line(if deck { "h".into() } else { link().line.clone() })); // layout + clipboard switch for the Mac
            notify();
            let mut rd = BufReader::new(s);
            let mut buf = Vec::new();
            // Lines are capped at 12 MB (clipboard is 8 MB before base64); a longer one drops the link.
            let mut lines = 0u64;
            let end = loop {
                match rd.by_ref().take(12_000_000).read_until(b'\n', &mut buf) {
                    Ok(0) => break "EOF (closed by the other side or by us)".to_string(),
                    Err(e) => break format!("read error: {e}"),
                    Ok(_) if !buf.ends_with(b"\n") => break format!("line too long or cut ({} bytes)", buf.len()),
                    Ok(_) => {}
                }
                lines += 1;
                LAST_RX.store(now_ms(), SeqCst);
                if deck {
                    if lines == 1 {
                        klog(&format!("deck first line: {:?}", String::from_utf8_lossy(&buf).trim_end()));
                    }
                    if DECK_WAIT.swap(false, SeqCst) {
                        post_hook(WM_DECK, 0);
                    }
                    buf.clear();
                    continue; // it only answers heartbeats
                }
                let line = String::from_utf8_lossy(&buf);
                on_line(line.trim_end_matches(['\r', '\n']));
                buf.clear();
            };
            klog(&format!("link ended after {lines} lines: {end}"));
        }
        CONNECTED.store(false, SeqCst);
        *STREAM.lock().unwrap() = None;
        if deck {
            DECK.store(false, SeqCst); // also: refused or unreachable
            DECK_WAIT.store(false, SeqCst);
        }
        post_hook(WM_LEAVE, 0);
        notify();
        if deck {
            continue;
        }
        for _ in 0..40 {
            if DECK.load(SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

pub(super) fn on_line(line: &str) {
    if line == "R" {
        crate::tray::restart(); // the Mac's "Restart ScreenBridge (Mac and PC)"
    } else if line == "l" {
        post_hook(WM_LEAVE, 0);
    } else if line == "X" {
        post_hook(WM_BACK, 0);
    } else if let Some(f) = line.strip_prefix("x ").and_then(|f| f.parse::<f64>().ok()).filter(|f| (0.0..=1.0).contains(f)) {
        post_hook(WM_RETURN, (f * 1e6) as usize);
    } else if let Some(g) = line.strip_prefix("g ") {
        PREDICT.lock().unwrap().rects = pointer::parse_geometry(g);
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
pub(super) fn format_event(ev: &KvmEvent, out: &mut String) {
    out.clear();
    match ev {
        KvmEvent::Motion(dx, dy) => { let _ = writeln!(out, "m {dx} {dy}"); }
        KvmEvent::Key(u, down) => { let _ = writeln!(out, "k {u} {}", *down as u8); }
        KvmEvent::Consumer(cu, down) => { let _ = writeln!(out, "C {cu} {}", *down as u8); }
        KvmEvent::Button(b, down) => { let _ = writeln!(out, "b {b} {}", *down as u8); }
        KvmEvent::Wheel(v, h) => { let _ = writeln!(out, "w {v} {h}"); }
        KvmEvent::Line(s) => {
            out.push_str(s);
            out.push('\n');
        }
    }
}

/// Lines the Deck must not get (clipboard, layout, settings).
pub(super) fn for_mac(ev: &KvmEvent) -> bool {
    matches!(ev, KvmEvent::Line(s) if !matches!(s.as_str(), "h" | "r" | "l" | "e 0.5"))
}

pub(super) fn sender(rx: Receiver<KvmEvent>) {
    let mut line = String::with_capacity(64);
    let mut seen = 0u64;
    for ev in rx {
        let (s, generation) = {
            let st = STREAM.lock().unwrap();
            let Some(s) = st.clone() else { continue };
            (s, STREAM_GEN.load(SeqCst))
        };
        if for_mac(&ev) && DECK.load(SeqCst) {
            continue; // queued before the switch
        }
        let motion = matches!(ev, KvmEvent::Motion(..));
        format_event(&ev, &mut line);
        let mut w = &*s;
        if let Err(e) = w.write_all(line.as_bytes()) {
            // Never the payload: a `t` line is the whole clipboard.
            klog(&format!("write {:?} ({} bytes) failed: {e}", line.split(' ').next().unwrap_or("").trim_end(), line.len()));
            let _ = s.shutdown(Shutdown::Both);
        } else {
            bench_send(line.len(), motion);
            if let KvmEvent::Motion(dx, dy) = ev {
                moved(dx, dy, generation, &mut seen);
            }
        }
    }
}

pub(super) fn on_default_desktop() -> bool {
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

pub(super) fn mtime(name: &str) -> Option<SystemTime> {
    std::fs::metadata(path(name)).and_then(|m| m.modified()).ok()
}

/// Every second: settings saved by the settings window, lines it wants sent, monitor changes.
pub(super) fn poll_files(seen: &mut Option<SystemTime>) {
    let t = mtime("kvm.json");
    if t != *seen {
        *seen = t;
        reload(KvmCfg::load());
    }
    if let Ok(s) = std::fs::read_to_string(path("kvm-cmd.txt")) {
        let _ = std::fs::remove_file(path("kvm-cmd.txt"));
        s.lines().filter(|l| !l.is_empty()).for_each(|l| enqueue(KvmEvent::Line(l.to_owned())));
    }
    apply(false);
}

/// Every 4 ms while the Mac has the input: send accumulated motion. Every 100 ms then: heartbeat, lease and desktop
/// checks. Idle: a ping every 5 s; no reply for 12 s = dead link.
pub(super) fn flusher() {
    let (mut hb, mut ping, mut poll, mut rehook, mut last) = (Instant::now(), Instant::now(), Instant::now(), Instant::now(), Instant::now());
    let mut seen = mtime("kvm.json");
    let (mut fast, mut desk) = (false, true);
    loop {
        let remote = REMOTE.load(SeqCst);
        if remote != fast {
            fast = remote;
            crate::priority::set_remote(fast);
            crate::priority::set_thread_above_normal(fast);
        }
        std::thread::sleep(Duration::from_millis(if remote { POLL_MS.load(SeqCst).clamp(2, 4) } else { 50 }));
        {
            let mut a = ACC.lock().unwrap();
            if remote { flush_motion(&mut a) } else { *a = (0.0, 0.0) }
        }
        if last.elapsed() > Duration::from_secs(5) {
            klog(&format!("flusher stalled {} ms", last.elapsed().as_millis()));
            // woke from sleep: the link and hooks may be stale
            reconnect("woke from sleep");
            post_hook(WM_REHOOK, 0);
        }
        last = Instant::now();
        if poll.elapsed() >= Duration::from_secs(1) {
            poll = Instant::now();
            poll_files(&mut seen);
            bench_flush();
            cursor_bench();
            let d = on_default_desktop();
            if d && !desk {
                // unlocked: same as after sleep
                reconnect("unlocked");
                post_hook(WM_REHOOK, 0);
            }
            desk = d;
            // The display link moved to another Mac or ended: the keyboard and mouse follow it.
            if CONNECTED.load(SeqCst) && !DECK.load(SeqCst) {
                let peer = STREAM.lock().unwrap().as_ref().and_then(|s| s.peer_addr().ok()).map(|a| a.ip());
                if peer.is_some() && peer != linked_mac() {
                    reconnect("the screens are linked to another Mac now, or to none");
                }
            }
        }
        if DECK_WAIT.load(SeqCst) && now_ms().saturating_sub(LAST_RX.load(SeqCst)) > 6000 {
            // no answer (busy with another computer)
            DECK_WAIT.store(false, SeqCst);
            DECK.store(false, SeqCst);
            reconnect("deck didn't answer in 6 s");
        }
        if !enabled() || !CONNECTED.load(SeqCst) {
            continue;
        }
        let since_rx = now_ms().saturating_sub(LAST_RX.load(SeqCst));
        if !remote {
            if ping.elapsed() >= Duration::from_secs(5) {
                ping = Instant::now();
                enqueue(KvmEvent::Line("h".into()));
                if since_rx > 12000 {
                    reconnect("no reply for 12 s");
                }
            }
            continue;
        }
        if hb.elapsed() < Duration::from_millis(100) {
            continue;
        }
        hb = Instant::now();
        enqueue(KvmEvent::Line("h".into()));
        if rehook.elapsed() >= Duration::from_secs(2) {
            rehook = Instant::now();
            post_hook(WM_REHOOK, 0); // stay ahead of hooks other programs add later
        }
        if since_rx > 3000 || !on_default_desktop() {
            klog(if since_rx > 3000 { "leave: no reply for 3 s" } else { "leave: not on the default desktop" });
            post_hook(WM_LEAVE, 1);
        }
    }
}

// ---------------------------------------------------------------- clipboard

