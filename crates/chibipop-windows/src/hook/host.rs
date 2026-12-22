//! Runs the LunaHook host library in a process of its own.
//!
//! The daemon writes one [`ToHost`] on each line of standard input and reads one
//! [`FromHost`] on each line of standard output. A fault in the library ends only
//! this process.

use super::{FromHost, ToHost};
use anyhow::{Context, Result};
use chibipop::hook::HookKey;
use std::collections::{BTreeSet, HashMap};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::File;
use std::io::{BufRead, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsHandle, IntoRawHandle};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HMODULE};
use windows::Win32::System::Console::{SetStdHandle, STD_OUTPUT_HANDLE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH,
};

/// The quiet time in milliseconds that ends one line.
const FLUSH_MS: c_int = 200;
const MAX_BUFFER: c_int = 3000;
const MAX_HISTORY: c_int = 10_000;

/// Matches `ThreadParam` in LunaHook `include/types.h`.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ThreadParam {
    process: u32,
    address: u64,
    context: u64,
    subcontext: u64,
}

type ProcessEvent = unsafe extern "C" fn(u32);
type Created = unsafe extern "C" fn(*const u16, *const c_char, ThreadParam, bool);
type Removed = unsafe extern "C" fn(*const u16, *const c_char, ThreadParam);
type Output = unsafe extern "C" fn(*const u16, *const c_char, ThreadParam, *const u16);
type Info = unsafe extern "C" fn(c_int, *const u16);
type Inserted = unsafe extern "C" fn(u32, u64, *const u16);
type Embed = unsafe extern "C" fn(*const u16, ThreadParam);
type Translate = unsafe extern "C" fn(*const u16) -> *mut u16;
type Emulated = unsafe extern "C" fn(*const u16, *const u16, *const u16);
type Start = unsafe extern "C" fn(
    ProcessEvent, ProcessEvent, Created, Removed, Output, Info, Inserted, Embed, Translate, Emulated,
);
type Settings = unsafe extern "C" fn(c_int, c_int, c_int, c_int, bool);

static OUT: OnceLock<Mutex<File>> = OnceLock::new();
static STREAMS: Mutex<Option<HashMap<ThreadParam, u64>>> = Mutex::new(None);

fn send(message: &FromHost) {
    let Some(out) = OUT.get() else { return };
    let Ok(mut line) = serde_json::to_vec(message) else { return };
    line.push(b'\n');
    if let Ok(mut out) = out.lock() {
        let _ = out.write_all(&line);
    }
}

/// # Safety
/// `text` is null or points to a string that ends with zero.
unsafe fn wide(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller supplies a string that ends with zero.
    String::from_utf16_lossy(unsafe { PCWSTR(text).as_wide() })
}

/// Returns the number of a stream. The second value is true for a new stream.
fn stream(thread: ThreadParam) -> (u64, bool) {
    let mut streams = STREAMS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let streams = streams.get_or_insert_default();
    let next = streams.len() as u64 + 1;
    match streams.get(&thread) {
        Some(&id) => (id, false),
        None => {
            streams.insert(thread, next);
            (next, true)
        }
    }
}

unsafe extern "C" fn connected(process: u32) {
    send(&FromHost::Attached { process });
}

unsafe extern "C" fn disconnected(process: u32) {
    send(&FromHost::Gone { process });
}

unsafe extern "C" fn created(code: *const u16, name: *const c_char, thread: ThreadParam, _: bool) {
    if thread.process == 0 {
        return;
    }
    let name = if name.is_null() {
        String::new()
    } else {
        // SAFETY: LunaHost passes a name that ends with zero.
        unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned()
    };
    let key = HookKey {
        // SAFETY: LunaHost passes a code that ends with zero.
        code: unsafe { wide(code) },
        context: thread.context as u16,
        subcontext: thread.subcontext as u16,
    };
    send(&FromHost::Stream { id: stream(thread).0, key, name });
}

unsafe extern "C" fn removed(_: *const u16, _: *const c_char, thread: ThreadParam) {
    send(&FromHost::Removed { id: stream(thread).0 });
}

unsafe extern "C" fn output(_: *const u16, _: *const c_char, thread: ThreadParam, text: *const u16) {
    if thread.process == 0 {
        return;
    }
    // SAFETY: LunaHost passes text that ends with zero.
    send(&FromHost::Text { id: stream(thread).0, text: unsafe { wide(text) } });
}

unsafe extern "C" fn info(_: c_int, text: *const u16) {
    // SAFETY: LunaHost passes text that ends with zero.
    send(&FromHost::Log { text: unsafe { wide(text) } });
}

unsafe extern "C" fn inserted(_: u32, _: u64, _: *const u16) {}
unsafe extern "C" fn embed(_: *const u16, _: ThreadParam) {}
unsafe extern "C" fn emulated(_: *const u16, _: *const u16, _: *const u16) {}

