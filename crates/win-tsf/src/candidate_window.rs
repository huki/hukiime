#![cfg(windows)]

use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, EndPaint, GetStockObject, PAINTSTRUCT, SetBkMode,
            TextOutW, WHITE_BRUSH, TRANSPARENT,
            CreateFontW, SelectObject, DeleteObject, HBRUSH, HGDIOBJ,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::GetCursorPos,
            WindowsAndMessaging::*,
        },
    },
};

const CLASS_NAME: &[u16] = &[
    b'H' as u16, b'u' as u16, b'k' as u16, b'i' as u16, b'i' as u16,
    b'm' as u16, b'e' as u16, b'C' as u16, b'a' as u16, b'n' as u16,
    b'd' as u16, b'W' as u16, b'i' as u16, b'n' as u16, 0u16,
];

const ITEM_HEIGHT: i32 = 26;
const PADDING_X: i32 = 10;
const PADDING_Y: i32 = 6;
const MIN_WIDTH: i32 = 140;

// Thread-local paint state (TSF runs on UI thread).
std::thread_local! {
    static PAINT_DATA: std::cell::RefCell<PaintData> = std::cell::RefCell::new(PaintData::default());
}

#[derive(Default)]
struct PaintData {
    candidates: Vec<String>,
    selkeys: Vec<char>,
}

pub fn create_candidate_window() -> isize {
    unsafe {
        let hinstance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return 0,
        };

        let hbr_white = HBRUSH(GetStockObject(WHITE_BRUSH).unwrap_or(HGDIOBJ(0)).0);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hbrBackground: hbr_white,
            lpszClassName: PCWSTR(CLASS_NAME.as_ptr()),
            style: CS_DROPSHADOW,
            ..Default::default()
        };
        // Ignore error if class already registered.
        let _ = RegisterClassExW(&wc);

        match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            PCWSTR(CLASS_NAME.as_ptr()),
            PCWSTR::null(),
            WS_POPUP | WS_BORDER,
            0, 0, MIN_WIDTH, ITEM_HEIGHT,
            None, None, hinstance, None,
        ) {
            Ok(hwnd) => hwnd.0,
            Err(_) => 0,
        }
    }
}

pub fn show_candidates(raw_hwnd: isize, candidates: &[String], selkeys: &[char]) {
    if raw_hwnd == 0 || candidates.is_empty() {
        return;
    }
    let hwnd = HWND(raw_hwnd);

    PAINT_DATA.with(|cell| {
        let mut data = cell.borrow_mut();
        data.candidates = candidates.to_vec();
        data.selkeys = selkeys.to_vec();
    });

    let count = candidates.len() as i32;
    let height = ITEM_HEIGHT * count + PADDING_Y * 2;

    // Measure widest candidate text roughly (2 chars for selkey + ". " + text).
    let max_chars = candidates
        .iter()
        .map(|s| s.chars().count() + 4)
        .max()
        .unwrap_or(0) as i32;
    let width = (max_chars * 14 + PADDING_X * 2).max(MIN_WIDTH);

    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        let _ = GetCursorPos(&mut pt);

        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            pt.x,
            pt.y + 24,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = InvalidateRect(hwnd, None, true);
    }
}

pub fn hide_candidate_window(raw_hwnd: isize) {
    if raw_hwnd == 0 { return; }
    unsafe { let _ = ShowWindow(HWND(raw_hwnd), SW_HIDE); }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);

            // Create a font for display.
            let hfont = CreateFontW(
                18, 0, 0, 0, 400, 0, 0, 0,
                136, // CHINESEBIG5_CHARSET
                0, 0, 0, 0,
                PCWSTR::null(),
            );
            let old_font = if hfont.is_invalid() {
                None
            } else {
                Some(SelectObject(hdc, hfont))
            };

            SetBkMode(hdc, TRANSPARENT);

            PAINT_DATA.with(|cell| {
                let data = cell.borrow();
                for (i, text) in data.candidates.iter().enumerate() {
                    let prefix = if i < data.selkeys.len() {
                        format!("{}. ", data.selkeys[i])
                    } else {
                        format!("{}. ", i + 1)
                    };
                    let line = format!("{prefix}{text}");
                    let wide: Vec<u16> = line.encode_utf16().collect();
                    let y = PADDING_Y + i as i32 * ITEM_HEIGHT;
                    let _ = TextOutW(hdc, PADDING_X, y, &wide);
                }
            });

            if let Some(old) = old_font {
                SelectObject(hdc, old);
            }
            if !hfont.is_invalid() {
                let _ = DeleteObject(hfont);
            }

            EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
