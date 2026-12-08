use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::*;

static ACTIVE_VIEWERS: AtomicUsize = AtomicUsize::new(0);
static REMOTE_ACTIVE: AtomicBool = AtomicBool::new(false);
static IS_ACTIVE: AtomicBool = AtomicBool::new(false);
static TIMER_1MS: AtomicBool = AtomicBool::new(false);
static GPU_PRIORITY: AtomicI32 = AtomicI32::new(0);

pub fn set_viewer_active(flag: &Cell<bool>, on: bool) {
    if flag.replace(on) != on {
        if on {
            ACTIVE_VIEWERS.fetch_add(1, Ordering::AcqRel);
        } else {
            ACTIVE_VIEWERS.fetch_sub(1, Ordering::AcqRel);
        }
        sync();
    }
}

pub fn set_remote(on: bool) {
    if REMOTE_ACTIVE.swap(on, Ordering::AcqRel) != on {
        sync();
    }
}

pub fn gpu_priority() -> i32 {
    GPU_PRIORITY.load(Ordering::Relaxed)
}

pub fn set_thread_above_normal(on: bool) {
    let prio = if on { THREAD_PRIORITY_ABOVE_NORMAL } else { THREAD_PRIORITY_NORMAL };
    unsafe {
        _ = SetThreadPriority(GetCurrentThread(), prio);
    }
}

pub fn sync() {
    let want = ACTIVE_VIEWERS.load(Ordering::Acquire) > 0 || REMOTE_ACTIVE.load(Ordering::Acquire);
    let prev = IS_ACTIVE.swap(want, Ordering::AcqRel);
    if want == prev {
        return;
    }
    unsafe {
        let proc = GetCurrentProcess();
        if want {
            _ = SetPriorityClass(proc, HIGH_PRIORITY_CLASS);
            let s = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
                StateMask: 0,
            };
            _ = SetProcessInformation(proc, ProcessPowerThrottling, &s as *const _ as _, size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32);
            if !TIMER_1MS.swap(true, Ordering::AcqRel) {
                _ = timeBeginPeriod(1);
            }
            GPU_PRIORITY.store(1, Ordering::Release);
        } else {
            _ = SetPriorityClass(proc, BELOW_NORMAL_PRIORITY_CLASS);
            let s = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: 0,
                StateMask: 0,
            };
            _ = SetProcessInformation(proc, ProcessPowerThrottling, &s as *const _ as _, size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32);
            if TIMER_1MS.swap(false, Ordering::AcqRel) {
                _ = timeEndPeriod(1);
            }
            GPU_PRIORITY.store(0, Ordering::Release);
        }
    }
}
