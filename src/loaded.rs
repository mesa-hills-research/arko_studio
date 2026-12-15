//! Loads values by key off the UI thread, for example the models
//! available in a folder. The last value stays visible during a new load.
//! Only the current load can replace it.

use std::sync::atomic::{AtomicU64, Ordering};

/// Numbers the loads of every [`Loaded`], so a token matches only the
/// loader that made it.
static LOADS: AtomicU64 = AtomicU64::new(1);

/// The last value loaded for a key and any load in progress.
pub struct Loaded<K, V, T = gpui_kit::Task<()>> {
    /// What was loaded last, and the key it was loaded for.
    shown: Option<(K, V)>,
    /// The displayed value may be stale after a change to its inputs or a
    /// request to reload its key.
    stale: bool,
    running: Option<Running<K, T>>,
}

struct Running<K, T> {
    key: K,
    id: u64,
    /// Dropping it stops the load, since a dropped gpui task is cancelled.
    _task: T,
}

/// A token returned by a task with its result. Only [`Loaded::start`]
/// creates it and [`Loaded::finish`] consumes it.
#[must_use]
pub struct Load<K> {
    key: K,
    id: u64,
}

impl<K, V, T> Default for Loaded<K, V, T> {
    fn default() -> Self {
        Self {
            shown: None,
            stale: false,
            running: None,
        }
    }
}

impl<K: Clone + PartialEq, V, T> Loaded<K, V, T> {
    /// Returns the last value loaded for any key. It stays visible during
    /// the next load.
    pub fn shown(&self) -> Option<&V> {
        self.shown.as_ref().map(|(_, value)| value)
    }

    /// Requests `key` and cancels any load for a different key. Returns
    /// true if a load should start because none is running for `key` and
    /// the displayed value is missing, stale, or for another key.
    pub fn want(&mut self, key: &K) -> bool {
        if self
            .running
            .as_ref()
            .is_some_and(|running| running.key != *key)
        {
            self.running = None;
        }
        self.running.is_none()
            && (self.stale || self.shown.as_ref().is_none_or(|(shown, _)| shown != key))
    }

    /// Replaces any current load with the task `spawn` creates for `key`.
    /// The task passes its result and token to [`finish`](Self::finish).
    /// Reloading the displayed key marks the value stale until the result
    /// arrives.
    pub fn start(&mut self, key: K, spawn: impl FnOnce(Load<K>) -> T) {
        let id = LOADS.fetch_add(1, Ordering::Relaxed);
        if self.shown.as_ref().is_some_and(|(shown, _)| *shown == key) {
            self.stale = true;
        }
        self.running = None;
        let task = spawn(Load {
            key: key.clone(),
            id,
        });
        self.running = Some(Running {
            key,
            id,
            _task: task,
        });
    }

    /// Displays the result for the key of `load` if the load is still
    /// current. Otherwise discards the result. Returns true if the result
    /// was displayed.
    pub fn finish(&mut self, load: Load<K>, value: V) -> bool {
        if self
            .running
            .as_ref()
            .is_none_or(|running| running.id != load.id)
        {
            return false;
        }
        self.running = None;
        self.shown = Some((load.key, value));
        self.stale = false;
        true
    }

