//! Says why a file could not be used in words that do not need a programmer.

use std::io;

/// Windows' numbers for a file that another program has open, and for one it has locked.
#[cfg(windows)]
const IN_USE: [i32; 2] = [32, 33];

/// Why reading, writing or starting a file failed and what to do about it, with the
/// system's own words last so that a report still carries them.
///
/// Errors Mallet words itself, and those with no known advice, are returned as they are.
/// The kind and the number decide, never the text, since Windows translates that.
pub fn plain_io_error(error: &io::Error) -> String {
    if error.get_ref().is_some() {
        return error.to_string();
    }
    match advice(error) {
        Some(advice) => format!("{advice} [{error}]"),
        None => error.to_string(),
    }
}

fn advice(error: &io::Error) -> Option<&'static str> {
    use io::ErrorKind;

    #[cfg(windows)]
    if error.raw_os_error().is_some_and(|code| IN_USE.contains(&code)) {
        return Some("another program is using it; close that program, such as the game or a compiler, and try again");
    }
    Some(match error.kind() {
        ErrorKind::NotFound => "it is not there; it may have been moved, renamed or deleted",
        ErrorKind::PermissionDenied => {
            "the system does not allow it; check that the file is not read-only, that your account may use the folder \
             and that no antivirus program blocks Mallet"
        }
        ErrorKind::StorageFull => "the drive is full; free some space and try again",
        ErrorKind::QuotaExceeded => "your account has used up its space on this drive; free some and try again",
        ErrorKind::ReadOnlyFilesystem => "the drive can only be read; choose a folder on another drive",
        ErrorKind::ResourceBusy | ErrorKind::ExecutableFileBusy => {
            "another program is using it; close that program and try again"
        }
        ErrorKind::IsADirectory => "it is a folder, not a file",
        ErrorKind::NotADirectory => "part of the path is a file, not a folder",
        ErrorKind::InvalidFilename => {
            "the system does not allow this name; use a shorter one without special characters"
        }
        ErrorKind::BrokenPipe => "the program at the other end quit",
        ErrorKind::OutOfMemory => "the computer is out of memory; close some programs and try again",
        _ => return None,
    })
}
