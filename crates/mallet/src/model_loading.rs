//! Prop models loading on background threads, so a map opens at once and its props turn
//! from boxes into their models as they arrive.
//!
//! [`ModelLoads`] runs the threads and hands back what they loaded. [`ModelCache`] holds
//! every model loaded so far and knows which are still on their way, which is how a scene
//! tells a prop that waits for its model from one whose model cannot be shown.

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

use mallet_content::{parallel_map, MaterialLoader, Model, ModelDetails};

use crate::scene::split_variant_key;

/// The most threads that load models at once.
const MAX_LOADING_THREADS: usize = 16;

/// Loaded prop models by [`crate::scene::model_key`]; `None` when a model could not be
/// loaded. A key it does not hold is either on its way or was never asked for, which
/// [`ModelCache::is_loading`] tells apart.
#[derive(Default)]
pub struct ModelCache {
    loaded: HashMap<String, Option<Arc<Model>>>,
    /// The models on their way, each with the number of the load that brings it.
    loading: HashMap<String, u64>,
    generation: u64,
}

impl Deref for ModelCache {
    type Target = HashMap<String, Option<Arc<Model>>>;

    fn deref(&self) -> &Self::Target {
        &self.loaded
    }
}

impl<const N: usize> From<[(String, Option<Arc<Model>>); N]> for ModelCache {
    fn from(models: [(String, Option<Arc<Model>>); N]) -> Self {
        Self {
            loaded: HashMap::from(models),
            ..Self::default()
        }
    }
}

impl ModelCache {
    /// How many models are still on their way.
    pub fn loading(&self) -> usize {
        self.loading.len()
    }

    /// Whether the model `key` is still on its way.
    pub fn is_loading(&self, key: &str) -> bool {
        self.loading.contains_key(key)
    }

    /// Changes whenever a model that was on its way has arrived, so a scene knows when to
    /// look for props that waited for one.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Notes that load number `load` brings the model `key`. One that was on its way
    /// before is no longer waited for.
    pub fn expect(&mut self, key: String, load: u64) {
        self.loaded.remove(&key);
        self.loading.insert(key, load);
    }

    /// Keeps the model `key`, or that it could not be loaded.
    pub fn insert(&mut self, key: String, model: Option<Arc<Model>>) {
        self.loading.remove(&key);
        self.loaded.insert(key, model);
        self.generation += 1;
    }

    /// Whether what load number `load` brought for `key` is still wanted: its files may
    /// have changed since, or the game with them.
    fn wants(&self, key: &str, load: u64) -> bool {
        self.loading.get(key) == Some(&load)
    }

    /// Drops the models whose key `gone` accepts, loaded or on their way. Returns whether
    /// there were any.
    pub fn forget(&mut self, gone: impl Fn(&str) -> bool) -> bool {
        let before = self.loaded.len() + self.loading.len();
        self.loaded.retain(|key, _| !gone(key));
        self.loading.retain(|key, _| !gone(key));
        self.loaded.len() + self.loading.len() != before
    }

    /// Drops every model, loaded or on its way.
    pub fn clear(&mut self) {
        self.loaded.clear();
        self.loading.clear();
    }
}

/// What loading one model gave: the model and what it has, or why it cannot be shown.
pub type LoadedModel = Result<(Model, ModelDetails), String>;

/// A model a background thread loaded.
struct Arrival {
    key: String,
    load: u64,
    result: LoadedModel,
}

/// The background threads that load models.
pub struct ModelLoads {
    sender: mpsc::Sender<Arrival>,
    receiver: mpsc::Receiver<Arrival>,
    loads: u64,
}

impl Default for ModelLoads {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            loads: 0,
        }
    }
}

impl ModelLoads {
    /// Starts loading the models `keys` on background threads and notes them in `models`
    /// as being on their way. Without a thread to load on they are loaded here instead.
    pub fn start(&mut self, keys: Vec<String>, loader: &MaterialLoader, models: &mut ModelCache) {
        if keys.is_empty() {
            return;
        }
        self.loads += 1;
        let load = self.loads;
        for key in &keys {
            models.expect(key.clone(), load);
        }
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        let threads = cores.saturating_sub(1).clamp(1, MAX_LOADING_THREADS).min(keys.len());
        let keys = Arc::new(keys);
        let next = Arc::new(AtomicUsize::new(0));
        let mut started = 0;
        for _ in 0..threads {
            let (keys, next) = (Arc::clone(&keys), Arc::clone(&next));
            let (loader, sender) = (loader.clone(), self.sender.clone());
            let spawned = std::thread::Builder::new()
                .name("mallet models".to_owned())
                .spawn(move || load_all(&keys, &next, &loader, load, &sender));
            started += usize::from(spawned.is_ok());
        }
        if started == 0 {
            load_all(&keys, &next, loader, load, &self.sender);
        }
    }

    /// The next model that has arrived and is still wanted, waiting for one until
    /// `deadline`, and not at all once that has passed.
    pub fn next(&self, models: &ModelCache, deadline: Instant) -> Option<(String, LoadedModel)> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let arrival = if left.is_zero() || models.loading() == 0 {
                self.receiver.try_recv().ok()?
            } else {
                self.receiver.recv_timeout(left).ok()?
            };
            if models.wants(&arrival.key, arrival.load) {
                return Some((arrival.key, arrival.result));
            }
        }
    }
}

/// Loads the models of `keys` that no other thread has taken yet, one after another, until
/// none is left or nobody waits for them any more.
fn load_all(keys: &[String], next: &AtomicUsize, loader: &MaterialLoader, load: u64, sender: &mpsc::Sender<Arrival>) {
    while let Some(key) = keys.get(next.fetch_add(1, Ordering::Relaxed)) {
        let _time = crate::debug::timing::scope("load model");
        let arrival = Arrival {
            key: key.clone(),
            load,
            result: load_one(loader, key),
        };
        if sender.send(arrival).is_err() {
            return;
        }
    }
}

/// Loads the model `key` in the look the key names.
fn load_one(loader: &MaterialLoader, key: &str) -> LoadedModel {
    let (path, variant) = split_variant_key(key);
    loader.model_variant(path, variant)
}

/// Loads the models `keys` on every processor core and waits for all of them.
pub fn load_now(keys: &[String], loader: &MaterialLoader) -> Vec<LoadedModel> {
    parallel_map(keys, |key| load_one(loader, key))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::tools::test_game::TestGame;

    #[test]
    fn models_arrive_once_and_only_while_they_are_wanted() {
        let game = TestGame::new("model-loads");
        let editor = game.editor();
        let loader = editor.materials.as_ref().unwrap().loader();
        let mut models = ModelCache::default();
        let mut loads = ModelLoads::default();
        let keys: Vec<String> = (0..40).map(|number| format!("models/missing{number}.mdl")).collect();
        loads.start(keys.clone(), &loader, &mut models);
        assert_eq!(models.loading(), 40);
        assert!(models.forget(|key| key == keys[0]), "a model on its way can be forgotten");
        loads.start(vec![keys[1].clone()], &loader, &mut models);
        assert_eq!(models.loading(), 39, "asking again does not count twice");
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut arrived = Vec::new();
        while let Some((key, loaded)) = loads.next(&models, deadline) {
            assert!(loaded.is_err(), "the game has no such model");
            models.insert(key.clone(), None);
            arrived.push(key);
        }
        arrived.sort();
        let mut wanted = keys[1..].to_vec();
        wanted.sort();
        assert_eq!(arrived, wanted, "each wanted model arrives once and the forgotten one never");
        assert_eq!(models.loading(), 0);
        assert_eq!(models.len(), 39);
    }
}
