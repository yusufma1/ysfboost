//! System tray icon (step 11): enable/disable Boost, open config.toml, quit.
//!
//! Runs on its own thread with a hidden message window; button/menu actions
//! are pushed through the same `Action` channel as the global hotkeys.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;
use std::thread::JoinHandle;

use anyhow::{Context, Result};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD,
    NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, IDI_APPLICATION,
    MF_SEPARATOR, MF_STRING, SW_SHOWNORMAL, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
    WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_TOOLWINDOW,
};

use crate::hotkeys::Action;

const TRAY_ICON_ID: u32 = 1;
const CALLBACK_MESSAGE: u32 = WM_APP + 1;
const CMD_TOGGLE: usize = 1;
const CMD_OPEN_CONFIG: usize = 2;
const CMD_QUIT: usize = 3;

struct TrayCtx {
    tx: Sender<Action>,
    config_path: PathBuf,
    hwnd: HWND,
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
}

// TrayCtx is stored once per process and only accessed from the tray thread
// (and the window procedure running on that same thread).
unsafe impl Send for TrayCtx {}
unsafe impl Sync for TrayCtx {}

static TRAY_CTX: OnceLock<TrayCtx> = OnceLock::new();
const CLASS_NAME: PCWSTR = w!("BoostTrayWindowClass");

fn wide_fixed<const N: usize>(s: &str) -> [u16; N] {
    let mut out = [0u16; N];
    for (i, unit) in s.encode_utf16().take(N.saturating_sub(1)).enumerate() {
        out[i] = unit;
    }
    out
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_config(ctx: &TrayCtx) {
    let path = wide_z(&ctx.config_path.to_string_lossy());
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        tracing::warn!(
            path = %ctx.config_path.display(),
            "could not open config.toml with ShellExecuteW"
        );
    }
}

fn show_menu(ctx: &TrayCtx) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE, w!("Toggle Boost (Ctrl+Alt+B)"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CONFIG, w!("Open config.toml"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quit Boost"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Required so the menu closes when clicking elsewhere.
        let _ = SetForegroundWindow(ctx.hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            ctx.hwnd,
            None,
        )
        .0 as usize;
        let _ = PostMessageW(ctx.hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match cmd {
            CMD_TOGGLE => {
                let _ = ctx.tx.send(Action::ToggleEnabled);
            }
            CMD_OPEN_CONFIG => open_config(ctx),
            CMD_QUIT => {
                let _ = ctx.tx.send(Action::Quit);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        CALLBACK_MESSAGE => {
            let event = (lparam.0 as u32) & 0xffff;
            if let Some(ctx) = TRAY_CTX.get() {
                match event {
                    WM_LBUTTONUP => {
                        let _ = ctx.tx.send(Action::ToggleEnabled);
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(ctx),
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(ctx) = TRAY_CTX.get() {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: TRAY_ICON_ID,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                let _ = DestroyIcon(ctx.icon);
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn register_class() -> Result<()> {
    unsafe {
        let hmodule = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(hmodule.0),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            anyhow::bail!("RegisterClassW(BoostTrayWindowClass) failed");
        }
    }
    Ok(())
}

fn add_icon(hwnd: HWND) -> Result<windows::Win32::UI::WindowsAndMessaging::HICON> {
    let icon = unsafe { LoadIconW(None, IDI_APPLICATION).context("LoadIconW")? };
    let tip = wide_fixed::<128>(
        "Boost - Ctrl+Alt+B over a game to attach / toggle; right-click for config and quit",
    );
    let title = wide_fixed::<64>("Boost is running");
    let info = wide_fixed::<256>(
        "Focus your game and press Ctrl+Alt+B to attach or toggle Boost. Right-click the tray icon for config and quit.",
    );
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_INFO,
        uCallbackMessage: CALLBACK_MESSAGE,
        hIcon: icon,
        szTip: tip,
        szInfo: info,
        szInfoTitle: title,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
    if !ok {
        unsafe {
            let _ = DestroyIcon(icon);
        }
        anyhow::bail!("Shell_NotifyIconW(NIM_ADD) failed");
    }
    Ok(icon)
}

fn tray_thread(tx: Sender<Action>, config_path: PathBuf, hwnd_out: Sender<isize>) {
    if let Err(e) = register_class() {
        tracing::warn!("tray unavailable: {e:?}");
        let _ = hwnd_out.send(0);
        return;
    }
    let hwnd = unsafe {
        match GetModuleHandleW(None) {
            Ok(h) => CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS_NAME,
                w!("Boost Tray"),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                HWND::default(),
                None,
                h,
                None,
            ),
            Err(e) => {
                tracing::warn!("tray window unavailable: {e:?}");
                let _ = hwnd_out.send(0);
                return;
            }
        }
    };
    let hwnd = match hwnd {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!("tray window unavailable: {e:?}");
            let _ = hwnd_out.send(0);
            return;
        }
    };
    let icon = match add_icon(hwnd) {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!("tray unavailable: {e:?}");
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd) };
            let _ = hwnd_out.send(0);
            return;
        }
    };
    if TRAY_CTX
        .set(TrayCtx {
            tx,
            config_path,
            hwnd,
            icon,
        })
        .is_err()
    {
        tracing::warn!("tray already running");
        let _ = hwnd_out.send(0);
        return;
    }
    let _ = hwnd_out.send(hwnd.0 as isize);
    tracing::info!("tray icon ready (right-click for config/quit)");

    let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    rx: Receiver<Action>,
    join: Option<JoinHandle<()>>,
}

impl TrayIcon {
    pub fn start(config_path: PathBuf) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<Action>();
        let (ready_tx, ready_rx) = mpsc::channel::<isize>();
        let join = std::thread::Builder::new()
            .name("boost-tray".into())
            .spawn(move || tray_thread(tx, config_path, ready_tx))
            .context("spawn tray thread")?;
        let raw = ready_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or(0);
        if raw == 0 {
            anyhow::bail!("tray icon could not be created");
        }
        Ok(Self {
            hwnd: HWND(raw as *mut std::ffi::c_void),
            rx,
            join: Some(join),
        })
    }

    pub fn try_recv(&self) -> Option<Action> {
        self.rx.try_recv().ok()
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}
