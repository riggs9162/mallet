//! What Mallet does when a fault in native code stops it, such as an access violation in
//! a graphics driver or a stack overflow. These are not Rust errors, so the panic hook in
//! [`crate::crash`] never sees them, and with Windows Error Reporting switched off they
//! would leave no trace at all. Here the fault is caught before Windows ends the program:
//! `crash.log` in the settings folder says what failed and in which module, a minidump of
//! the process goes to the `crashes` folder beside it, and a message tells the user.
//!
//! The thread that faulted may have no stack left, so it only hands the fault to a
//! watcher thread started at launch and waits. The watcher does the writing.

use std::ffi::c_void;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};

use crate::config;

type Handle = *mut c_void;

#[repr(C)]
struct ExceptionRecord {
    code: u32,
    flags: u32,
    record: *mut ExceptionRecord,
    address: *mut c_void,
    parameter_count: u32,
    parameters: [usize; 15],
}

#[repr(C)]
struct ExceptionPointers {
    record: *mut ExceptionRecord,
    context: *mut c_void,
}

/// `MINIDUMP_EXCEPTION_INFORMATION`, which dbghelp packs to four bytes.
#[repr(C, packed(4))]
struct MinidumpExceptionInformation {
    thread_id: u32,
    pointers: *mut ExceptionPointers,
    client_pointers: i32,
}

type Filter = unsafe extern "system" fn(*mut ExceptionPointers) -> i32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetUnhandledExceptionFilter(filter: Option<Filter>) -> Option<Filter>;
    fn CreateEventW(attributes: *mut c_void, manual_reset: i32, initial: i32, name: *const u16) -> Handle;
    fn SetEvent(event: Handle) -> i32;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentProcess() -> Handle;
    fn GetCurrentProcessId() -> u32;
    fn SetThreadStackGuarantee(size: *mut u32) -> i32;
    fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut Handle) -> i32;
    fn GetModuleFileNameW(module: Handle, name: *mut u16, size: u32) -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(owner: Handle, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

const MB_ICONERROR: u32 = 0x10;
const MB_SETFOREGROUND: u32 = 0x1_0000;
const MB_TOPMOST: u32 = 0x4_0000;

#[link(name = "dbghelp")]
unsafe extern "system" {
    fn MiniDumpWriteDump(
        process: Handle,
        process_id: u32,
        file: Handle,
        dump_type: u32,
        exception: *const MinidumpExceptionInformation,
        user_stream: *const c_void,
        callback: *const c_void,
    ) -> i32;
}

const INFINITE: u32 = u32::MAX;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: u32 = 0x2;
const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x4;
/// Thread lists, the memory the stacks point into and modules unloaded before the fault:
/// enough to see where each thread was, in a dump of a few megabytes.
const DUMP_TYPE: u32 = 0x40 /* indirectly referenced memory */
    | 0x20 /* unloaded modules */
    | 0x1000 /* thread info */;
/// How many dumps are kept; older ones are removed when a new one is written.
const KEPT_DUMPS: usize = 5;

/// The two events the faulting thread and the watcher meet on.
struct Events {
    fault: usize,
    written: usize,
}

static EVENTS: OnceLock<Events> = OnceLock::new();
static POINTERS: AtomicPtr<ExceptionPointers> = AtomicPtr::new(null_mut());
static FAULTED_THREAD: AtomicU32 = AtomicU32::new(0);
static WATCHER_THREAD: AtomicU32 = AtomicU32::new(0);
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Starts the watcher thread and has Windows hand it any fault no code handled. Leaves
/// things as they are when the watcher cannot be started.
pub fn install() {
    // Keeps room on the main thread's stack for the handler after a stack overflow.
    let mut guarantee = 64 * 1024;
    unsafe { SetThreadStackGuarantee(&mut guarantee) };
    let fault = unsafe { CreateEventW(null_mut(), 0, 0, std::ptr::null()) };
    let written = unsafe { CreateEventW(null_mut(), 1, 0, std::ptr::null()) };
    if fault.is_null() || written.is_null() {
        return;
    }
    let events = EVENTS.get_or_init(|| Events {
        fault: fault as usize,
        written: written as usize,
    });
    let (fault, written) = (events.fault, events.written);
    let started = std::thread::Builder::new()
        .name("crash watcher".to_owned())
        .stack_size(1024 * 1024)
        .spawn(move || {
            WATCHER_THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
            unsafe { WaitForSingleObject(fault as Handle, INFINITE) };
            let _ = std::panic::catch_unwind(report);
            unsafe { SetEvent(written as Handle) };
        });
    if started.is_ok() {
        unsafe { SetUnhandledExceptionFilter(Some(filter)) };
    }
}

/// Runs on the thread that faulted. Hands the fault to the watcher and waits until it has
/// been written down, then lets Windows end Mallet as it would have.
unsafe extern "system" fn filter(pointers: *mut ExceptionPointers) -> i32 {
    let thread = unsafe { GetCurrentThreadId() };
    let Some(events) = EVENTS.get() else {
        return EXCEPTION_CONTINUE_SEARCH;
    };
    // The watcher cannot report its own fault, and only the first fault is reported.
    if thread == WATCHER_THREAD.load(Ordering::SeqCst) || TAKEN.swap(true, Ordering::SeqCst) {
        if thread != WATCHER_THREAD.load(Ordering::SeqCst) {
            unsafe { WaitForSingleObject(events.written as Handle, INFINITE) };
        }
        return EXCEPTION_CONTINUE_SEARCH;
    }
    POINTERS.store(pointers, Ordering::SeqCst);
    FAULTED_THREAD.store(thread, Ordering::SeqCst);
    unsafe {
        SetEvent(events.fault as Handle);
        WaitForSingleObject(events.written as Handle, INFINITE);
    }
    EXCEPTION_CONTINUE_SEARCH
}

/// What the watcher found out about a fault.
struct Fault {
    code: u32,
    address: usize,
    /// For an access violation: what was done, and to which address.
    access: Option<(usize, usize)>,
    module: Option<(PathBuf, usize)>,
}

/// Writes the report and the dump on the watcher thread and tells the user.
fn report() {
    let pointers = POINTERS.load(Ordering::SeqCst);
    let thread = FAULTED_THREAD.load(Ordering::SeqCst);
    let Some(record) = (unsafe { pointers.as_ref() }).and_then(|pointers| unsafe { pointers.record.as_ref() })
    else {
        return;
    };
    let address = record.address as usize;
    let fault = Fault {
        code: record.code,
        address,
        access: (record.code == 0xC000_0005 && record.parameter_count >= 2)
            .then(|| (record.parameters[0], record.parameters[1])),
        module: module_of(address),
    };
    let folder = config::data_dir();
    let dump = folder.as_deref().and_then(|folder| write_dump(folder, pointers, thread));
    let text = describe(&fault, thread, dump.as_deref());
    let log = folder.as_deref().and_then(|folder| {
        std::fs::create_dir_all(folder).ok()?;
        let path = folder.join("crash.log");
        std::fs::write(&path, &text).ok()?;
        Some(path)
    });
    // A plain message box: the dialog library returned at once on this thread.
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(&message(&fault, log.as_deref())), wide("Mallet has stopped"));
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR | MB_TOPMOST | MB_SETFOREGROUND) };
}