    /// Marks the displayed value stale and keeps it visible until its key
    /// reloads. Cancels any running load because it started before the
    /// change.
    pub fn mark_stale(&mut self) {
        self.running = None;
        self.stale = self.shown.is_some();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Folders = Loaded<&'static str, &'static str, ()>;

    /// Starts a load of `key` and gives back its token.
    fn start(loaded: &mut Folders, key: &'static str) -> Load<&'static str> {
        let mut token = None;
        loaded.start(key, |load| token = Some(load));
        token.unwrap()
    }

    #[test]
    fn a_result_shows_for_the_key_it_was_loaded_for() {
        let mut loaded = Folders::default();
        assert!(loaded.want(&"a"));
        let load = start(&mut loaded, "a");
        assert!(!loaded.want(&"a"), "a load for it runs");
        assert!(loaded.finish(load, "a's"));
        assert_eq!(loaded.shown(), Some(&"a's"));
        assert!(!loaded.want(&"a"), "it's loaded");
        assert!(loaded.want(&"b"), "another key isn't");
    }

    #[test]
    fn the_value_shown_stays_while_another_key_loads() {
        let mut loaded = Folders::default();
        let load = start(&mut loaded, "a");
        loaded.finish(load, "a's");
        assert!(loaded.want(&"b"));
        let load = start(&mut loaded, "b");
        assert_eq!(loaded.shown(), Some(&"a's"));
        assert!(loaded.finish(load, "b's"));
        assert_eq!(loaded.shown(), Some(&"b's"));
    }

    #[test]
    fn results_arriving_out_of_order_show_only_the_latest() {
        let mut loaded = Folders::default();
        let first = start(&mut loaded, "a");
        let second = start(&mut loaded, "b");
        assert!(loaded.finish(second, "b's"));
        assert!(!loaded.finish(first, "a's"));
        assert_eq!(loaded.shown(), Some(&"b's"));
        assert!(loaded.want(&"a"), "a's result was dropped");
    }

    #[test]
    fn going_back_to_the_key_shown_stops_the_load_for_the_other() {
        let mut loaded = Folders::default();
        let load = start(&mut loaded, "a");
        loaded.finish(load, "a's");
        assert!(loaded.want(&"b"));
        let other = start(&mut loaded, "b");
        assert!(!loaded.want(&"a"), "a is shown and up to date");
        assert!(!loaded.finish(other, "b's"), "b's load stopped");
        assert_eq!(loaded.shown(), Some(&"a's"));
    }

    #[test]
    fn a_reload_stopped_by_another_key_runs_again_when_the_key_comes_back() {
        let mut loaded = Folders::default();
        let load = start(&mut loaded, "a");
        loaded.finish(load, "a's");
        // Request b before a finishes reloading.
        let reload = start(&mut loaded, "a");
        assert!(loaded.want(&"b"));
        assert!(!loaded.finish(reload, "a's again"));
        let other = start(&mut loaded, "b");
        // Returning to a requires a fresh reload because we discarded the
        // earlier result.
        assert!(loaded.want(&"a"));
        assert!(!loaded.finish(other, "b's"));
        let reload = start(&mut loaded, "a");
        assert!(loaded.finish(reload, "a's again"));
        assert_eq!(loaded.shown(), Some(&"a's again"));
        assert!(!loaded.want(&"a"));
    }

    #[test]
    fn a_change_during_a_load_stops_it_and_the_next_want_loads_again() {
        let mut loaded = Folders::default();
        let load = start(&mut loaded, "a");
        loaded.finish(load, "a's");
        let reload = start(&mut loaded, "a");
        loaded.mark_stale();
        assert!(!loaded.finish(reload, "from before the change"));
        assert_eq!(loaded.shown(), Some(&"a's"), "the value shown stays");
        assert!(loaded.want(&"a"));
        let reload = start(&mut loaded, "a");
        assert!(loaded.finish(reload, "from after it"));
        assert!(!loaded.want(&"a"));
    }

    #[test]
    fn a_change_with_nothing_shown_stops_the_load_and_marks_nothing() {
        let mut loaded = Folders::default();
        let load = start(&mut loaded, "a");
        loaded.mark_stale();
        assert!(!loaded.finish(load, "a's"));
        assert!(loaded.want(&"a"));
        let load = start(&mut loaded, "a");
        assert!(loaded.finish(load, "a's"));
        assert!(!loaded.want(&"a"));
    }

    #[test]
    fn a_token_from_another_loader_is_ignored() {
        let mut one = Folders::default();
        let mut other = Folders::default();
        let ours = start(&mut one, "a");
        let theirs = start(&mut other, "a");
        assert!(!one.finish(theirs, "theirs"));
        assert_eq!(one.shown(), None);
        assert!(one.finish(ours, "ours"), "its own load still runs");
    }

    #[test]
    fn a_failed_load_shows_its_failure_and_is_not_wanted_again() {
        let mut loaded = Loaded::<&str, Result<&str, &str>, ()>::default();
        let mut token = None;
        loaded.start("a", |load| token = Some(load));
        assert!(loaded.finish(token.unwrap(), Err("unreadable")));
        assert_eq!(loaded.shown(), Some(&Err("unreadable")));
        assert!(!loaded.want(&"a"));
    }
}
