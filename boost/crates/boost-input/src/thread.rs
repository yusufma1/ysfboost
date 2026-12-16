//! Thread priority, MMCSS and waitable-timer helpers.

use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use windows::core::w;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, CreateWaitableTimerExW, GetCurrentThread, SetThreadPriority,
    SetWaitableTimer, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE,
    THREAD_PRIORITY_TIME_CRITICAL, TIMER_ALL_ACCESS,
};

use crate::qpc;

static TIMER_STARTED: AtomicBool = AtomicBool::new(false);

/// Raise the system timer resolution to 1 ms (once).
pub fn begin_1ms_timer() {
    if !TIMER_STARTED.swap(true, Ordering::SeqCst) {
        unsafe {
            timeBeginPeriod(1);
        }
    }
}

/// Put the current thread in the MMCSS "Games" task. Keep the returned token
/// alive for as long as the thread runs.
pub struct MmcssHandle {
    handle: HANDLE,
}

unsafe impl Send for MmcssHandle {}

pub fn enter_mmcss() -> Option<MmcssHandle> {
    let mut task_index = 0u32;
    unsafe {
        AvSetMmThreadCharacteristicsW(w!("Games"), &mut task_index)
            .ok()
            .map(|handle| MmcssHandle { handle })
    }
}

impl Drop for MmcssHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Threading::AvRevertMmThreadCharacteristics(self.handle);
        }
    }
}

pub fn set_time_critical() -> bool {
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL).is_ok() }
}

/// High-resolution waitable timer used to sleep until an absolute QPC tick.
pub struct HighResTimer {
    handle: HANDLE,
}

unsafe impl Send for HighResTimer {}

impl HighResTimer {
    pub fn new() -> Result<Self> {
        // Fall back to a regular waitable timer if the high-resolution flag is
        // rejected (pre-Win10 1803).
        let handle = unsafe {
            CreateWaitableTimerExW(
                None,
                w!("BoostHighResTimer"),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .or_else(|_| {
                CreateWaitableTimerExW(None, w!("BoostHighResTimer"), 0, TIMER_ALL_ACCESS.0)
            })
            .context("CreateWaitableTimerExW")?
        };
        Ok(Self { handle })
    }

    /// Sleep until `target_qpc` (busy-waits the last ~0.2 ms for precision).
    pub fn sleep_until_qpc(&self, target_qpc: i64) {
        let now = qpc::now();
        let remaining = target_qpc - now;
        if remaining <= 0 {
            return;
        }
        let remaining_ms = qpc::ticks_to_ms(remaining);
        if remaining_ms > 0.25 {
            let sleep_ms = remaining_ms - 0.2;
            let due = -(sleep_ms * 10_000.0) as i64; // relative, 100ns units
            unsafe {
                if SetWaitableTimer(self.handle, &due, 0, None, None, false).is_ok() {
                    WaitForSingleObject(self.handle, INFINITE);
                }
            }
        }
        while qpc::now() < target_qpc {
            std::hint::spin_loop();
        }
    }
}

impl Drop for HighResTimer {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}
