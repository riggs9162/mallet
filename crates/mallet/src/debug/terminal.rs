//! Printing to the terminal Mallet was started from, on Windows. A release build is a
//! window program, which starts without a console even when a shell runs it, so it joins
//! the shell's own.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use crate::editor::Editor;

const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
const STD_OUTPUT_HANDLE: u32 = -11_i32 as u32;
const STD_ERROR_HANDLE: u32 = -12_i32 as u32;
const GENERIC_READ_WRITE: u32 = 0xC000_0000;
const FILE_SHARE_READ_WRITE: u32 = 3;
const OPEN_EXISTING: u32 = 3;
const INVALID_HANDLE: *mut c_void = usize::MAX as *mut c_void;
const CTRL_C_EVENT: u32 = 0;
const CTRL_BREAK_EVENT: u32 = 1;

/// How long closing the terminal waits for the editor. Windows ends the program after five
/// seconds whatever it is doing.
const RESCUE_WAIT: Duration = Duration::from_secs(3);

#[link(name = "kernel32")]
extern "system" {
    fn AttachConsole(process: u32) -> i32;
    fn GetStdHandle(which: u32) -> *mut c_void;
    fn SetStdHandle(which: u32, handle: *mut c_void) -> i32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *const c_void,
        creation: u32,
        flags: u32,
        template: *mut c_void,
    ) -> *mut c_void;
    fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
}

/// The editor whose maps are saved when the terminal closes.
static EDITOR: OnceLock<Arc<Mutex<Editor>>> = OnceLock::new();

/// Joins the console of the program that started Mallet and prints there from then on.
/// Output already sent to a file or another program stays as it is. Returns whether there
/// was a console to join; a debug build has its own already, so it finds none.
pub fn attach() -> bool {
    // SAFETY: the calls take numbers, a NUL-terminated name that outlives them and handles
    // this process owns. The console handle is left open for as long as Mallet runs.
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return false;
        }
        for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let handle = GetStdHandle(which);
            if !handle.is_null() && handle != INVALID_HANDLE {
                continue;
            }
            let name: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
            let console = CreateFileW(
                name.as_ptr(),
                GENERIC_READ_WRITE,
                FILE_SHARE_READ_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            if console != INVALID_HANDLE {
                SetStdHandle(which, console);
            }
        }
        SetConsoleCtrlHandler(Some(on_console_event), 1);
    }
    true
}

/// Has the unsaved maps of `editor` copied to the autosave folder when the terminal closes.
pub fn protect(editor: &Arc<Mutex<Editor>>) {
    let _ = EDITOR.set(Arc::clone(editor));
}

/// Keeps the terminal from costing anyone their work. The shell does not wait for a window
/// program, so Ctrl+C typed there is meant for some other command and is ignored. Closing
/// the terminal does end Mallet, which Windows leaves no way around, so the unsaved maps
/// are copied to the autosave folder first and the next start offers them back.
///
/// Windows calls this on a thread of its own.
unsafe extern "system" fn on_console_event(event: u32) -> i32 {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        return 1;
    }
    let deadline = Instant::now() + RESCUE_WAIT;
    while let Some(editor) = EDITOR.get() {
        match editor.try_lock() {
            Ok(mut editor) => {
                editor.rescue_maps();
                break;
            }
            Err(TryLockError::Poisoned(editor)) => {
                editor.into_inner().rescue_maps();
                break;
            }
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(TryLockError::WouldBlock) => break,
        }
    }
    0
}
