//! The compile queue: the compile that is running, the ones waiting for their turn, and the
//! results of the ones before it. Only one compile runs at a time, as each uses every core
//! and may write the same files.

use std::collections::VecDeque;

use super::runner::{CompileJob, CompileRequest};

/// How many ended compiles are kept to look back at, besides the latest.
const KEPT: usize = 20;

/// A compile that waits for its turn.
pub struct WaitingCompile {
    pub id: u64,
    pub request: CompileRequest,
}

/// Every compile of this session that is running, waiting or still kept. Each has an id of
/// its own, which it keeps from the moment it is asked for.
#[derive(Default)]
pub struct CompileQueue {
    last_id: u64,
    current: Option<CompileJob>,
    waiting: VecDeque<WaitingCompile>,
    finished: VecDeque<CompileJob>,
}

impl CompileQueue {
    /// Puts a compile at the end of the queue, or in front of it when `first` is set, and
    /// returns its id. A waiting compile of the same map with the same preset is brought up
    /// to date in its place instead, as compiling the older state first would be of no use.
    pub fn add(&mut self, request: CompileRequest, first: bool) -> u64 {
        let same = |waiting: &&mut WaitingCompile| {
            waiting.request.file == request.file && waiting.request.preset == request.preset
        };
        if let Some(waiting) = self.waiting.iter_mut().find(same) {
            waiting.request = request;
            return waiting.id;
        }
        self.last_id += 1;
        let waiting = WaitingCompile {
            id: self.last_id,
            request,
        };
        if first {
            self.waiting.push_front(waiting);
        } else {
            self.waiting.push_back(waiting);
        }
        self.last_id
    }

    /// Starts the next waiting compile when none is running and the end of the last one has
    /// been dealt with. Returns the job that was started.
    pub fn start_next(&mut self) -> Option<&CompileJob> {
        if self.current.as_ref().is_some_and(|job| !job.lock().handled) {
            return None;
        }
        let WaitingCompile { id, request } = self.waiting.pop_front()?;
        if let Some(ended) = self.current.take() {
            self.finished.push_front(ended);
            self.finished.truncate(KEPT);
        }
        Some(self.current.insert(CompileJob::start(id, request)))
    }

    /// The running compile, or the latest one that ended.
    pub fn current(&self) -> Option<&CompileJob> {
        self.current.as_ref()
    }

    pub fn is_running(&self) -> bool {
        self.current.as_ref().is_some_and(CompileJob::is_running)
    }

    /// The compiles that wait, next first.
    pub fn waiting(&self) -> impl ExactSizeIterator<Item = &WaitingCompile> {
        self.waiting.iter()
    }

    /// The compiles that ended before the current one, latest first.
    pub fn finished(&self) -> impl Iterator<Item = &CompileJob> {
        self.finished.iter()
    }

    /// The compile with an id, when it has started and is still kept.
    pub fn job(&self, id: u64) -> Option<&CompileJob> {
        self.current.iter().chain(&self.finished).find(|job| job.id() == id)
    }

    /// How far back in the queue a compile waits: 1 is next.
    pub fn place(&self, id: u64) -> Option<usize> {
        self.waiting
            .iter()
            .position(|waiting| waiting.id == id)
            .map(|index| index + 1)
    }

    /// Whether a compile waits, runs or has ended without the editor having reacted yet.
    pub fn is_pending(&self, id: u64) -> bool {
        self.place(id).is_some() || self.job(id).is_some_and(|job| !job.lock().handled)
    }

