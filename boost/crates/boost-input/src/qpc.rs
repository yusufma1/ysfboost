use std::sync::OnceLock;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

static FREQ: OnceLock<i64> = OnceLock::new();

pub fn frequency() -> i64 {
    *FREQ.get_or_init(|| {
        let mut f = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        f.max(1)
    })
}

/// Current QPC counter value (raw ticks).
pub fn now() -> i64 {
    let mut c = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
    }
    c
}

/// Current time in milliseconds.
pub fn now_ms() -> f64 {
    ticks_to_ms(now())
}

pub fn ticks_to_ms(ticks: i64) -> f64 {
    ticks as f64 * 1000.0 / frequency() as f64
}

pub fn ms_to_ticks(ms: f64) -> i64 {
    (ms * frequency() as f64 / 1000.0) as i64
}
