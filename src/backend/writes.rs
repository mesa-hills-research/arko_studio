//! Saves settings in Arko's folder even after Settings closes. The app keeps
//! a separate queue for each setting and writes one value at a time per
//! queue. If the user changes a setting during a write, only the latest
//! choice waits for the next write.
//!
//! Views that display a setting use [`observe_saves`] and [`save_state`] to
//! track the value being saved, the last error, and the number of successful
//! saves across the app. Each successful save runs its callback even if
//! another write is queued.
//!
//! Views also read the setting's file off the UI thread. A read that began
//! before a save was requested or finished may return the old value. Display
//! the result only if [`Read::is_current`] returns true.

use gpui_kit::{App, AppContext as _, BorrowAppContext as _, Context, Subscription};

use super::SharedBackend;

/// A function that writes a setting through the backend off the UI thread.
pub type Write<T> = fn(&SharedBackend, T) -> Result<(), String>;

/// A callback for a successful save, for example to notify open sessions.
pub type Saved = fn(&mut App);

/// The write queue and save status for setting `T`.
struct Writes<T> {
    /// The latest queued value, its write function, and the callback to run
    /// on success.
    pending: Option<(T, Write<T>, Saved)>,
    /// The most recently requested value until all writes finish.
    latest: Option<T>,
    running: bool,
    /// The last save error. A new choice or a successful save clears it.
    error: Option<String>,
    /// The number of successful saves.
    saved: u64,
    /// A counter for [`Read`] to check. Each save request and each
    /// completed write increments it.
    changes: u64,
}

impl<T> Default for Writes<T> {
    fn default() -> Self {
        Self {
            pending: None,
            latest: None,
            running: false,
            error: None,
            saved: 0,
            changes: 0,
        }
    }
}

impl<T: 'static> gpui_kit::Global for Writes<T> {}

/// The app's current save status for setting `T`.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveState<T> {
    /// The latest choice until its save finishes.
    pub pending: Option<T>,
    /// The last save error. A new choice or a successful save clears it.
    pub error: Option<String>,
    /// The number of successful saves.
    pub saved: u64,
}

/// Returns the current save status for setting `T`.
pub fn save_state<T: Clone + 'static>(cx: &App) -> SaveState<T> {
    match cx.try_global::<Writes<T>>() {
        Some(writes) => SaveState {
            pending: writes.latest.clone(),
            error: writes.error.clone(),
            saved: writes.saved,
        },
        None => SaveState {
            pending: None,
            error: None,
            saved: 0,
        },
    }
}

/// A snapshot of the change counter when a read of the file for setting `T`
/// begins. Use it to check whether the value is still current before
/// displaying it.
#[must_use]
pub struct Read<T> {
    changes: u64,
    setting: std::marker::PhantomData<fn() -> T>,
}

/// Records the change counter when a background read of setting `T` starts.
pub fn begin_read<T: 'static>(cx: &App) -> Read<T> {
    Read {
        changes: cx
            .try_global::<Writes<T>>()
            .map_or(0, |writes| writes.changes),
        setting: std::marker::PhantomData,
    }
}

impl<T: 'static> Read<T> {
    /// Returns false if a save of `T` is pending or if one was requested
    /// or completed since the read began. Otherwise the value can be
    /// displayed.
    pub fn is_current(self, cx: &App) -> bool {
        cx.try_global::<Writes<T>>()
            .is_none_or(|writes| writes.changes == self.changes && writes.latest.is_none())
    }
}

/// Calls `changed` when the save status for setting `T` changes.
pub fn observe_saves<T: 'static, V: 'static>(
    cx: &mut Context<V>,
    changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    cx.observe_global::<Writes<T>>(changed)
}

/// Queues `value` for `write` and calls `saved` if the write succeeds. The
/// new value replaces any queued value for this setting and waits for any
/// write in progress. [`save_state`] reports the save status.
pub fn write_latest<T: Clone + Send + 'static>(
    value: T,
    write: Write<T>,
    saved: Saved,
    cx: &mut App,
) {
    cx.default_global::<Writes<T>>();
    let start = cx.update_global::<Writes<T>, _>(|writes, _| {
        writes.latest = Some(value.clone());
        writes.error = None;
        writes.changes += 1;
        writes.pending = Some((value, write, saved));
        !std::mem::replace(&mut writes.running, true)
    });
    if start {
        write_next::<T>(cx);
    }
}

