//! Notices when game files the editor has read are saved again while it runs, so edited
//! materials, textures and hotspot `.rect` files show without restarting, and when a new
//! addon folder appears so its content can be mounted.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

use mallet_content::GameFs;

/// How often the files read so far are looked at.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// How many polls pass between looks for new addon folders. Listing `addons` is cheap, but
/// a new addon is rare and mounting it can wait a few seconds.
const ADDED_EVERY: u32 = 5;

/// A background thread watching the loose files of one mounted game. It stops once the
/// game's files are let go of or this is dropped.
pub struct ContentWatch {
    changes: Receiver<Vec<String>>,
    added: Receiver<Vec<PathBuf>>,
}

impl ContentWatch {
    /// Starts watching the loose files `filesystem` reads.
    pub fn start(filesystem: &Arc<GameFs>) -> Self {
        let (sender, changes) = mpsc::channel();
        let (added_sender, added) = mpsc::channel();
        let filesystem: Weak<GameFs> = Arc::downgrade(filesystem);
        let _ = thread::Builder::new()
            .name("mallet content watch".to_owned())
            .spawn(move || {
                let mut polls = 0u32;
                let mut reported = false;
                loop {
                    thread::sleep(POLL_INTERVAL);
                    let Some(filesystem) = filesystem.upgrade() else {
                        return;
                    };
                    let changed = filesystem.changed_files();
                    polls = polls.wrapping_add(1);
                    let new_folders = if reported || polls % ADDED_EVERY != 0 {
                        Vec::new()
                    } else {
                        filesystem.added_folders()
                    };
                    drop(filesystem);
                    if !changed.is_empty() && sender.send(changed).is_err() {
                        return;
                    }
                    if !new_folders.is_empty() {
                        reported = true;
                        if added_sender.send(new_folders).is_err() {
                            return;
                        }
                    }
                }
            });
        Self { changes, added }
    }

    /// The game paths of the files that changed since this was last asked, such as
    /// `materials/brick/brickwall001a.vtf`.
    pub fn take(&self) -> HashSet<String> {
        self.changes.try_iter().flatten().collect()
    }

    /// The folders that appeared in an `addons/*` style search path since the game was
    /// mounted, reported once per mount.
    pub fn take_added(&self) -> Vec<PathBuf> {
        self.added.try_iter().flatten().collect()
    }
}