    /// Takes a waiting compile out of the queue. Returns whether it was there.
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.waiting.len();
        self.waiting.retain(|waiting| waiting.id != id);
        self.waiting.len() != before
    }

    /// Moves a waiting compile one place forward, or back.
    pub fn shift(&mut self, id: u64, forward: bool) {
        let Some(index) = self.waiting.iter().position(|waiting| waiting.id == id) else {
            return;
        };
        let other = if forward { index.checked_sub(1) } else { Some(index + 1) };
        if let Some(other) = other.filter(|other| *other < self.waiting.len()) {
            self.waiting.swap(index, other);
        }
    }

    /// Takes every waiting compile out of the queue and returns how many there were.
    pub fn clear_waiting(&mut self) -> usize {
        let count = self.waiting.len();
        self.waiting.clear();
        count
    }

    /// Forgets the compiles that ended before the current one.
    pub fn clear_finished(&mut self) {
        self.finished.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::compile::{Action, CommandLine, Outcome, PlannedStep, StepKind};

    fn request(map: &str, preset: &str, script: &str) -> CompileRequest {
        let (program, flag) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
        CompileRequest {
            file: PathBuf::from(format!("{map}.vmf")),
            map: map.to_owned(),
            preset: preset.to_owned(),
            steps: vec![PlannedStep {
                title: "step".to_owned(),
                kind: StepKind::Custom,
                action: Action::Run(CommandLine {
                    program: PathBuf::from(program),
                    args: vec![flag.to_owned(), script.to_owned()],
                    working_dir: std::env::temp_dir(),
                }),
                continue_on_error: false,
            }],
            copy: None,
            pointfile: PathBuf::from("none.lin"),
            low_priority: false,
            max_lines: 1000,
            notes: Vec::new(),
            environment: Vec::new(),
        }
    }

    fn finish(queue: &CompileQueue) -> Option<Outcome> {
        let deadline = Instant::now() + Duration::from_secs(20);
        while queue.is_running() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let mut state = queue.current()?.lock();
        state.handled = true;
        state.outcome.clone()
    }

    #[test]
    fn a_failed_compile_leaves_the_rest_to_run_and_stays_readable() {
        let mut queue = CompileQueue::default();
        let first = queue.add(request("a", "Fast", "exit 3"), false);
        assert_eq!(queue.start_next().map(CompileJob::id), Some(first));
        let second = queue.add(request("b", "Fast", "echo done"), false);
        assert!(queue.start_next().is_none(), "the first has not been dealt with");
        assert_eq!(queue.place(second), Some(1));
        assert!(matches!(finish(&queue), Some(Outcome::Failed(_))));
        assert_eq!(queue.start_next().map(CompileJob::id), Some(second));
        assert_eq!(finish(&queue), Some(Outcome::Succeeded));
        assert_eq!(queue.job(first).unwrap().lock().errors(), 1);
        assert!(!queue.is_pending(first) && !queue.is_pending(second));
    }

    #[test]
    fn asking_twice_for_the_same_compile_updates_the_waiting_one() {
        let mut queue = CompileQueue::default();
        let first = queue.add(request("a", "Fast", "old"), false);
        let other = queue.add(request("a", "Final", "x"), false);
        assert_eq!(queue.add(request("a", "Fast", "new"), false), first);
        assert_eq!(queue.waiting().len(), 2);
        let Action::Run(command) = &queue.waiting().next().unwrap().request.steps[0].action else {
            panic!("the step runs a program");
        };
        assert_eq!(command.args[1], "new");
        queue.shift(other, true);
        queue.shift(other, true);
        assert_eq!((queue.place(other), queue.place(first)), (Some(1), Some(2)));
        let urgent = queue.add(request("c", "Leak check", "x"), true);
        assert_eq!(queue.place(urgent), Some(1));
        assert!(queue.remove(other) && !queue.remove(other));
        assert_eq!(queue.clear_waiting(), 2);
    }

    #[test]
    fn a_waiting_copy_is_written_only_when_its_turn_comes() {
        let folder = std::env::temp_dir().join(format!("mallet-queue-{}", std::process::id()));
        let copy = folder.join("inner").join("a.vmf");
        let mut queue = CompileQueue::default();
        let mut waiting = request("a", "Fast", "echo done");
        waiting.copy = Some((copy.clone(), b"world".to_vec()));
        queue.add(waiting, false);
        assert!(!copy.exists());
        queue.start_next();
        assert_eq!(finish(&queue), Some(Outcome::Succeeded));
        assert_eq!(std::fs::read(&copy).unwrap(), b"world");

        let mut blocked = request("b", "Fast", "echo done");
        blocked.copy = Some((copy.join("b.vmf"), Vec::new()));
        queue.add(blocked, false);
        queue.start_next();
        assert!(matches!(finish(&queue), Some(Outcome::Failed(_))));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
