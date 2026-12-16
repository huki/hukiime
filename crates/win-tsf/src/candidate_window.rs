#![cfg(windows)]

use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, CreateFontW, DeleteObject, EndPaint, GetStockObject,
            FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION,
            FONT_QUALITY, HBRUSH, HGDIOBJ, InvalidateRect, PAINTSTRUCT,
            SelectObject, SetBkMode, TextOutW, TRANSPARENT, WHITE_BRUSH,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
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

std::thread_local! {
    static PAINT_DATA: std::cell::RefCell<PaintData> = std::cell::RefCell::new(PaintData::default());
}

#[derive(Default)]
struct PaintData {
    candidates: Vec<String>,
    labels: Vec<String>,
}

pub fn create_candidate_window() -> usize {
    unsafe {
        let hinstance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return 0,
        };

        let hbr = HBRUSH(GetStockObject(WHITE_BRUSH).0);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: HINSTANCE(hinstance.0),
            hbrBackground: hbr,
            lpszClassName: PCWSTR(CLASS_NAME.as_ptr()),
            style: CS_DROPSHADOW,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            PCWSTR(CLASS_NAME.as_ptr()),
            PCWSTR::null(),
            WS_POPUP | WS_BORDER,
            0, 0, MIN_WIDTH, ITEM_HEIGHT,
            None, None, Some(HINSTANCE(hinstance.0)), None,
        ) {
            Ok(hwnd) => hwnd.0 as usize,
            Err(_) => 0,
        }
    }
}

pub fn show_candidates(raw_hwnd: usize, candidates: &[String], labels: &[String]) {
    if raw_hwnd == 0 || candidates.is_empty() {
        return;
    }
    let hwnd = HWND(raw_hwnd as *mut std::ffi::c_void);

    PAINT_DATA.with(|cell| {
        let mut data = cell.borrow_mut();
        data.candidates = candidates.to_vec();
        data.labels = labels.to_vec();
    });

    let count = candidates.len() as i32;
    let height = ITEM_HEIGHT * count + PADDING_Y * 2;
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
            hwnd, Some(HWND_TOPMOST),
            pt.x, pt.y + 24,
            width, height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

pub fn hide_candidate_window(raw_hwnd: usize) {
    if raw_hwnd == 0 { return; }
    unsafe { let _ = ShowWindow(HWND(raw_hwnd as *mut std::ffi::c_void), SW_HIDE); }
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

            let hfont = CreateFontW(
                18, 0, 0, 0, 400, 0, 0, 0,
                FONT_CHARSET(137), // CHINESEBIG5_CHARSET
                FONT_OUTPUT_PRECISION(0),
                FONT_CLIP_PRECISION(0),
                FONT_QUALITY(0),
                0u32,
                PCWSTR::null(),
            );
            let old_obj = if !hfont.is_invalid() {
                Some((SelectObject(hdc, HGDIOBJ(hfont.0)), hfont))
            } else {
                None
            };

            SetBkMode(hdc, TRANSPARENT);

            PAINT_DATA.with(|cell| {
                let data = cell.borrow();
                for (i, text) in data.candidates.iter().enumerate() {
                    let prefix = if i < data.labels.len() {
                        format!("{}. ", data.labels[i])
                    } else {
                        format!("{}. ", i + 1)
                    };
                    let line = format!("{prefix}{text}");
                    let wide: Vec<u16> = line.encode_utf16().collect();
                    let y = PADDING_Y + i as i32 * ITEM_HEIGHT;
                    let _ = TextOutW(hdc, PADDING_X, y, &wide);
                }
            });

            if let Some((old, font)) = old_obj {
                SelectObject(hdc, old);
                let _ = DeleteObject(HGDIOBJ(font.0));
            }

            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
