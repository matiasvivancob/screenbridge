use super::*;
pub(super) static CAPTURING: AtomicBool = AtomicBool::new(false);
pub(super) static PROFILE_SAMPLES: Mutex<Vec<(Instant, f64)>> = Mutex::new(Vec::new());
pub(super) static PROFILE_DEVICES: Mutex<Vec<(isize, u32)>> = Mutex::new(Vec::new());

pub(super) fn percentiles(v: &mut [f64]) -> (f64, f64) {
    v.sort_by(f64::total_cmp);
    if v.is_empty() { (0.0, 0.0) } else { (v[(v.len()-1)/2], v[v.len()-1]) }
}

/// Standalone capture: no KVM connection, cursor capture, or registry writes.
/// 1 ms timer resolution. Windows 11 ignores `timeBeginPeriod` for processes whose
/// windows are hidden or minimized unless they opt out of timer coalescing.
pub(super) fn precise_timers() {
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
    crate::priority::set_remote(true); // else 1 ms sleeps round up to the 15.6 ms tick and pace the pump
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
pub(super) struct MouseTiming {
    enabled: bool,
    hooks: usize,
    pending: Vec<Instant>,
    latencies: Vec<f64>,
    gaps: Vec<f64>,
    last_send: Option<Instant>,
    bytes: usize,
    start: Option<Instant>,
}
pub(super) static MOUSE_TIMING: Mutex<MouseTiming> = Mutex::new(MouseTiming { enabled: false, hooks: 0, pending: Vec::new(), latencies: Vec::new(), gaps: Vec::new(), last_send: None, bytes: 0, start: None });
pub(super) fn bench_hook() {
    let mut b = MOUSE_TIMING.lock().unwrap();
    if b.enabled {
        b.hooks += 1;
        if b.pending.len() < 100_000 { b.pending.push(Instant::now()); }
    }
}
pub(super) fn bench_send(bytes: usize, motion: bool) {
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
pub(super) fn bench_flush() {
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
