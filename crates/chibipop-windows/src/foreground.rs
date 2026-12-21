//! Finds the focused program and the programs with visible windows.

use std::collections::BTreeMap;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, TRUE};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};

fn process_id(window: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: `id` is a live stack value. A stale window leaves it at zero.
    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
    id
}

/// Returns the file name of a process, such as `game.exe`.
fn executable(process: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: the handle is open for both calls and closes once. `path` and
    // `len` describe one live buffer.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let read = QueryFullProcessImageNameW(
            handle, PROCESS_NAME_FORMAT(0), PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(handle);
        read.ok()?;
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    path.rsplit('\\').next().filter(|name| !name.is_empty()).map(str::to_string)
}

/// What the focused window means for screen lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// Another program has focus.
    App,
    /// A chibipop window has focus, or the focus is between windows.
    Own,
}

/// Remembers the focused program until the focus changes.
#[derive(Default)]
pub struct FocusedApp {
    window: usize,
    process: u32,
    name: Option<String>,
}

impl FocusedApp {
    /// Reads the focus. A process query runs only after a change.
    pub fn update(&mut self) -> Focus {
        // SAFETY: this call takes no arguments and has no preconditions.
        let window = unsafe { GetForegroundWindow() };
        if window.is_invalid() {
            return Focus::Own;
        }
        let process = process_id(window);
        if window.0 as usize != self.window || process != self.process {
            self.window = window.0 as usize;
            self.process = process;
            self.name = executable(process);
        }
        // SAFETY: this call takes no arguments and has no preconditions.
        if process == unsafe { GetCurrentProcessId() }
            || self.name.is_some() && self.name == own_name()
        {
            Focus::Own
        } else {
            Focus::App
        }
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

/// The settings process uses the same executable as the daemon.
fn own_name() -> Option<String> {
    static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        std::env::current_exe().ok()?.file_name().map(|name| name.to_string_lossy().into_owned())
    }).clone()
}

/// Lists each program with a titled window, with one title.
pub fn open_apps() -> BTreeMap<String, String> {
    unsafe extern "system" fn visit(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the map of `open_apps`, which outlives `EnumWindows`.
        let found = unsafe { &mut *(found.0 as *mut BTreeMap<String, String>) };
        // SAFETY: the window comes from the enumeration. A closed one returns false.
        if !unsafe { IsWindowVisible(window) }.as_bool() {
            return TRUE;
        }
        let mut title = [0u16; 256];
        // SAFETY: `title` is a live buffer with its own length.
        let len = unsafe { GetWindowTextW(window, &mut title) };
        let title = String::from_utf16_lossy(&title[..usize::try_from(len).unwrap_or(0)]);
        if !title.trim().is_empty() {
            if let Some(name) = executable(process_id(window)) {
                found.entry(name).or_insert(title);
            }
        }
        TRUE
    }
    let mut found = BTreeMap::new();
    // SAFETY: the callback runs only during this call, while `found` is live.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut found as isize)) };
    if let Some(own) = own_name() {
        found.remove(&own);
    }
    found
}
