use windows::Win32::UI::WindowsAndMessaging::{GetCursorInfo, CURSORINFO, CURSOR_SHOWING};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorState {
    pub x: i32,
    pub y: i32,
    pub showing: bool,
}

/// Real hardware cursor position and visibility from `GetCursorInfo`.
pub fn cursor_state() -> Option<CursorState> {
    let mut info = CURSORINFO {
        cbSize: std::mem::size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetCursorInfo(&mut info).ok()?;
    }
    Some(CursorState {
        x: info.ptScreenPos.x,
        y: info.ptScreenPos.y,
        showing: info.flags.0 & CURSOR_SHOWING.0 != 0,
    })
}
