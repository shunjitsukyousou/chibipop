//! Loads the LunaHook library into a game that the user chose.

use anyhow::{bail, Context, Result};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{s, w, BOOL};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::ProcessStatus::{
    EnumProcessModulesEx, GetModuleBaseNameW, LIST_MODULES_32BIT,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, GetExitCodeThread, IsWow64Process, OpenProcess, WaitForSingleObject,
    PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
    PROCESS_VM_WRITE,
};

const WAIT_MS: u32 = 15_000;

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this struct owns the handle and drops one time.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn read(process: HANDLE, at: u64, len: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0u8; len];
    // SAFETY: `bytes` holds `len` writable bytes. The call validates `at` in the
    // other process and fails for an unreadable range.
    unsafe {
        ReadProcessMemory(process, at as *const _, bytes.as_mut_ptr().cast(), len, None)
            .context("reading the memory of the game")?;
    }
    Ok(bytes)
}

/// Returns the address of `LoadLibraryW` in a 32-bit game.
fn load_library_32(process: HANDLE) -> Result<u64> {
    let mut modules = [HMODULE::default(); 1024];
    let mut needed = 0u32;
    // SAFETY: the byte count matches `modules`, and `needed` is a live value.
    unsafe {
        EnumProcessModulesEx(
            process, modules.as_mut_ptr(), size_of_val(&modules) as u32, &mut needed,
            LIST_MODULES_32BIT,
        ).context("listing the libraries of the game")?;
    }
    let count = (needed as usize / size_of::<HMODULE>()).min(modules.len());
    let kernel = modules[..count].iter().find(|module| {
        let mut name = [0u16; 64];
        // SAFETY: `name` is a live buffer, and the module comes from the list above.
        let len = unsafe { GetModuleBaseNameW(process, Some(**module), &mut name) } as usize;
        String::from_utf16_lossy(&name[..len]).eq_ignore_ascii_case("kernel32.dll")
    }).context("the game is still starting")?;
    chibipop::hook::pe::find_export(kernel.0 as u64, "LoadLibraryW", |at, len| read(process, at, len))
}

/// `kernel32.dll` has one address in every 64-bit process of a session.
fn load_library_64() -> Result<u64> {
    // SAFETY: both names are static, and `kernel32.dll` stays loaded.
    let found = unsafe { GetProcAddress(GetModuleHandleW(w!("kernel32.dll"))?, s!("LoadLibraryW")) };
    Ok(found.context("LoadLibraryW")? as usize as u64)
}

/// Loads the matching LunaHook library from `folder` into `process_id`.
pub fn inject(process_id: u32, folder: &Path) -> Result<()> {
    let access = PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION
        | PROCESS_VM_WRITE | PROCESS_VM_READ;
    // SAFETY: this call takes plain values. `Owned` closes the handle.
    let process = Owned(unsafe { OpenProcess(access, false, process_id) }
        .context("Windows refused access. If the game runs as administrator, start chibipop as administrator")?);
    let mut is_32 = BOOL(0);
    // SAFETY: the handle is open, and `is_32` is a live value.
    unsafe { IsWow64Process(process.0, &mut is_32) }.context("reading the kind of the game")?;
    let is_32 = is_32.as_bool();
    let library = folder.join(if is_32 { "LunaHook32.dll" } else { "LunaHook64.dll" });
    let load = if is_32 { load_library_32(process.0)? } else { load_library_64()? };

    let path: Vec<u8> = library.as_os_str().encode_wide().chain(Some(0))
        .flat_map(u16::to_le_bytes).collect();
    // SAFETY: the new block in the game holds the full path before the thread
    // starts. `load` is `LoadLibraryW` of the game, whose parameter and result
    // fit a thread procedure. The block is freed only after the thread ends.
    unsafe {
        let block = VirtualAllocEx(process.0, None, path.len(), MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if block.is_null() {
            bail!("Windows refused memory in the game");
        }
        let free = || { let _ = VirtualFreeEx(process.0, block, 0, MEM_RELEASE); };
        if let Err(error) = WriteProcessMemory(process.0, block, path.as_ptr().cast(), path.len(), None) {
            free();
            return Err(error).context("writing to the game");
        }
        let start = std::mem::transmute::<usize, unsafe extern "system" fn(*mut core::ffi::c_void) -> u32>(
            load as usize);
        let thread = match CreateRemoteThread(process.0, None, 0, Some(start), Some(block), 0, None) {
            Ok(thread) => Owned(thread),
            Err(error) => {
                free();
                return Err(error).context("starting the hook in the game");
            }
        };
        if WaitForSingleObject(thread.0, WAIT_MS) != WAIT_OBJECT_0 {
            bail!("the game did not answer. An antivirus program can block the hook");
        }
        free();
        let mut result = 0;
        GetExitCodeThread(thread.0, &mut result).context("reading the hook result")?;
        if result == 0 {
            bail!("the game did not load the hook. An antivirus program can block it");
        }
    }
    Ok(())
}
