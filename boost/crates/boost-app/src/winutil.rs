//! Small Win32 helpers shared by the app: target window discovery, process
//! names for per-game profiles, window rect save/restore, refresh rate, VRAM.

use std::path::Path;

use boost_gfx::Gfx;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter3, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
};
use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextLengthW, GetWindowTextW, IsWindow, IsWindowVisible,
};

fn window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let got = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

struct EnumCtx {
    title: String,
    found: Option<HWND>,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumCtx);
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let title = window_title(hwnd);
    if title.to_lowercase().contains(&ctx.title.to_lowercase()) {
        ctx.found = Some(hwnd);
        return BOOL(0);
    }
    BOOL(1)
}

/// Find the first visible top-level window whose title contains `needle`
/// (case-insensitive).
pub fn find_window_by_title(needle: &str) -> Option<HWND> {
    if needle.trim().is_empty() {
        return None;
    }
    let mut ctx = EnumCtx {
        title: needle.to_string(),
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut EnumCtx as isize));
    }
    ctx.found
}

/// Process executable basename (e.g. `game.exe`) for a window's owning process.
pub fn process_name_for_window(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(process);
        if !ok || size == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        Path::new(&full)
            .file_name()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
    }
}

pub fn window_title_of(hwnd: HWND) -> String {
    window_title(hwnd)
}

pub fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rect).ok()?;
    }
    Some(rect)
}

/// Move/resize a window without changing Z order or activating it.
pub fn set_window_rect(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            x,
            y,
            w.max(64),
            h.max(64),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .is_ok()
    }
}

pub fn is_window(hwnd: HWND) -> bool {
    unsafe { IsWindow(hwnd).as_bool() }
}

pub fn window_exists_and_visible(hwnd: HWND) -> bool {
    unsafe { IsWindow(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() }
}

/// Current primary display refresh rate in Hz (fallback 60).
pub fn display_refresh_hz() -> f32 {
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok = unsafe {
        EnumDisplaySettingsW(
            PCWSTR::null(),
            ENUM_CURRENT_SETTINGS,
            &mut dm as *mut DEVMODEW,
        )
        .as_bool()
    };
    if ok && dm.dmDisplayFrequency > 1 {
        dm.dmDisplayFrequency as f32
    } else {
        60.0
    }
}

/// Current local VRAM usage of the Boost process in MB.
pub fn vram_used_mb(gfx: &Gfx) -> u32 {
    let Ok(adapter3) = gfx.adapter.cast::<IDXGIAdapter3>() else {
        return (gfx.dedicated_video_memory / (1024 * 1024)) as u32;
    };
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    if unsafe {
        adapter3
            .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
            .is_ok()
    } {
        (info.CurrentUsage / (1024 * 1024)) as u32
    } else {
        (gfx.dedicated_video_memory / (1024 * 1024)) as u32
    }
}
