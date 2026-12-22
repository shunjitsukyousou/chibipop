//! The window that shows the text of the current game.

use super::commands::{AppState, WindowPrefs};
use super::ipc::ClientToDaemon;
use chibipop::text::exact::{Page, PageLine};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
};

pub const LABEL: &str = "text";

fn window(app: &AppHandle) -> Result<WebviewWindow, String> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return Ok(window);
    }
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("text.html".into()))
        .title("Game text")
        .inner_size(720.0, 520.0)
        .min_inner_size(360.0, 200.0)
        .focused(false)
        .visible(false)
        .build()
        .map_err(|error| format!("creating the text window: {error}"))?;
    let prefs = WindowPrefs::load(&app.state::<AppState>().window_prefs_path);
    if let Some([x, y, w, h]) = prefs.text {
        let _ = window.set_size(tauri::PhysicalSize::new(w.max(200) as u32, h.max(150) as u32));
        let place = tauri::PhysicalPosition::new(x, y);
        // A display that is gone must not hide the window.
        let visible = app.monitor_from_point(f64::from(x) + 60.0, f64::from(y) + 10.0);
        if matches!(visible, Ok(Some(_))) {
            let _ = window.set_position(place);
        }
    }
    Ok(window)
}

/// Shows the window. A game keeps the focus when `focus` is false.
pub fn show(app: &AppHandle, focus: bool) -> Result<(), String> {
    let window = window(app)?;
    if focus {
        window.show().map_err(|error| error.to_string())?;
        let _ = window.unminimize();
        return window.set_focus().map_err(|error| error.to_string());
    }
    let hwnd = window.hwnd().map_err(|error| error.to_string())?;
    // SAFETY: the window is alive on this thread, and the flags change only its visibility.
    unsafe {
        SetWindowPos(
            HWND(hwnd.0), None, 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    }.map_err(|error| format!("showing the text window: {error}"))
}

/// Saves the place and hides the window.
pub fn close(window: &tauri::Window) {
    let state = window.state::<AppState>();
    let mut prefs = WindowPrefs::load(&state.window_prefs_path);
    if let (Ok(place), Ok(size), Ok(false)) =
        (window.outer_position(), window.inner_size(), window.is_minimized())
    {
        prefs.text = Some([place.x, place.y, size.width as i32, size.height as i32]);
        prefs.save(&state.window_prefs_path);
    }
    let _ = window.hide();
}

fn send(state: &AppState, message: &ClientToDaemon) -> Result<(), String> {
    let ipc = state.ipc.as_ref().ok_or("Start chibipop first. This window runs alone.")?;
    ipc.send(message).map_err(|error| format!("{error:#}"))
}

/// Tells the daemon which characters are visible and where.
#[tauri::command(async, rename_all = "snake_case")]
pub fn text_page(
    window: WebviewWindow,
    state: State<'_, AppState>,
    lines: Vec<PageLine>,
    vertical: bool,
) -> Result<(), String> {
    let hwnd = window.hwnd().map_err(|error| error.to_string())?.0 as usize;
    send(&state, &ClientToDaemon::TextPage { window: hwnd, page: Page { lines, vertical } })
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextAction {
    /// The page is ready for all lines.
    Ready,
    Open,
    Clear,
    OpenWithGames,
    StayClosed,
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn text_action(state: State<'_, AppState>, action: TextAction) -> Result<(), String> {
    send(&state, &match action {
        TextAction::Ready => ClientToDaemon::TextWindowOpened,
        TextAction::Open => ClientToDaemon::OpenTextWindow,
        TextAction::Clear => ClientToDaemon::ClearText,
        TextAction::OpenWithGames => ClientToDaemon::SetTextWindow { on: true },
        TextAction::StayClosed => ClientToDaemon::SetTextWindow { on: false },
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn text_on_top(window: WebviewWindow, on: bool) -> Result<(), String> {
    window.set_always_on_top(on).map_err(|error| error.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub fn copy_text(text: String) -> Result<(), String> {
    crate::clipboard::set_text(&text).map_err(|error| format!("{error:#}"))
}
