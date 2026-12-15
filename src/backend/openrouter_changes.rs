//! Queues changes to OpenRouter routing settings in the order Studio
//! receives them. Studio writes one change at a time even after Settings
//! closes. Each write uses the current contents of `openrouter.json` to
//! preserve changes from other windows or the terminal app.
//!
//! Each successful write notifies every window through [`OpenRouterSaved`].
//! A read that started before a change was requested or written may return
//! old settings. Display them only if [`OpenRouterRead::is_current`]
//! returns true.

use std::collections::VecDeque;

use gpui_kit::{App, AppContext as _, BorrowAppContext as _, Context, Subscription};

use super::{OpenRouterChange, OpenRouterSaved, SharedBackend};

/// The queue and current write status for OpenRouter settings.
#[derive(Default)]
struct OpenRouterChanges {
    /// Changes awaiting a write in the order requested.
    waiting: VecDeque<OpenRouterChange>,
    /// Whether a change is queued or being written.
    running: bool,
    /// The last write error. A successful write clears it.
    error: Option<String>,
    /// A counter for [`OpenRouterRead`] to check. Each request and each
    /// completed write increments it.
    changes: u64,
}

impl gpui_kit::Global for OpenRouterChanges {}

/// Queues `change` after earlier requests to update OpenRouter settings.
pub fn change_openrouter(change: OpenRouterChange, cx: &mut App) {
    cx.default_global::<OpenRouterChanges>();
    let start = cx.update_global::<OpenRouterChanges, _>(|changes, _| {
        changes.waiting.push_back(change);
        changes.changes += 1;
        !std::mem::replace(&mut changes.running, true)
    });
    if start {
        write_next(cx);
    }
}

/// Returns whether Studio has a queued or active write to OpenRouter
/// settings.
pub fn openrouter_changing(cx: &App) -> bool {
    cx.try_global::<OpenRouterChanges>()
        .is_some_and(|changes| changes.running)
}

/// Returns the last write error until a write succeeds.
pub fn openrouter_change_error(cx: &App) -> Option<String> {
    cx.try_global::<OpenRouterChanges>()?.error.clone()
}

/// A snapshot of the change counter at the start of a read. Use it to check
/// whether the OpenRouter settings are still current before displaying
/// them.
#[must_use]
pub struct OpenRouterRead {
    changes: u64,
}

/// Records the change counter when a background read of OpenRouter settings
/// starts.
pub fn begin_openrouter_read(cx: &App) -> OpenRouterRead {
    OpenRouterRead {
        changes: cx
            .try_global::<OpenRouterChanges>()
            .map_or(0, |changes| changes.changes),
    }
}

impl OpenRouterRead {
    /// Returns false if a change is pending or if one was requested or
    /// written since the read began. Otherwise the settings can be displayed.
    pub fn is_current(self, cx: &App) -> bool {
        cx.try_global::<OpenRouterChanges>()
            .is_none_or(|changes| changes.changes == self.changes && !changes.running)
    }
}

/// Calls `changed` when a write to OpenRouter settings starts or ends.
pub fn observe_openrouter_changes<V: 'static>(
    cx: &mut Context<V>,
    changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    cx.observe_global::<OpenRouterChanges>(changed)
}

fn write_next(cx: &mut App) {
    let Some(change) = cx.global_mut::<OpenRouterChanges>().waiting.pop_front() else {
        return;
    };
    let backend = cx.global::<SharedBackend>().clone();
    let writing = cx.background_spawn(async move { backend.change_openrouter(change) });
    cx.spawn(async move |cx| {
        let saved = writing.await;
        cx.update(|cx| {
            let more = cx.update_global::<OpenRouterChanges, _>(|changes, _| {
                changes.error = saved.as_ref().err().cloned();
                changes.changes += 1;
                changes.running = !changes.waiting.is_empty();
                changes.running
            });
            if let Ok(saved) = saved {
                OpenRouterSaved::publish(saved, cx);
            }
            if more {
                write_next(cx);
            }
        });
    })
    .detach();
}
