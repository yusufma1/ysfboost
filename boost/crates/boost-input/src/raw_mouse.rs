//! Raw mouse input captured with `RIDEV_INPUTSINK` so deltas arrive even while
//! the game has focus. Samples are stored in a fixed lock-free seqlock ring
//! tagged with QPC timestamps; `cum_at` interpolates between samples.

use std::mem::size_of;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostThreadMessageW,
    RegisterClassW, TranslateMessage, HWND_MESSAGE, MSG, WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT,
    WM_QUIT, WNDCLASSW,
};

use crate::qpc;
use crate::thread;

const RING: usize = 256;

struct Slot {
    seq: AtomicU64,
    qpc: AtomicI64,
    cum_x: AtomicI64,
    cum_y: AtomicI64,
}

impl Slot {
    fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            qpc: AtomicI64::new(0),
            cum_x: AtomicI64::new(0),
            cum_y: AtomicI64::new(0),
        }
    }

    fn read(&self) -> Option<(i64, i64, i64)> {
        for _ in 0..8 {
            let s0 = self.seq.load(Ordering::Acquire);
            // seq == 0: never written; odd: writer in progress.
            if s0 == 0 || s0 & 1 != 0 {
                continue;
            }
            let q = self.qpc.load(Ordering::Relaxed);
            let x = self.cum_x.load(Ordering::Relaxed);
            let y = self.cum_y.load(Ordering::Relaxed);
            if self.seq.load(Ordering::Acquire) == s0 {
                return Some((q, x, y));
            }
        }
        None
    }
}

pub struct InputState {
    slots: Box<[Slot]>,
    head: AtomicU64,
    cum_x: AtomicI64,
    cum_y: AtomicI64,
    last_qpc: AtomicI64,
    last_x: AtomicI64,
    last_y: AtomicI64,
    count: AtomicU64,
}

impl InputState {
    pub fn new() -> Self {
        let slots: Vec<Slot> = (0..RING).map(|_| Slot::new()).collect();
        Self {
            slots: slots.into_boxed_slice(),
            head: AtomicU64::new(0),
            cum_x: AtomicI64::new(0),
            cum_y: AtomicI64::new(0),
            last_qpc: AtomicI64::new(0),
            last_x: AtomicI64::new(0),
            last_y: AtomicI64::new(0),
            count: AtomicU64::new(0),
        }
    }

    /// Append a mouse delta (raw counts) at QPC tick `t`.
    pub fn push_delta(&self, t: i64, dx: i64, dy: i64) {
        let x = self.cum_x.fetch_add(dx, Ordering::Relaxed) + dx;
        let y = self.cum_y.fetch_add(dy, Ordering::Relaxed) + dy;
        self.last_qpc.store(t, Ordering::Relaxed);
        self.last_x.store(x, Ordering::Relaxed);
        self.last_y.store(y, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);

        let idx = self.head.fetch_add(1, Ordering::Relaxed) as usize % RING;
        let slot = &self.slots[idx];
        let s = slot.seq.load(Ordering::Relaxed);
        slot.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        slot.qpc.store(t, Ordering::Relaxed);
        slot.cum_x.store(x, Ordering::Relaxed);
        slot.cum_y.store(y, Ordering::Relaxed);
        slot.seq.store(s.wrapping_add(2), Ordering::Release);
    }

    pub fn total(&self) -> (i64, i64) {
        (
            self.cum_x.load(Ordering::Relaxed),
            self.cum_y.load(Ordering::Relaxed),
        )
    }

    pub fn delta_count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    /// Latest sample `(qpc, cum_x, cum_y)`.
    pub fn latest(&self) -> (i64, i64, i64) {
        let q = self.last_qpc.load(Ordering::Relaxed);
        if q != 0 {
            return (
                q,
                self.last_x.load(Ordering::Relaxed),
                self.last_y.load(Ordering::Relaxed),
            );
        }
        let (x, y) = self.total();
        (qpc::now(), x, y)
    }

    /// Interpolated cumulative counts at QPC tick `t`. No heap allocation.
    pub fn cum_at(&self, t: i64) -> (i64, i64) {
        // Gather consistent snapshots into a stack array.
        let mut entries = [(0i64, 0i64, 0i64); RING];
        let mut n = 0usize;
        for slot in self.slots.iter() {
            if let Some((q, x, y)) = slot.read() {
                entries[n] = (q, x, y);
                n += 1;
            }
        }
        if n == 0 {
            return (0, 0);
        }
        // Insertion sort by timestamp (almost sorted in practice).
        for i in 1..n {
            let key = entries[i];
            let mut j = i;
            while j > 0 && entries[j - 1].0 > key.0 {
                entries[j] = entries[j - 1];
                j -= 1;
            }
            entries[j] = key;
        }
        if t < entries[0].0 {
            // Before the first retained sample the cumulative count is zero,
            // unless the ring has already wrapped (then clamp to the oldest).
            if self.count.load(Ordering::Relaxed) > RING as u64 {
                return (entries[0].1, entries[0].2);
            }
            return (0, 0);
        }
        if t == entries[0].0 {
            return (entries[0].1, entries[0].2);
        }
        for i in 1..n {
            let (t0, x0, y0) = entries[i - 1];
            let (t1, x1, y1) = entries[i];
            if t <= t1 {
                if t1 == t0 {
                    return (x1, y1);
                }
                let f = (t - t0) as f64 / (t1 - t0) as f64;
                let x = x0 as f64 + (x1 - x0) as f64 * f;
                let y = y0 as f64 + (y1 - y0) as f64 * f;
                return (x.round() as i64, y.round() as i64);
            }
        }
        let (_, x, y) = entries[n - 1];
        (x, y)
    }
}