fn write_next<T: Clone + Send + 'static>(cx: &mut App) {
    let Some((value, write, saved)) = cx.global_mut::<Writes<T>>().pending.take() else {
        return;
    };
    let backend = cx.global::<SharedBackend>().clone();
    let writing = cx.background_spawn(async move { write(&backend, value) });
    cx.spawn(async move |cx| {
        let result = writing.await;
        cx.update(|cx| {
            cx.update_global::<Writes<T>, _>(|writes, _| {
                writes.changes += 1;
                match &result {
                    Ok(()) => {
                        writes.saved += 1;
                        writes.error = None;
                    }
                    Err(why) => writes.error = Some(why.clone()),
                }
            });
            if result.is_ok() {
                saved(cx);
            }
            // Check after the callback because it can request another save.
            let more = cx.update_global::<Writes<T>, _>(|writes, _| {
                let more = writes.pending.is_some();
                if !more {
                    writes.running = false;
                    writes.latest = None;
                }
                more
            });
            if more {
                write_next::<T>(cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::SystemTime;

    use gpui_kit::TestAppContext;

    use super::*;
    use crate::backend::FakeBackend;

    fn backend(cx: &mut App) {
        let backend = FakeBackend::sample("/arko", SystemTime::now());
        cx.set_global(SharedBackend(Arc::new(backend)));
    }

    /// A setting that requests another save in the first save's callback.
    #[derive(Clone)]
    struct FollowedUp(u32);

    static FOLLOWED_UP: Mutex<Vec<u32>> = Mutex::new(Vec::new());

    fn write_followed_up(_: &SharedBackend, value: FollowedUp) -> Result<(), String> {
        FOLLOWED_UP.lock().unwrap().push(value.0);
        Ok(())
    }

    fn ask_once_more(cx: &mut App) {
        if FOLLOWED_UP.lock().unwrap().len() == 1 {
            write_latest(FollowedUp(2), write_followed_up, ask_once_more, cx);
        }
    }

    #[gpui_kit::test]
    fn a_save_a_follow_up_asks_for_is_written(cx: &mut TestAppContext) {
        cx.update(|cx| {
            backend(cx);
            write_latest(FollowedUp(1), write_followed_up, ask_once_more, cx);
        });
        cx.run_until_parked();
        assert_eq!(*FOLLOWED_UP.lock().unwrap(), [1, 2]);
        assert!(cx.read(save_state::<FollowedUp>).pending.is_none());
    }

    /// Each test gets a separate setting type so parallel tests don't share
    /// save state. The writes discard their values.
    #[derive(Clone)]
    struct NeverSaved;
    #[derive(Clone)]
    struct ChosenDuringRead;
    #[derive(Clone)]
    struct SavingAsReadBegins;

    fn ask<T: Clone + Send + 'static>(value: T, cx: &mut App) {
        write_latest(value, |_, _| Ok(()), |_| {}, cx);
    }

    #[gpui_kit::test]
    fn a_read_of_a_setting_never_saved_is_current(cx: &mut TestAppContext) {
        let read = cx.read(begin_read::<NeverSaved>);
        assert!(cx.read(|cx| read.is_current(cx)));
    }

    #[gpui_kit::test]
    fn a_read_begun_before_a_choice_is_out_of_date(cx: &mut TestAppContext) {
        cx.update(backend);
        let read = cx.read(begin_read::<ChosenDuringRead>);
        cx.update(|cx| ask(ChosenDuringRead, cx));
        cx.run_until_parked();
        assert!(!cx.read(|cx| read.is_current(cx)));
        let read = cx.read(begin_read::<ChosenDuringRead>);
        assert!(cx.read(|cx| read.is_current(cx)), "one begun after it is");
    }

    #[gpui_kit::test]
    fn a_read_begun_while_a_save_waits_is_out_of_date(cx: &mut TestAppContext) {
        cx.update(|cx| {
            backend(cx);
            ask(SavingAsReadBegins, cx);
        });
        let read = cx.read(begin_read::<SavingAsReadBegins>);
        let another = cx.read(begin_read::<SavingAsReadBegins>);
        assert!(!cx.read(|cx| another.is_current(cx)), "a save waits");
        cx.run_until_parked();
        assert!(!cx.read(|cx| read.is_current(cx)), "the save ended since");
    }
}
