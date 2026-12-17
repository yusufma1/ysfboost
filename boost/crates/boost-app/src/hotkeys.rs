//! Global hotkeys via `RegisterHotKey` (step 11).
//!
//! The hotkeys are registered on a dedicated thread with a message-only loop;
//! `WM_HOTKEY` messages arrive even while a game has focus. Actions are pushed
//! into an `mpsc` channel polled by the render loop (no per-frame allocation).

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostThreadMessageW, TranslateMessage, MSG, WM_HOTKEY, WM_QUIT,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ToggleBoost,
    /// Toggle processing on/off without changing the capture target (tray).
    ToggleEnabled,
    CycleMultiplier,
    CyclePreset,
    ToggleWarp,
    CycleDebug,
    ToggleStats,
    ToggleTurbo,
    Quit,
}

const HOTKEYS: [(i32, u32, Action); 8] = [
    (1, b'B' as u32, Action::ToggleBoost),
    (2, b'F' as u32, Action::CycleMultiplier),
    (3, b'U' as u32, Action::CyclePreset),
    (4, b'L' as u32, Action::ToggleWarp),
    (5, b'D' as u32, Action::CycleDebug),
    (6, b'S' as u32, Action::ToggleStats),
    (7, b'T' as u32, Action::ToggleTurbo),
    (8, b'Q' as u32, Action::Quit),
];

pub struct Hotkeys {
    rx: Receiver<Action>,
    thread_id: Option<u32>,
    join: Option<JoinHandle<()>>,
}

impl Hotkeys {
    /// Register all global hotkeys. Fails only if the thread cannot start.
    pub fn register() -> Result<Self> {
        let (tx, rx) = mpsc::channel::<Action>();
        let (ready_tx, ready_rx) = mpsc::channel::<u32>();
        let join = std::thread::Builder::new()
            .name("boost-hotkeys".into())
            .spawn(move || hotkey_thread(tx, ready_tx))
            .context("spawn hotkey thread")?;
        let thread_id = ready_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .ok()
            .filter(|&id| id != 0);
        Ok(Self {
            rx,
            thread_id,
            join: Some(join),
        })
    }

    /// Non-blocking poll: returns one pending action, if any.
    pub fn try_recv(&self) -> Option<Action> {
        self.rx.try_recv().ok()
    }

    /// Build an inert handle from an existing receiver (used when global
    /// hotkeys could not be registered).
    pub fn from_receiver(rx: Receiver<Action>) -> Self {
        Self {
            rx,
            thread_id: None,
            join: None,
        }
    }
}

impl Drop for Hotkeys {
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

fn hotkey_thread(tx: Sender<Action>, ready_tx: Sender<u32>) {
    let mods = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0);
    let mut registered = 0usize;
    for &(id, vk, _) in HOTKEYS.iter() {
        match unsafe { RegisterHotKey(None, id, mods, vk) } {
            Ok(()) => registered += 1,
            Err(e) => tracing::warn!(id, vk, "RegisterHotKey failed: {e:?}"),
        }
    }
    if registered == 0 {
        let _ = ready_tx.send(0);
        tracing::error!("no global hotkeys could be registered");
        return;
    }
    let _ = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    let _ = ready_tx.send(tid);
    tracing::info!(
        count = registered,
        "global hotkeys registered (Ctrl+Alt+B/F/U/L/D/S/T/Q)"
    );

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        if msg.message == WM_HOTKEY {
            let id = msg.wParam.0 as i32;
            if let Some(&(_, _, action)) = HOTKEYS.iter().find(|(hid, _, _)| *hid == id) {
                let _ = tx.send(action);
            }
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    for &(id, _, _) in HOTKEYS.iter() {
        unsafe {
            let _ = UnregisterHotKey(None, id);
        }
    }
    tracing::info!("hotkey thread exiting");
}
