//! The colored lines and the tooltip of a sentence analysis.
//!
//! The window region holds only the lines. Clicks pass through both windows.
//! Screen capture never sees them.

use crate::geom::{PhysPoint, PhysRect};
use anyhow::{Context, Result};
use chibipop::analysis::roles::{Group, Mark, Role};
use std::cell::RefCell;
use std::mem::size_of;
use std::panic::catch_unwind;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TIP_WIDTH: isize = 480;
const TIP_OFFSET: i32 = 20;
/// The size that every version of the common controls accepts.
const TOOL_SIZE: u32 = std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32;

thread_local! {
    /// The lines in window coordinates.
    static LINES: RefCell<Vec<(PhysRect, COLORREF)>> = const { RefCell::new(Vec::new()) };
}

fn color(group: Group) -> COLORREF {
    let (r, g, b) = match group {
        Group::Noun => (0x4F, 0x9D, 0xFF),
        Group::Verb => (0xFF, 0x6B, 0x6B),
        Group::Adjective => (0x3C, 0xC4, 0x7C),
        Group::Adverb => (0xB9, 0x7C, 0xFF),
        Group::Particle => (0xFF, 0xB0, 0x20),
        Group::Auxiliary => (0xFF, 0x7E, 0xC8),
        Group::Other => (0x9A, 0xA0, 0xA6),
    };
    COLORREF(r | g << 8 | b << 16)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        let _ = catch_unwind(|| {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: The system sends `WM_PAINT` with a live `hwnd`.
            // Each brush is deleted in the pass that creates it.
            unsafe {
                let hdc = BeginPaint(hwnd, &mut ps);
                LINES.with_borrow(|lines| {
                    for (r, color) in lines {
                        let brush = CreateSolidBrush(*color);
                        let rect = RECT { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h };
                        FillRect(hdc, &rect, brush);
                        let _ = DeleteObject(brush.into());
                    }
                });
                let _ = EndPaint(hwnd, &ps);
            }
        });
        return LRESULT(0);
    }
    // SAFETY: The arguments come unchanged from the system.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Shows one analysis until the user dismisses it.
pub struct AnalysisOverlay {
    lines: HWND,
    tip: HWND,
    roles: Vec<Role>,
    marks: Vec<Mark>,
    hovered: Option<usize>,
}

impl AnalysisOverlay {
    pub fn show(roles: Vec<Role>, marks: Vec<Mark>) -> Result<AnalysisOverlay> {
        let bounds = marks.iter().map(|m| m.underline).reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            PhysRect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
        }).context("the text has no words")?;
        LINES.set(marks.iter().map(|m| {
            let r = m.underline;
            (PhysRect { x: r.x - bounds.x, y: r.y - bounds.y, ..r }, color(roles[m.word].group))
        }).collect());
        let style = WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED;
        // SAFETY: Every handle belongs to this thread. `overlay` owns each window
        // from its creation, so `Drop` destroys it on an error.
        // `SetWindowRgn` owns the region after it succeeds.
        unsafe {
            let hinstance: HINSTANCE = GetModuleHandleW(None).context("GetModuleHandleW")?.into();
            let class = w!("ChibipopAnalysisClass");
            // A second registration fails and changes nothing.
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance,
                lpszClassName: class,
                ..Default::default()
            });
            let lines = CreateWindowExW(
                style, class, w!("chibipop-analysis"), WS_POPUP,
                bounds.x, bounds.y, bounds.w, bounds.h, None, None, Some(hinstance), None,
            ).context("creating the analysis window")?;
            let mut overlay =
                AnalysisOverlay { lines, tip: HWND::default(), roles, marks, hovered: None };
            SetWindowDisplayAffinity(lines, WDA_EXCLUDEFROMCAPTURE)
                .context("hiding the analysis from capture")?;
            SetLayeredWindowAttributes(lines, COLORREF(0), 230, LWA_ALPHA)?;

            let region = CreateRectRgn(0, 0, 0, 0);
            LINES.with_borrow(|lines| {
                for (r, _) in lines {
                    let part = CreateRectRgn(r.x, r.y, r.x + r.w, r.y + r.h);
                    CombineRgn(Some(region), Some(region), Some(part), RGN_OR);
                    let _ = DeleteObject(part.into());
                }
            });
            if SetWindowRgn(lines, Some(region), false) == 0 {
                let _ = DeleteObject(region.into());
                anyhow::bail!("shaping the analysis window");
            }

            let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_BAR_CLASSES,
            });
            overlay.tip = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, TOOLTIPS_CLASSW, w!(""),
                WS_POPUP | WINDOW_STYLE(TTS_NOPREFIX | TTS_ALWAYSTIP),
                0, 0, 0, 0, None, None, Some(hinstance), None,
            ).context("creating the analysis tooltip")?;
            let _ = SetWindowDisplayAffinity(overlay.tip, WDA_EXCLUDEFROMCAPTURE);
            SendMessageW(overlay.tip, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(TIP_WIDTH)));
            let mut empty = [0u16];
            anyhow::ensure!(overlay.send_tool(TTM_ADDTOOLW, &mut empty) != 0, "the tooltip has no tool");
            let _ = ShowWindow(lines, SW_SHOWNOACTIVATE);
            Ok(overlay)
        }
    }

    /// Sends the tooltip's only tool with new text.
    fn send_tool(&self, message: u32, text: &mut [u16]) -> isize {
        let info = TTTOOLINFOW {
            cbSize: TOOL_SIZE,
            uFlags: TTF_TRACK | TTF_ABSOLUTE,
            hwnd: self.lines,
            uId: 1,
            lpszText: PWSTR(text.as_mut_ptr()),
            ..Default::default()
        };
        // SAFETY: `info` and the zero-terminated `text` outlive this synchronous call.
        unsafe {
            SendMessageW(self.tip, message, None, Some(LPARAM(&info as *const _ as isize))).0
        }
    }

    /// Shows the description of the word under the pointer.
    pub fn hover(&mut self, at: PhysPoint) {
        let word = self.marks.iter().find(|m| m.area.contains(at)).map(|m| m.word);
        if word == self.hovered {
            return;
        }
        self.hovered = word;
        let mut text: Vec<u16> = word.map_or("", |word| self.roles[word].text.as_str())
            .encode_utf16().chain([0]).collect();
        self.send_tool(TTM_UPDATETIPTEXTW, &mut text);
        let (x, y) = (at.x + TIP_OFFSET, at.y + TIP_OFFSET);
        let position = (x as u16 as u32 | (y as u16 as u32) << 16) as i32 as isize;
        // SAFETY: `tip` lives as long as `self`.
        unsafe {
            SendMessageW(self.tip, TTM_TRACKPOSITION, None, Some(LPARAM(position)));
        }
        let info = TTTOOLINFOW {
            cbSize: TOOL_SIZE,
            hwnd: self.lines,
            uId: 1,
            ..Default::default()
        };
        // SAFETY: `info` outlives this synchronous call.
        unsafe {
            SendMessageW(
                self.tip,
                TTM_TRACKACTIVATE,
                Some(WPARAM(word.is_some() as usize)),
                Some(LPARAM(&info as *const _ as isize)),
            );
        }
    }
}

impl Drop for AnalysisOverlay {
    fn drop(&mut self) {
        // SAFETY: This thread created both windows, and `drop` runs one time.
        unsafe {
            if !self.tip.is_invalid() {
                let _ = DestroyWindow(self.tip);
            }
            let _ = DestroyWindow(self.lines);
        }
    }
}
