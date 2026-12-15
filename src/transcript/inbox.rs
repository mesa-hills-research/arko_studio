//! The inbox collects feed history and updates off the UI thread as they
//! arrive. The transcript applies them together on its next frame or after a
//! short delay if the view isn't drawn.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use arko::remote::{Activity, Feed, Snapshot, Update};
use gpui_kit::{AppContext as _, Context, Task};
use tokio::sync::Notify;

use super::TranscriptView;

/// Feed data received since the transcript last drew.
#[derive(Default)]
pub(crate) struct Pending {
    /// The initial history snapshot. It arrives once at subscription time
    /// before any updates.
    pub snapshot: Option<Snapshot>,
    pub updates: Vec<Update>,
    /// Activity at the latest `Update::Activity`. The update itself carries
    /// no activity data.
    pub activity: Option<Activity>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.snapshot.is_none() && self.updates.is_empty() && self.activity.is_none()
    }

    /// Adds `update` and merges appended text into the previous update when
    /// possible.
    fn push(&mut self, update: Update) {
        if let Update::Append { id, text } = &update
            && let Some(last) = self.updates.last_mut()
        {
            match last {
                Update::Append {
                    id: last_id,
                    text: last_text,
                } if last_id == id => {
                    last_text.push_str(text);
                    return;
                }
                Update::Item(item) | Update::Change(item) if item.id == *id => {
                    item.text.push_str(text);
                    return;
                }
                _ => {}
            }
        }
        self.updates.push(update);
    }
}

/// The maximum wait for a frame before an off-screen transcript applies
/// pending updates.
pub(super) const CATCH_UP: Duration = Duration::from_millis(500);

/// A transcript's subscription to a feed.
pub(crate) struct Inbox {
    pending: Arc<Mutex<Pending>>,
    _drain: Task<()>,
    _wake: Task<()>,
    _catch_up: Task<()>,
}

impl Inbox {
    /// Subscribes to `feed` and collects the initial history followed by
    /// updates. The inbox requests one redraw per batch of pending updates
    /// unless none affect the transcript ([`TranscriptView::updates_came`]).
    /// Subscribing also runs on a background thread because it copies the
    /// history under the feed lock.
    ///
    /// If the transcript hasn't drawn within [`CATCH_UP`], it applies the
    /// updates then. Updating the model is quick and keeps the next visible
    /// frame from having to process a long backlog.
    pub fn subscribe(feed: &Feed, cx: &mut Context<TranscriptView>) -> Self {
        let pending = Arc::new(Mutex::new(Pending::default()));
        // An empty inbox wakes two tasks when updates arrive. One requests a
        // frame and the other catches up if no frame arrives.
        let notify = Arc::new(Notify::new());
        let catch_up = Arc::new(Notify::new());
        let drain = cx.background_spawn({
            let pending = pending.clone();
            let notify = notify.clone();
            let catch_up = catch_up.clone();
            let feed = feed.clone();
            async move {
                let (snapshot, mut batches) = feed.subscribe_batched();
                pending.lock().unwrap_or_else(|p| p.into_inner()).snapshot = Some(snapshot);
                notify.notify_one();
                catch_up.notify_one();
                while let Some(batch) = batches.next().await {
                    let activity = batch
                        .iter()
                        .any(|update| matches!(update, Update::Activity))
                        .then(|| feed.activity());
                    let wake = {
                        let mut pending = pending.lock().unwrap_or_else(|p| p.into_inner());
                        let was_empty = pending.is_empty();
                        for update in batch {
                            if !matches!(update, Update::Activity) {
                                pending.push(update);
                            }
                        }
                        if activity.is_some() {
                            pending.activity = activity;
                        }
                        was_empty && !pending.is_empty()
                    };
                    // Wake the tasks only once. The frame takes all updates
                    // received in the meantime.
                    if wake {
                        notify.notify_one();
                        catch_up.notify_one();
                    }
                }
            }
        });
        let wake = cx.spawn(async move |this, cx| {
            loop {
                notify.notified().await;
                if this.update(cx, |this, cx| this.updates_came(cx)).is_err() {
                    break;
                }
            }
        });
        let catch_up = cx.spawn(async move |this, cx| {
            loop {
                catch_up.notified().await;
                let Ok(drawn) = this.read_with(cx, |this, _| this.renders) else {
                    break;
                };
                cx.background_executor().timer(CATCH_UP).await;
                let caught_up = this.update(cx, |this, cx| {
                    if this.renders == drawn && this.apply_pending(cx) {
                        cx.notify();
                    }
                });
                if caught_up.is_err() {
                    break;
                }
            }
        });
        Self {
            pending,
            _drain: drain,
            _wake: wake,
            _catch_up: catch_up,
        }
    }

    /// Takes what came since the last call.
    pub fn take(&self) -> Pending {
        std::mem::take(&mut *self.pending.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Drops the pending data if `unused` finds no change for the
    /// transcript. Returns whether the data was dropped.
    pub fn drop_unused(&self, unused: impl FnOnce(&Pending) -> bool) -> bool {
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let drop = unused(&pending);
        if drop {
            *pending = Pending::default();
        }
        drop
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arko::remote::{Item, Kind};

    #[test]
    fn text_appended_while_waiting_joins_the_update_before() {
        let mut pending = Pending::default();
        let mut item = Item::new(Kind::Text, "a");
        item.id = 1;
        pending.push(Update::Item(item));
        pending.push(Update::Append {
            id: 1,
            text: "b".into(),
        });
        pending.push(Update::Append {
            id: 2,
            text: "c".into(),
        });
        pending.push(Update::Append {
            id: 2,
            text: "d".into(),
        });
        assert_eq!(pending.updates.len(), 2);
        assert!(matches!(&pending.updates[0], Update::Item(item) if item.text == "ab"));
        assert!(matches!(&pending.updates[1], Update::Append { id: 2, text } if text == "cd"));
    }
}
