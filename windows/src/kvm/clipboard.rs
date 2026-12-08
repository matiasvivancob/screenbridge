use super::*;
pub(super) const CF_DIB: u32 = 8;
pub(super) const CF_UNICODETEXT: u32 = 13;
pub(super) const CF_HDROP: u32 = 15;

pub(super) fn png_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("PNG")) }
}

/// Runs `f` with the clipboard open, retrying while another program holds it.
pub(super) fn with_clipboard<T>(hwnd: HWND, f: impl FnOnce() -> T) -> Option<T> {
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

pub(super) fn get_bytes(fmt: u32) -> Option<Vec<u8>> {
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

pub(super) fn set_bytes(fmt: u32, data: &[u8]) {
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

pub(super) fn get_text() -> Option<String> {
    let b = get_bytes(CF_UNICODETEXT)?;
    let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    Some(String::from_utf16_lossy(&w))
}

/// Copied files (Explorer) -> "KVMFILES" container: name\n len\n bytes per file. None if too big.
pub(super) fn get_files() -> Option<Vec<u8>> {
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
pub(super) fn dib_to_png(d: &[u8]) -> Option<Vec<u8>> {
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
pub(super) fn png_to_dib(data: &[u8]) -> Option<Vec<u8>> {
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

pub(super) fn send_clip(b: Vec<u8>) {
    if !b.is_empty() && b.len() <= CLIP_MAX {
        enqueue(KvmEvent::Line(format!("t {}", STANDARD.encode(b))));
    }
}

pub(super) struct Clip {
    /// Last text we set or sent, so it isn't echoed back.
    last: String,
}

pub(super) static CLIP: Mutex<Clip> = Mutex::new(Clip { last: String::new() });

/// This PC's clipboard changed: send it, unless we set it ourselves.
pub(super) fn on_clipboard_update(hwnd: HWND) {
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
pub(super) fn set_from_mac(hwnd: HWND, d: Vec<u8>) {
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
pub(super) fn unpack_files(d: &[u8]) -> Option<Vec<PathBuf>> {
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

pub(super) fn clip_thread() {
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
