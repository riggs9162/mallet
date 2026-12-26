//! Named timings of the work Mallet does, on any thread, for debug mode's windows. While
//! debug mode is off a [`scope`] costs one read of a flag.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How many timings wait to be taken before the oldest are dropped.
const KEPT: usize = 20_000;

static SPANS: Mutex<VecDeque<Span>> = Mutex::new(VecDeque::new());

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// One finished piece of work.
#[derive(Clone, Debug)]
pub struct Span {
    pub name: &'static str,
    /// The thread's name, or `worker` for one without.
    pub thread: String,
    pub start: Instant,
    pub duration: Duration,
    /// How many other scopes of its thread it ran inside.
    pub depth: u32,
}

/// Times from its making until it is dropped.
#[must_use = "it times until it is dropped"]
pub struct Scope(Option<(&'static str, Instant, u32)>);

/// Starts timing the work called `name`, until what it returns is dropped.
pub fn scope(name: &'static str) -> Scope {
    if !super::on() {
        return Scope(None);
    }
    let depth = DEPTH.with(|depth| depth.replace(depth.get() + 1));
    Scope(Some((name, Instant::now(), depth)))
}

impl Drop for Scope {
    fn drop(&mut self) {
        let Some((name, start, depth)) = self.0.take() else {
            return;
        };
        let duration = start.elapsed();
        DEPTH.with(|current| current.set(depth));
        let span = Span {
            name,
            thread: std::thread::current().name().unwrap_or("worker").to_owned(),
            start,
            duration,
            depth,
        };
        let mut spans = SPANS.lock().unwrap_or_else(PoisonError::into_inner);
        if spans.len() == KEPT {
            spans.pop_front();
        }
        spans.push_back(span);
    }
}

/// Takes every timing finished since the last call, in the order they finished. Only the
/// performance area calls this.
pub fn take() -> Vec<Span> {
    SPANS.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect()
}