impl Default for InputState {
    fn default() -> Self {
        Self::new()
    }
}

static GLOBAL_STATE: OnceLock<Arc<InputState>> = OnceLock::new();
static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

const CLASS_NAME: PCWSTR = windows::core::w!("BoostRawInputWindowClass");

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_INPUT {
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let got = GetRawInputData(
            HRAWINPUT(lparam.0 as *mut core::ffi::c_void),
            RID_INPUT,
            Some(&mut raw as *mut _ as *mut core::ffi::c_void),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        if got != u32::MAX && got > 0 && raw.header.dwType == RIM_TYPEMOUSE.0 {
            let m = raw.data.mouse;
            // Only relative mouse deltas make sense for camera accumulation.
            if m.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 == 0 {
                let dx = m.lLastX as i64;
                let dy = m.lLastY as i64;
                if dx != 0 || dy != 0 {
                    if let Some(state) = GLOBAL_STATE.get() {
                        state.push_delta(qpc::now(), dx, dy);
                    }
                }
            }
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn register_class() -> bool {
    if CLASS_REGISTERED.get().is_some() {
        return true;
    }
    unsafe {
        let hinstance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return false,
        };
        let wc = WNDCLASSW {
            style: windows::Win32::UI::WindowsAndMessaging::WNDCLASS_STYLES(0),
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: windows::Win32::Foundation::HINSTANCE(hinstance.0),
            hIcon: windows::Win32::UI::WindowsAndMessaging::HICON(std::ptr::null_mut()),
            hCursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR(std::ptr::null_mut()),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(std::ptr::null_mut()),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: CLASS_NAME,
        };
        if RegisterClassW(&wc) == 0 {
            return false;
        }
    }
    let _ = CLASS_REGISTERED.set(());
    true
}

fn input_thread(state: Arc<InputState>, ready_tx: std::sync::mpsc::Sender<u32>) {
    let _ = GLOBAL_STATE.set(state);
    thread::begin_1ms_timer();
    let _mmcss = thread::enter_mmcss();
    thread::set_time_critical();

    if !register_class() {
        tracing::error!("boost-input: RegisterClassW failed");
        let _ = ready_tx.send(0);
        return;
    }

    unsafe {
        let hinstance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return,
        };
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            windows::core::w!("Boost Raw Input"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            hinstance,
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                tracing::error!("boost-input: CreateWindowExW failed: {e:?}");
                let _ = ready_tx.send(0);
                return;
            }
        };

        let device = RAWINPUTDEVICE {
            usUsagePage: 0x01, // Generic Desktop Controls
            usUsage: 0x02,     // Mouse
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
        if let Err(e) = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) {
            tracing::error!("boost-input: RegisterRawInputDevices failed: {e:?}");
            let _ = ready_tx.send(0);
            return;
        }
        // Send this thread's id so Drop can post WM_QUIT.
        let _ = ready_tx.send(GetCurrentThreadId());

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    tracing::info!("boost-input: input thread exiting");
}

/// Owns the raw input thread and its shared ring.
pub struct RawMouse {
    state: Arc<InputState>,
    thread_id: Option<u32>,
    join: Option<JoinHandle<()>>,
}

impl RawMouse {
    pub fn start() -> Self {
        let state = Arc::new(InputState::new());
        let (tx, rx) = std::sync::mpsc::channel::<u32>();
        let s2 = state.clone();
        let join = std::thread::Builder::new()
            .name("boost-input".into())
            .spawn(move || input_thread(s2, tx));
        let thread_id = match join {
            Ok(join) => {
                let id = rx.recv_timeout(std::time::Duration::from_secs(2)).ok();
                Self {
                    state,
                    thread_id: id.filter(|&v| v != 0),
                    join: Some(join),
                }
            }
            Err(e) => {
                tracing::error!("boost-input: failed to spawn thread: {e:?}");
                Self {
                    state,
                    thread_id: None,
                    join: None,
                }
            }
        };
        thread_id
    }

    pub fn state(&self) -> Arc<InputState> {
        self.state.clone()
    }
}

impl Drop for RawMouse {
    fn drop(&mut self) {
        if let Some(id) = self.thread_id.take() {
            unsafe {
                let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolation_between_samples() {
        let st = InputState::new();
        st.push_delta(1000, 10, 5);
        st.push_delta(2000, 10, 5);
        assert_eq!(st.cum_at(500), (0, 0));
        assert_eq!(st.cum_at(1000), (10, 5));
        assert_eq!(st.cum_at(1500), (15, 8));
        assert_eq!(st.cum_at(2000), (20, 10));
        assert_eq!(st.cum_at(5000), (20, 10));
        assert_eq!(st.total(), (20, 10));
    }
}
