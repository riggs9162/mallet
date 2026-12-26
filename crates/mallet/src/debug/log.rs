//! Debug mode's log: what Mallet and the libraries under it, wgpu among them, have to say.
//! The latest entries are always kept, so turning debug mode on shows what led up to it;
//! they only go to the terminal while it is on.

use std::collections::{HashSet, VecDeque};
use std::io::Write;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub use log::Level;

/// How many entries are kept.
const KEPT: usize = 2000;
/// How many different messages libraries can log before the rest are left out, so messages
/// that never repeat exactly cannot fill the memory.
const SAID_KEPT: usize = 5000;

static ENTRIES: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
/// What libraries have said so far, so each message is taken in once: wgpu repeats some for
/// every window it sets up.
static SAID: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

/// One line of the log.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Counts up from 0, so a reader can tell which entries are new.
    pub number: u64,
    /// Time since Mallet started.
    pub at: Duration,
    pub level: Level,
    /// The part of Mallet, or the library, it comes from.
    pub source: String,
    pub text: String,
}

/// Takes the messages libraries send through the `log` crate, each different one once.
struct Libraries;

impl log::Log for Libraries {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let text = record.args().to_string();
        let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
        let new = said.len() < SAID_KEPT && said.insert(text.clone());
        drop(said);
        if new {
            add(record.level(), record.target(), text);
        }
    }

    fn flush(&self) {}
}

/// Starts taking in what libraries log: warnings and errors, or with `verbose` also what
/// they note along the way.
pub fn install(verbose: bool) {
    LazyLock::force(&STARTED);
    if log::set_logger(&Libraries).is_ok() {
        log::set_max_level(if verbose { log::LevelFilter::Info } else { log::LevelFilter::Warn });
    }
}

/// Notes something that happened.
pub fn info(source: &str, text: impl Into<String>) {
    add(Level::Info, source, text.into());
}

/// Notes something that went wrong without stopping what was being done.
pub fn warn(source: &str, text: impl Into<String>) {
    add(Level::Warn, source, text.into());
}

/// Notes something that failed.
pub fn error(source: &str, text: impl Into<String>) {
    add(Level::Error, source, text.into());
}

/// Adds an entry and, while debug mode is on, prints it. A terminal that is gone is no
/// reason to stop, so printing may fail.
fn add(level: Level, source: &str, text: String) {
    let at = STARTED.elapsed();
    if super::on() {
        let seconds = at.as_secs_f64();
        let _ = writeln!(std::io::stderr(), "[{seconds:9.3}] {level:<5} {source}: {text}");
    }
    let mut entries = ENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
    let number = entries.back().map_or(0, |entry| entry.number + 1);
    if entries.len() == KEPT {
        entries.pop_front();
    }
    entries.push_back(Entry {
        number,
        at,
        level,
        source: source.to_owned(),
        text,
    });
}

/// The kept entries numbered `from` and up, oldest first.
pub fn since(from: u64) -> Vec<Entry> {
    let entries = ENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
    let skip = entries.partition_point(|entry| entry.number < from);
    entries.iter().skip(skip).cloned().collect()
}