/// Null keeps the built-in text.
unsafe extern "C" fn translate(_: *const u16) -> *mut u16 {
    std::ptr::null_mut()
}

struct Luna {
    settings: Settings,
    connect: ProcessEvent,
    needs_inject: unsafe extern "C" fn(u32) -> bool,
    detach: ProcessEvent,
    more_hooks: unsafe extern "C" fn(u32, c_int),
}

fn symbol(module: HMODULE, name: &CStr) -> Result<*const c_void> {
    // SAFETY: the module stays loaded until the process ends. The name ends with zero.
    let found = unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) };
    let found = found.with_context(|| {
        format!("this LunaHost version has no {}. Update LunaTranslator", name.to_string_lossy())
    })?;
    Ok(found as *const c_void)
}

impl Luna {
    fn load(folder: &Path) -> Result<Self> {
        let path: Vec<u16> = folder.join("LunaHost64.dll").as_os_str().encode_wide()
            .chain(Some(0)).collect();
        // SAFETY: `path` ends with zero and names a file that the user selected.
        // Each signature below matches `LunaHostDll.cpp` of LunaTranslator 12.
        unsafe {
            let module = LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH)
                .context("loading LunaHost64.dll")?;
            let start = std::mem::transmute::<*const c_void, Start>(symbol(module, c"Luna_Start")?);
            let luna = Luna {
                settings: std::mem::transmute::<*const c_void, Settings>(symbol(module, c"Luna_Settings")?),
                connect: std::mem::transmute::<*const c_void, ProcessEvent>(
                    symbol(module, c"Luna_ConnectProcess")?),
                needs_inject: std::mem::transmute::<*const c_void, unsafe extern "C" fn(u32) -> bool>(
                    symbol(module, c"Luna_CheckIfNeedInject")?),
                detach: std::mem::transmute::<*const c_void, ProcessEvent>(
                    symbol(module, c"Luna_DetachProcess")?),
                more_hooks: std::mem::transmute::<*const c_void, unsafe extern "C" fn(u32, c_int)>(
                    symbol(module, c"Luna_InsertPCHooks")?),
            };
            start(connected, disconnected, created, removed, output, info, inserted, embed,
                translate, emulated);
            Ok(luna)
        }
    }

    fn attach(&self, process: u32, codepage: i32, folder: &Path) {
        // SAFETY: these calls take plain values. The pipes exist before the
        // library in the game looks for them.
        let inject = unsafe {
            (self.settings)(FLUSH_MS, codepage, MAX_BUFFER, MAX_HISTORY, false);
            (self.connect)(process);
            (self.needs_inject)(process)
        };
        if !inject {
            return;
        }
        let folder = folder.to_path_buf();
        std::thread::spawn(move || {
            if let Err(error) = super::inject::inject(process, &folder) {
                send(&FromHost::Failed { process, reason: format!("{error:#}") });
            }
        });
    }
}

/// Moves the message pipe away from standard output.
/// LunaHost prints its own text there.
fn claim_output() -> Result<File> {
    let pipe = std::io::stdout().as_handle().try_clone_to_owned().context("reading the pipe")?;
    let null = File::options().write(true).open("NUL").context("opening NUL")?;
    // SAFETY: the raw handle stays open until the process ends.
    unsafe { SetStdHandle(STD_OUTPUT_HANDLE, HANDLE(null.into_raw_handle())) }
        .context("replacing the standard output")?;
    Ok(File::from(pipe))
}

/// Serves the daemon until it closes standard input.
pub fn run(folder: &Path) -> Result<()> {
    let _ = OUT.set(Mutex::new(claim_output()?));
    let luna = match Luna::load(folder) {
        Ok(luna) => luna,
        Err(error) => {
            send(&FromHost::Failed { process: 0, reason: format!("{error:#}") });
            return Err(error);
        }
    };
    let mut attached = BTreeSet::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match serde_json::from_str(&line) {
            Ok(ToHost::Attach { process, codepage }) => {
                if attached.insert(process) {
                    luna.attach(process, codepage, folder);
                }
            }
            // SAFETY: this call takes a plain value and ignores an unknown process.
            Ok(ToHost::Detach { process }) => {
                if attached.remove(&process) {
                    unsafe { (luna.detach)(process) };
                }
            }
            Ok(ToHost::MoreHooks { process }) => {
                // SAFETY: these calls take plain values and ignore an unknown process.
                // The numbers select the hooks for Windows text and for string functions.
                unsafe {
                    (luna.more_hooks)(process, 0);
                    (luna.more_hooks)(process, 1);
                }
            }
            Err(error) => send(&FromHost::Log { text: format!("unknown request: {error}") }),
        }
    }
    for process in &attached {
        // SAFETY: this call takes a plain value and ignores an unknown process.
        unsafe { (luna.detach)(*process) };
    }
    // Detach requests leave on threads of the library.
    std::thread::sleep(std::time::Duration::from_millis(200));
    Ok(())
}
