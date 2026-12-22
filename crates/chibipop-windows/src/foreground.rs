//! Finds the focused program and the programs with visible windows.

use chibipop::geom::PhysRect;
use std::collections::BTreeMap;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::ProcessStatus::EnumProcesses;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

fn process_id(window: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: `id` is a live stack value. A stale window leaves it at zero.
    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
    id
}

fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

/// Returns the full path of the program of a process.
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
    Some(String::from_utf16_lossy(&path[..len as usize])).filter(|path| !path.is_empty())
}

/// Returns the full path of the program of a window.
pub fn program_of(window: HWND) -> Option<String> {
    executable(process_id(window))
}

/// Lists the processes that run one program.
pub fn processes_of(path: &str) -> Vec<u32> {
    let mut ids = [0u32; 4096];
    let mut bytes = 0;
    // SAFETY: the byte count matches `ids`, and `bytes` is a live value.
    if unsafe { EnumProcesses(ids.as_mut_ptr(), size_of_val(&ids) as u32, &mut bytes) }.is_err() {
        return Vec::new();
    }
    ids[..bytes as usize / size_of::<u32>()].iter().copied()
        .filter(|&id| executable(id).is_some_and(|found| chibipop::hook::same_path(&found, path)))
        .collect()
}

/// A program with its focused window.
#[derive(Clone, Debug)]
pub struct Program {
    pub path: String,
    pub process: u32,
    window: usize,
}

impl Program {
    /// Returns the inside of the window in physical pixels.
    pub fn area(&self) -> Option<PhysRect> {
        let window = HWND(self.window as *mut _);
        let (mut rect, mut corner) = (RECT::default(), POINT::default());
        // SAFETY: both outputs are live values. A closed window fails the calls.
        unsafe {
            GetClientRect(window, &mut rect).ok()?;
            ClientToScreen(window, &mut corner).ok().ok()?;
        }
        (rect.right > 0 && rect.bottom > 0)
            .then_some(PhysRect { x: corner.x, y: corner.y, w: rect.right, h: rect.bottom })
    }
}

/// Finds the largest visible window of a program.
pub fn window_of(path: &str) -> Option<Program> {
    unsafe extern "system" fn visit(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the list of `window_of`, which outlives `EnumWindows`.
        let found = unsafe { &mut *(found.0 as *mut Vec<HWND>) };
        // SAFETY: the window comes from the enumeration. A closed one returns false.
        if unsafe { IsWindowVisible(window) }.as_bool() {
            found.push(window);
        }
        TRUE
    }
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: the callback runs only during this call, while `windows` is live.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut windows as isize)) };
    let processes = processes_of(path);
    windows.into_iter()
        .filter_map(|window| {
            let process = process_id(window);
            processes.contains(&process)
                .then(|| Program { path: path.to_string(), process, window: window.0 as usize })
        })
        .max_by_key(|program| program.area().map_or(0, |area| i64::from(area.w) * i64::from(area.h)))
}

/// Brings the window of a program to the front. Returns false when it has none.
pub fn show(path: &str) -> bool {
    let Some(program) = window_of(path) else { return false };
    let window = HWND(program.window as *mut _);
    // SAFETY: these calls take plain values and ignore a closed window.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
    true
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
    path: Option<String>,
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
            self.path = executable(process);
        }
        // SAFETY: this call takes no arguments and has no preconditions.
        if process == unsafe { GetCurrentProcessId() }
            || self.name().is_some() && self.name() == own_name().as_deref()
        {
            Focus::Own
        } else {
            Focus::App
        }
    }

    pub fn name(&self) -> Option<&str> {
        self.path.as_deref().map(file_name)
    }

    pub fn program(&self) -> Option<Program> {
        let path = self.path.clone()?;
        Some(Program { path, process: self.process, window: self.window })
    }
}

/// The settings process uses the same executable as the daemon.
fn own_name() -> Option<String> {
    static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        std::env::current_exe().ok()?.file_name().map(|name| name.to_string_lossy().into_owned())
    }).clone()
}

/// Lists the path of each program with a titled window, with one title.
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
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    // SAFETY: the callback runs only during this call, while `found` is live.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut found as isize)) };
    if let Some(own) = own_name() {
        found.retain(|path: &String, _| file_name(path) != own);
    }
    found
}