/// The module that holds `address`, and how far into it the address is.
fn module_of(address: usize) -> Option<(PathBuf, usize)> {
    let mut module: Handle = null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if unsafe { GetModuleHandleExW(flags, address as *const c_void, &mut module) } == 0 {
        return None;
    }
    let mut name = vec![0u16; 1024];
    let length = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) } as usize;
    if length == 0 {
        return None;
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&name[..length]));
    Some((path, address - module as usize))
}

/// Writes a minidump of Mallet to the `crashes` folder and removes all but the newest few.
fn write_dump(folder: &Path, pointers: *mut ExceptionPointers, thread: u32) -> Option<PathBuf> {
    let crashes = folder.join("crashes");
    std::fs::create_dir_all(&crashes).ok()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let path = crashes.join(format!("mallet-{stamp}.dmp"));
    let file = std::fs::File::create(&path).ok()?;
    let exception = MinidumpExceptionInformation {
        thread_id: thread,
        pointers,
        client_pointers: 0,
    };
    let written = unsafe {
        MiniDumpWriteDump(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            file.as_raw_handle(),
            DUMP_TYPE,
            &exception,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    drop(file);
    if written == 0 {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    remove_old_dumps(&crashes);
    Some(path)
}

/// Keeps the newest [`KEPT_DUMPS`] dumps in `folder`.
fn remove_old_dumps(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut dumps: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "dmp"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    dumps.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in dumps.into_iter().skip(KEPT_DUMPS) {
        let _ = std::fs::remove_file(path);
    }
}

/// The name of a fault code, as Windows documents it.
fn code_name(code: u32) -> &'static str {
    match code {
        0xC000_0005 => "access violation",
        0xC000_00FD => "stack overflow",
        0xC000_001D => "illegal instruction",
        0xC000_0094 => "integer division by zero",
        0xC000_0095 => "integer overflow",
        0xC000_0096 => "privileged instruction",
        0xC000_0006 => "page error while reading in memory",
        0xC000_0374 => "heap corruption",
        0xC000_0409 => "stack buffer overrun",
        0xC000_008C => "array bounds exceeded",
        0xC000_008E..=0xC000_0093 => "floating-point fault",
        0x8000_0003 => "breakpoint",
        _ => "unknown fault",
    }
}

/// What an access violation tried to do with the address it names.
fn access_name(kind: usize) -> &'static str {
    match kind {
        0 => "read from",
        1 => "write to",
        8 => "run code at",
        _ => "use",
    }
}

/// The fault on one line: what it was and in which module.
fn summary(fault: &Fault) -> String {
    let mut text = format!("{} (0x{:08X})", code_name(fault.code), fault.code);
    if let Some((kind, target)) = fault.access {
        text.push_str(&format!(" trying to {} 0x{target:X}", access_name(kind)));
    }
    match &fault.module {
        Some((path, offset)) => {
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
            text.push_str(&format!(" in {name} at +0x{offset:X}"));
        }
        None => text.push_str(&format!(" at 0x{:X}, outside any module", fault.address)),
    }
    text
}

/// The full report written to `crash.log`.
fn describe(fault: &Fault, thread: u32, dump: Option<&Path>) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let mut text = format!("Mallet {version} stopped: a fault in native code.\n\n{}\n", summary(fault));
    text.push_str(&format!("\nAddress: 0x{:X}\n", fault.address));
    if let Some((path, _)) = &fault.module {
        text.push_str(&format!("Module: {}\n", path.display()));
    }
    let name = if thread == main_thread() { "main" } else { "another thread" };
    text.push_str(&format!("Thread: {thread} ({name})\n"));
    match dump {
        Some(dump) => text.push_str(&format!("\nA dump of the process is in:\n{}\n", dump.display())),
        None => text.push_str("\nNo dump of the process could be written.\n"),
    }
    text
}

/// The starts of the file names of graphics drivers and of what Windows draws through.
const GRAPHICS_MODULES: [&str; 10] = [
    "nv", "ati", "amd", "igd", "igc", "igvk", "d3d", "dxgi", "vulkan", "opengl",
];

/// What is likely to help, going by the kind of fault and the program file it happened in.
fn advice(fault: &Fault) -> &'static str {
    let module = fault
        .module
        .as_ref()
        .and_then(|(path, _)| path.file_name())
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if GRAPHICS_MODULES.iter().any(|start| module.starts_with(start)) {
        "It happened in the graphics driver. Installing the newest driver for your graphics card often helps."
    } else if fault.code == 0xC000_0006 {
        "Windows could not read a file it needed. Check that the drive Mallet or your game is on is still connected \
         and healthy."
    } else {
        "Starting Mallet again is usually enough."
    }
}

/// The message shown before Mallet closes.
fn message(fault: &Fault, log: Option<&Path>) -> String {
    let mut text = format!(
        "Mallet crashed and has to close.\n\n{}\n\n\
         Changes since the last autosave could not be saved. Mallet offers its latest autosave copies when it starts \
         again.\n\n\
         If this keeps happening, please report it and say what you did last. Technical details:\n{}\n",
        advice(fault),
        summary(fault)
    );
    if let Some(log) = log {
        text.push_str(&format!("\nPlease attach the full report, which is in:\n{}", log.display()));
    }
    text
}

static MAIN_THREAD: AtomicU32 = AtomicU32::new(0);

/// Notes the calling thread as Mallet's main thread, for the report.
pub fn note_main_thread() {
    MAIN_THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
}

fn main_thread() -> u32 {
    MAIN_THREAD.load(Ordering::SeqCst)
}

/// Makes Mallet read a null pointer, to test the handler. Only runs when the environment
/// variable `MALLET_TEST_NATIVE_CRASH` is set.
pub fn fault_if_asked() {
    if std::env::var_os("MALLET_TEST_NATIVE_CRASH").is_some() {
        let pointer: *const u32 = std::hint::black_box(std::ptr::null());
        let value = unsafe { std::ptr::read_volatile(pointer) };
        std::hint::black_box(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_names_the_fault_and_the_module() {
        let fault = Fault {
            code: 0xC000_0005,
            address: 0x7FF0_1234,
            access: Some((0, 0x10)),
            module: Some((PathBuf::from(r"C:\Windows\System32\nvwgf2umx.dll"), 0x1234)),
        };
        assert_eq!(
            summary(&fault),
            "access violation (0xC0000005) trying to read from 0x10 in nvwgf2umx.dll at +0x1234"
        );
        let lost = Fault {
            code: 0xC000_00FD,
            address: 0x42,
            access: None,
            module: None,
        };
        assert_eq!(summary(&lost), "stack overflow (0xC00000FD) at 0x42, outside any module");
        assert!(message(&fault, Some(Path::new("crash.log"))).ends_with("the full report, which is in:\ncrash.log"));
        assert!(message(&fault, None).contains("graphics driver"));
        assert!(!message(&lost, None).contains("graphics driver"));
    }
}
