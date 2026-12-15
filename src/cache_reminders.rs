//! Cache reminders notify users before an idle session's prompt cache
//! expires. Enable them in Settings › Notifications › Cache reminders.
//! Caches that last at least 15 minutes get a brief reminder five minutes
//! before expiry. With one minute left, a persistent reminder shows a
//! live countdown, the cost of each choice, and a Refresh button to keep
//! the cache warm. If a question is pending, it explains that answering
//! keeps the cache warm instead.
//!
//! Each idle period gets at most one pair of reminders. Sessions
//! untouched for an hour when the idle period begins get none. When the
//! app is in the background it also posts system notifications.

use std::collections::HashMap;
use std::time::Duration;

use arko::cache_timer::{
    CacheTimer, EARLY_FROM_LIFETIME, EARLY_MS, FINAL_MS, answer_choices, expiry_cost, headline,
    refresh_choices, requests_run,
};
use arko::remote::CacheStatus;
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::figures::{self, clock};
use crate::live::{LiveEvent, LiveSession};
use crate::notify::SessionLink;
use crate::status_bar::{Clock, tabular_figures};
use crate::{notify, prefs};

/// The maximum delay between checks. Timers pause while the computer
/// sleeps but cache lifetimes don't. An overdue reminder appears within
/// this interval after wakeup.
pub const RECHECK_MS: i64 = 30_000;
/// The inactivity threshold at the start of an idle period. Sessions
/// untouched for this long get no reminders.
pub const UNTOUCHED_MS: i64 = 60 * 60_000;

/// The reminders an idle period has had.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sent {
    pub early: bool,
    pub last: bool,
}

/// What to do about a session's cache now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// The first reminder.
    Early,
    /// The final reminder stays until the cache expires.
    Last,
    /// Remove the last reminder when the cache expires.
    Lapsed,
    /// Withdraw reminders if keep-warm will refresh the cache in time.
    /// Treat them as unsent so they can reappear if keep-warm stops
    /// before the refresh.
    Withdrawn,
}

/// Determines which reminder is due for `cache` at `now` (Unix
/// milliseconds) and how long to wait before checking again. Returns
/// nothing if reminders are off, the lifetime is unknown, or requests are
/// running. Each request refreshes the cache (see [`requests_run`]).
///
/// If keep-warm will refresh the cache at `refresh_at` before expiry
/// ([`kept_warm`]), withdraws any visible reminders. Suppresses new
/// reminders if an hour or more passed between the user's last
/// interaction (`touched_at`) and the latest cache refresh.
pub fn plan(
    cache: &CacheStatus,
    requests_run: bool,
    refresh_at: Option<i64>,
    touched_at: i64,
    sent: Sent,
    enabled: bool,
    now: i64,
) -> (Option<Due>, Option<i64>) {
    if requests_run || !enabled {
        return (None, None);
    }
    let Some(expires) = cache.expires_at() else {
        return (None, None);
    };
    if now >= expires {
        return (sent.last.then_some(Due::Lapsed), None);
    }
    // Keep-warm will refresh the cache before expiry and start a new idle
    // period. Nothing is due until then.
    if let Some(refresh) = refresh_at {
        let shown = sent.early || sent.last;
        return (
            shown.then_some(Due::Withdrawn),
            Some((refresh - now).max(1_000)),
        );
    }
    let early = cache
        .lifetime
        .is_some_and(|lifetime| lifetime >= EARLY_FROM_LIFETIME)
        .then_some(expires - EARLY_MS);
    let last = expires - FINAL_MS;
    // Count inactivity from the user's last interaction to the latest
    // refresh. The cache's own lifetime doesn't count toward the hour.
    let refreshed = cache.refreshed_at.unwrap_or(now);
    let touched = refreshed - touched_at < UNTOUCHED_MS;
    let due = if now >= last && !sent.last {
        touched.then_some(Due::Last)
    } else if early.is_some_and(|early| now >= early) && !sent.early && !sent.last {
        touched.then_some(Due::Early)
    } else {
        None
    };
    // Check next at the first unsent reminder or at expiry to remove the
    // final reminder.
    let next = [
        early.filter(|early| *early > now && !sent.early),
        Some(last).filter(|last| *last > now && !sent.last),
        (sent.last || due == Some(Due::Last)).then_some(expires),
    ]
    .into_iter()
    .flatten()
    .min()
    .map(|at| at - now);
    (due, next)
}

/// Returns the next keep-warm refresh time if the timer indicates it
/// precedes cache expiry ([`CacheTimer::KeptWarm`]).
pub fn kept_warm(cache: &CacheStatus, now: i64) -> Option<i64> {
    match CacheTimer::of(cache, false, now) {
        Some(CacheTimer::KeptWarm { .. }) => cache.keep_warm.and_then(|kept| kept.next_at),
        _ => None,
    }
}

/// The reminder clock in Unix milliseconds. Tests can supply their own
/// clock.
pub struct ReminderClock(pub Clock);

impl Global for ReminderClock {}

pub(crate) fn now(cx: &App) -> i64 {
    match cx.try_global::<ReminderClock>() {
        Some(clock) => (clock.0)(),
        None => figures::now_ms(),
    }
}

/// The reminders of each session the app opened.
#[derive(Default)]
struct Reminders(HashMap<EntityId, Entity<CacheReminders>>);

impl Global for Reminders {}

/// Identifies a session's reminder among the window's notifications.
struct CacheReminder;

/// The most recent reminder in an idle period.
#[derive(Default)]
enum Step {
    /// None yet.
    #[default]
    None,
    /// The first reminder appeared in `shown_in`.
    Early { shown_in: Option<AnyWindowHandle> },
    /// The final reminder stays in `shown_in` until the cache expires,
    /// the user chooses Refresh, or a turn starts. Short caches get only
    /// this reminder.
    Last { shown_in: Option<AnyWindowHandle> },
}

impl Step {
    /// Returns the window slot for a reminder that's been sent.
    fn shown_in(&mut self) -> Option<&mut Option<AnyWindowHandle>> {
        match self {
            Step::None => None,
            Step::Early { shown_in } | Step::Last { shown_in } => Some(shown_in),
        }
    }
}

/// One session's reminders.
pub struct CacheReminders {
    session: WeakEntity<LiveSession>,
    /// A key to distinguish this session's notifications from others.
    key: u64,
    /// The last cache refresh marks the start of the idle period for
    /// these reminders.
    period: Option<i64>,
    /// The most recent reminder for this period and its window. The final
    /// reminder stays visible. The notification center keeps an OS copy
    /// of either reminder.
    step: Step,
    _timer: Option<Task<()>>,
    _refresh: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// Starts cache reminders for `session` according to Settings. Called
/// once per session the app opens.
pub fn watch(session: &Entity<LiveSession>, cx: &mut App) -> Entity<CacheReminders> {
    let reminders = cx.new(|cx| {
        let subscriptions = vec![
            cx.observe(session, |this: &mut CacheReminders, _, cx| this.check(cx)),
            cx.subscribe(session, |this, _, event: &LiveEvent, cx| match event {
                // A turn starts a new idle period when it ends.
                LiveEvent::TurnEnded => {
                    this.reset(cx);
                    this.check(cx);
                }
                // A session that ended, or never opened, has no cache left.
                LiveEvent::Ended | LiveEvent::Failed(_) => {
                    this.dismiss(cx);
                    let id = cx.entity_id();
                    cx.update_global::<Reminders, _>(|reminders, _| {
                        reminders.0.retain(|_, entity| entity.entity_id() != id)
                    });
                }
                _ => {}
            }),
            cx.observe_global::<prefs::PrefsStore>(|this, cx| this.check(cx)),
        ];
        let mut this = CacheReminders {
            session: session.downgrade(),
            key: session.read(cx).key(),
            period: None,
            step: Step::None,
            _timer: None,
            _refresh: None,
            _subscriptions: subscriptions,
        };
        this.check(cx);
        this
    });
    cx.default_global::<Reminders>()
        .0
        .insert(session.entity_id(), reminders.clone());
    reminders
}

impl CacheReminders {
    /// Returns the reminders already sent for this idle period.
    pub fn sent(&self) -> Sent {
        Sent {
            early: !matches!(self.step, Step::None),
            last: matches!(self.step, Step::Last { .. }),
        }
    }

    /// Checks the session's cache, shows any reminder due, and schedules
    /// the next check.
    fn check(&mut self, cx: &mut Context<Self>) {
        self.check_with(false, cx)
    }

    /// Checks the cache as in [`Self::check`]. With `quiet`, skips the
    /// sound, OS notification, and history entry. A failed Refresh
    /// restores the reminder this way.
    fn check_with(&mut self, quiet: bool, cx: &mut Context<Self>) {
        let Some(session) = self.session.upgrade() else {
            return;
        };
        let now = now(cx);
        let enabled = prefs::get(cx).notifications.cache_reminders;
        // A request or a Refresh here or elsewhere can renew the cache.
        // Start a new idle period and discard reminders from the previous
        // one.
        let period = session.read(cx).reading().cache.refreshed_at;
        if period != self.period {
            tracing::debug!(
                session = %self.key,
                from = ?self.period,
                to = ?period,
                lifetime_ms = session
                    .read(cx)
                    .reading()
                    .cache
                    .lifetime
                    .map(|lifetime| lifetime.as_millis() as u64),
                now,
                "cache refreshed, a new idle period"
            );
            self.period = period;
            self.reset(cx);
        }
        let (due, next, busy, asking) = {
            let live = session.read(cx);
            let busy = requests_run(live.activity());
            let (due, next) = plan(
                &live.reading().cache,
                busy,
                kept_warm(&live.reading().cache, now),
                // On screen in front of the user, it counts as touched.
                if notify::shown_in_front(&session, cx) {
                    now
                } else {
                    live.touched_at()
                },
                self.sent(),
                enabled,
                now,
            );
            (due, next, busy, live.question().is_some())
        };
        // A request refreshes the cache, so the reminder is out of date.
        if busy {
            self.reset(cx);
        } else if !enabled {
            self.dismiss(cx);
        }
        if due.is_some() {
            // What a reminder was worked out from, for finding out why one
            // came when it did (RUST_LOG=arko_studio::cache_reminders=debug).
            let live = session.read(cx);
            let cache = &live.reading().cache;
            tracing::debug!(
                session = %live.key(),
                title = %live.title(),
                ?due,
                now,
                lifetime_ms = cache.lifetime.map(|lifetime| lifetime.as_millis() as u64),
                refreshed_at = cache.refreshed_at,
                expires_at = cache.expires_at(),
                left_ms = cache.expires_at().map(|at| at - now),
                touched_at = live.touched_at(),
                sent = ?self.sent(),
                "cache reminder due"
            );
        }
        match due {
            Some(Due::Early) => {
                self.step = Step::Early { shown_in: None };
                self.remind(&session, false, asking, quiet, cx);
            }
            Some(Due::Last) => {
                // It takes the first one's place, in the window that shows it.
                let shown_in = self.step.shown_in().and_then(Option::take);
                self.step = Step::Last { shown_in };
                self.remind(&session, true, asking, quiet, cx);
            }
            Some(Due::Lapsed) => self.dismiss(cx),
            Some(Due::Withdrawn) => self.reset(cx),
            None => {}
        }
        self._timer = next.map(|wait| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(wait.clamp(1, RECHECK_MS) as u64))
                    .await;
                this.update(cx, |this, cx| this.check(cx)).ok();
            })
        });
    }

    /// Takes the reminder away and starts the idle period's reminders
    /// again.
    fn reset(&mut self, cx: &mut App) {
        self.dismiss(cx);
        self.step = Step::None;
    }

    /// Removes the reminder from the app and the OS notification center.
    fn dismiss(&mut self, cx: &mut App) {
        if let Some(window) = self.step.shown_in().and_then(Option::take) {
            let key = self.key;
            window
                .update(cx, |_, window, cx| {
                    window.remove_notification1::<CacheReminder>(ElementId::Integer(key), cx)
                })
                .ok();
        }
    }

    /// Shows the first reminder or the persistent one (`last`). If a
    /// question is pending (`asking`), answering it keeps the cache warm.
    /// The session won't accept Refresh then. A `quiet` reminder skips
    /// the sound, OS notification, and history entry.
    fn remind(
        &mut self,
        session: &Entity<LiveSession>,
        last: bool,
        asking: bool,
        quiet: bool,
        cx: &mut Context<Self>,
    ) {
        let (title, cache) = {
            let live = session.read(cx);
            (live.title().to_string(), live.reading().cache.clone())
        };
        let Some(expires) = cache.expires_at() else {
            return;
        };
        // The first reminder explains the cost of expiry without offering
        // Refresh.
        let choices = match (asking, last) {
            (true, _) => answer_choices(&cache),
            (false, true) => refresh_choices(&cache),
            (false, false) => expiry_cost(&cache).unwrap_or_default(),
        };
        let key = self.key;
        let headline = headline(expires - now(cx));
        // Kept in the history whether or not a window shows it (the one
        // that comes back after a failed Refresh is the same reminder).
        if !quiet {
            let id = session.read(cx).id().cloned();
            let seen = notify::shown_in_front(session, cx);
            crate::notifications::record(
                id.as_ref(),
                &title,
                &os_text(&headline, &choices),
                seen,
                cx,
            );
        }
        let Some(window) = notify::window_for(session, cx) else {
            return;
        };
        let system = !quiet && !notify::app_focused(cx);
        let this = cx.entity().downgrade();
        let link = SessionLink::of(session, cx);
        let open = link.opens();
        let countdown = last.then(|| {
            let link = link.clone();
            let choices = choices.clone();
            cx.new(|cx| Countdown::new(link, choices, expires, cx))
        });
        window
            .update(cx, |_, window, cx| {
                if system {
                    window.push_notification(
                        // Reuse the app's ID so dismissing a reminder removes the OS
                        // notification too. The final reminder replaces the first.
                        Notification::new()
                            .id1::<CacheReminder>(ElementId::Integer(key))
                            .title(title)
                            .message(os_text(&headline, &choices))
                            .on_click({
                                let open = open.clone();
                                move |_, window, cx| open(window, cx)
                            })
                            .system(),
                        cx,
                    );
                }
                let note = match countdown {
                    Some(countdown) if asking => last_reminder_while_asking(key, countdown),
                    Some(countdown) => last_reminder(key, countdown, move |_, cx| {
                        this.update(cx, |this, cx| this.refresh(cx)).ok();
                    }),
                    None => first_reminder(key, link, headline, choices)
                        .on_click(move |_, window, cx| open(window, cx)),
                };
                window.push_notification(note, cx);
            })
            .ok();
        if let Some(shown_in) = self.step.shown_in() {
            *shown_in = Some(window);
        }
        if !quiet {
            notify::play_sound(cx);
        }
    }

    /// Refreshes the cache from the reminder's Refresh button. A new idle
    /// period with its own reminders begins once the session status
    /// reports the refresh time.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.upgrade() else {
            return;
        };
        let refreshing = session.update(cx, |session, cx| session.refresh_cache(cx));
        // The reminder goes (the window busy with the click took it away
        // already).
        let reminded = self
            .step
            .shown_in()
            .is_some_and(|shown_in| shown_in.is_some());
        let period = self.period;
        self.dismiss(cx);
        let window = notify::window_for(&session, cx);
        self._refresh = Some(cx.spawn(async move |this, cx| {
            let refreshed = refreshing.await;
            this.update(cx, |this, cx| {
                let message = match refreshed {
                    Ok(arko::Refreshed::OutOfBand { cost, .. }) => Some((
                        NotificationType::Info,
                        format!("Cache refreshed ({}).", figures::dollars(cost)),
                    )),
                    // The short turn that keeps the cache warm appears in the
                    // transcript.
                    Ok(arko::Refreshed::Message) => None,
                    Err(why) => {
                        // The reminder comes back, quietly, with its
                        // countdown, for Refresh to be tried again, while
                        // the idle period it was for goes on.
                        if reminded && this.period == period {
                            this.step = Step::Early { shown_in: None };
                            this.check_with(true, cx);
                        }
                        Some((NotificationType::Error, refresh_failed(&why)))
                    }
                };
                let Some((kind, text)) = message else {
                    return;
                };
                let id = session.read(cx).id().cloned();
                let seen = notify::shown_in_front(&session, cx);
                let title = session.read(cx).title().to_string();
                crate::notifications::record(id.as_ref(), &title, &text, seen, cx);
                if let Some(window) = window {
                    let note = notify::session_note(&session, kind, text, cx);
                    window
                        .update(cx, |_, window, cx| window.push_notification(note, cx))
                        .ok();
                }
            })
            .ok();
        }));
    }
}

/// Formats a system notification under the session title with the
/// headline followed by `text` on a separate line.
pub fn os_text(headline: &str, text: &str) -> String {
    if text.is_empty() {
        headline.to_string()
    } else {
        format!("{headline}\n{text}")
    }
}

/// The first reminder card shows the session link, headline, and cost of
/// letting the cache expire.
#[derive(IntoElement)]
struct ReminderText {
    link: SessionLink,
    headline: String,
    text: String,
}

impl RenderOnce for ReminderText {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        v_flex()
            .id("cache-reminder-text")
            .test_support()
            .gap_0p5()
            .text_sm()
            .child(div().flex().min_w_0().child(self.link.button()))
            .child(div().child(self.headline))
            .when(!self.text.is_empty(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(self.text),
                )
            })
    }
}

/// Formats a failed refresh. Uses the session's message if it already
/// says the cache wasn't refreshed. Otherwise prepends that information
/// to the reason.
pub fn refresh_failed(why: &str) -> String {
    if why.starts_with("The cache wasn") {
        why.to_string()
    } else {
        format!("The cache wasn’t refreshed. {why}")
    }
}

/// The final reminder shows the session, time left, and cost of each
/// choice. It updates once per second until the cache expires.
pub struct Countdown {
    link: SessionLink,
    choices: String,
    expires: i64,
    _tick: Task<()>,
}

impl Countdown {
    /// Creates a countdown to `expires` (Unix milliseconds) for the
    /// session opened by `link`. Shows `choices` below the countdown.
    pub fn new(link: SessionLink, choices: String, expires: i64, cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| {
            loop {
                let left = match this.update(cx, |this, cx| {
                    cx.notify();
                    this.expires - now(cx)
                }) {
                    Ok(left) if left > 0 => left,
                    _ => break,
                };
                // To the next whole second of the time left.
                let wait = match left % 1000 {
                    0 => 1000,
                    part => part,
                };
                cx.background_executor()
                    .timer(Duration::from_millis(wait as u64))
                    .await;
            }
        });
        Self {
            link,
            choices,
            expires,
            _tick: tick,
        }
    }
}

impl Render for Countdown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left = (self.expires - now(cx)).max(0);
        let theme = cx.theme();
        v_flex()
            .id("cache-countdown")
            .test_support()
            .gap_0p5()
            .text_sm()
            .child(div().flex().min_w_0().child(self.link.button()))
            .child(
                div()
                    .font_features(tabular_figures())
                    .child(format!("The prompt cache expires in {}", clock(left + 999))),
            )
            .when(!self.choices.is_empty(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(self.choices.clone()),
                )
            })
    }
}

/// Refreshes the cache for `session` from `window` (Session › Refresh
/// cache). Reports the result the same way as the reminder's Refresh
/// button.
pub fn refresh(session: &Entity<LiveSession>, window: &mut Window, cx: &mut App) {
    let reminders = cx
        .try_global::<Reminders>()
        .and_then(|reminders| reminders.0.get(&session.entity_id()).cloned())
        .unwrap_or_else(|| watch(session, cx));
    let key = session.read(cx).key();
    // Remove the reminder directly because this window is handling the
    // command.
    window.remove_notification1::<CacheReminder>(ElementId::Integer(key), cx);
    reminders.update(cx, |reminders, cx| reminders.refresh(cx));
}

/// Builds the first reminder with the session link, `headline` ("The
/// prompt cache expires in 5 minutes"), and the cost of expiry (`text`).
/// `key` identifies the session's reminder.
pub fn first_reminder(key: u64, link: SessionLink, headline: String, text: String) -> Notification {
    Notification::new()
        .id1::<CacheReminder>(ElementId::Integer(key))
        .with_type(NotificationType::Warning)
        .content(move |_, _, _| {
            ReminderText {
                link: link.clone(),
                headline: headline.clone(),
                text: text.clone(),
            }
            .into_any_element()
        })
}

/// Builds the final reminder with an explanation of expiry, a live
/// countdown, the cost of each choice, and a Refresh button. Refresh
/// dismisses the reminder before calling `refresh`. Otherwise it stays
/// until dismissed or the cache expires. `key` identifies the session's
/// reminder.
pub fn last_reminder(
    key: u64,
    countdown: Entity<Countdown>,
    refresh: impl Fn(&mut Window, &mut App) + 'static,
) -> Notification {
    let refresh = std::rc::Rc::new(refresh);
    last_reminder_while_asking(key, countdown).action(move |_, _, _| {
        let refresh = refresh.clone();
        Button::new(("refresh-cache", key))
            .primary()
            .small()
            .label("Refresh")
            .on_click(move |_, window, cx| {
                // Remove the reminder directly because this window is handling the
                // click.
                window.remove_notification1::<CacheReminder>(ElementId::Integer(key), cx);
                refresh(window, cx);
            })
    })
}

/// Builds the final reminder while a question is pending. It explains
/// expiry, shows a live countdown, and compares answering with letting the
/// cache expire. It stays until dismissed or the cache expires.
pub fn last_reminder_while_asking(key: u64, countdown: Entity<Countdown>) -> Notification {
    Notification::new()
        .id1::<CacheReminder>(ElementId::Integer(key))
        .with_type(NotificationType::Warning)
        .content(move |_, _, _| countdown.clone().into_any_element())
        .autohide(false)
}

/// Returns a session's reminders for tests.
#[cfg(test)]
pub fn of(session: &Entity<LiveSession>, cx: &App) -> Option<Entity<CacheReminders>> {
    cx.try_global::<Reminders>()?
        .0
        .get(&session.entity_id())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::{Due, EARLY_MS, FINAL_MS, ReminderClock, Sent, UNTOUCHED_MS, plan};
    use crate::Startup;
    use crate::backend::FakeBackend;
    use crate::live::{LiveEvent, LiveSession};
    use crate::tests::open;
    use arko::remote::{Activity, CacheStatus, Question, Reading};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, ElementId, Entity, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    fn cache(minutes: u64) -> CacheStatus {
        CacheStatus {
            lifetime: Some(Duration::from_secs(minutes * 60)),
            refreshed_at: Some(0),
            tokens: Some(180_000),
            miss_cost: Some(0.9),
            refresh_cost: Some(0.04),
            ..CacheStatus::default()
        }
    }

    const HOUR: i64 = 3_600_000;

    /// How early Arko treats the cache as expired.
    const MARGIN: i64 = 30_000;

    /// Schedule both reminders relative to Arko's expiry time for an
    /// hour-long cache, 30 seconds before the provider's.
    #[test]
    fn an_hour_long_cache_gets_both_reminders() {
        let cache = cache(60);
        let none = Sent::default();
        let lapses = HOUR - MARGIN;
        // Wait until five minutes before expiry to check again.
        assert_eq!(
            plan(&cache, false, None, 0, none, true, 0),
            (None, Some(lapses - EARLY_MS))
        );
        // Then the first, and the last a minute before it lapses.
        assert_eq!(
            plan(&cache, false, None, 0, none, true, lapses - EARLY_MS),
            (Some(Due::Early), Some(EARLY_MS - FINAL_MS))
        );
        let early = Sent {
            early: true,
            last: false,
        };
        assert_eq!(
            plan(&cache, false, None, 0, early, true, lapses - FINAL_MS),
            (Some(Due::Last), Some(FINAL_MS))
        );
        // Remove the final reminder at expiry.
        let both = Sent {
            early: true,
            last: true,
        };
        assert_eq!(
            plan(&cache, false, None, 0, both, true, lapses),
            (Some(Due::Lapsed), None)
        );
        assert_eq!(
            plan(&cache, false, None, 0, both, true, lapses - 30_000).0,
            None
        );
    }

    #[test]
    fn a_5_minute_cache_gets_only_the_last_reminder() {
        let cache = cache(5);
        let none = Sent::default();
        let last = 4 * 60_000 - MARGIN;
        assert_eq!(
            plan(&cache, false, None, 0, none, true, 0),
            (None, Some(last))
        );
        assert_eq!(
            plan(&cache, false, None, 0, none, true, last).0,
            Some(Due::Last)
        );
    }

    /// Withdraw a reminder when keep-warm starts and will refresh in
    /// time. Treat it as unsent so it reappears if keep-warm stops before
    /// the refresh.
    #[test]
    fn a_reminder_withdrawn_for_keep_warm_comes_back_without_a_refresh() {
        let cache = cache(5);
        let none = Sent::default();
        let shown = Sent {
            early: true,
            last: true,
        };
        // Refreshed at 0:00, it lapses at 4:30 and was reminded at 3:30.
        // Keep-warm turns on at 3:40, to refresh at 4:00.
        assert_eq!(
            plan(&cache, false, Some(240_000), 0, shown, true, 220_000),
            (Some(Due::Withdrawn), Some(20_000))
        );
        assert_eq!(
            plan(&cache, false, Some(240_000), 0, none, true, 225_000),
            (None, Some(15_000))
        );
        // It stops at 3:50 without a refresh.
        assert_eq!(
            plan(&cache, false, None, 0, none, true, 230_000).0,
            Some(Due::Last)
        );
    }

    #[test]
    fn no_reminders_while_working_off_unknown_or_untouched() {
        let cache = cache(5);
        let none = Sent::default();
        let at = 4 * 60_000 + 1;
        assert_eq!(plan(&cache, true, None, 0, none, true, at), (None, None));
        assert_eq!(plan(&cache, false, None, 0, none, false, at), (None, None));
        let unknown = CacheStatus {
            lifetime: None,
            ..cache.clone()
        };
        assert_eq!(plan(&unknown, false, None, 0, none, true, at), (None, None));
        // A full hour passed between the user's last interaction and the
        // refresh. Skip the reminder.
        assert_eq!(
            plan(&cache, false, None, -UNTOUCHED_MS, none, true, at).0,
            None
        );
        assert_eq!(
            plan(&cache, false, None, -UNTOUCHED_MS + 1, none, true, at).0,
            Some(Due::Last)
        );
    }

    /// Count inactivity only up to the last cache refresh. An hour-long
    /// cache can still get reminders after a turn lasting several
    /// minutes.
    #[test]
    fn the_hour_left_alone_counts_up_to_the_idle_period() {
        let minute = 60_000;
        let hour = |refreshed_at| CacheStatus {
            refreshed_at: Some(refreshed_at),
            ..cache(60)
        };
        // The user sent a message at 0:00. The last request went out at
        // 2:00, so the cache expires at 61:30 and the final reminder is
        // due at 60:30.
        let early = Sent {
            early: true,
            last: false,
        };
        assert_eq!(
            plan(&hour(2 * minute), false, None, 0, early, true, 61 * minute).0,
            Some(Due::Last)
        );
        // After a six-minute turn the first reminder is due at 61:00.
        assert_eq!(
            plan(
                &hour(6 * minute),
                false,
                None,
                0,
                Sent::default(),
                true,
                61 * minute
            )
            .0,
            Some(Due::Early)
        );
    }

    /// A session in the front window with cache figures and reminders
    /// driven by the test clock.
    struct Reminded {
        window: AnyWindowHandle,
        session: Entity<LiveSession>,
        now: Rc<Cell<i64>>,
    }

    const NOW: i64 = 1_800_000_000_000;

    impl Reminded {
        /// Creates a session with a cache lifetime of `lifetime_minutes`
        /// and `refreshed_ago` milliseconds elapsed on Arko's clock. Arko
        /// counts expiry 30 seconds before the provider does.
        fn new(cx: &mut TestAppContext, lifetime_minutes: u64, refreshed_ago: i64) -> Self {
            let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
            cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
            let (window, _) = open(cx, 1300.);
            cx.update_window(window, |_, window, _| window.activate_window())
                .unwrap();
            let now = Rc::new(Cell::new(NOW));
            let clock = now.clone();
            cx.update(|cx| cx.set_global(ReminderClock(Rc::new(move || clock.get()))));
            let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
            let reading = Reading {
                title: "Fonts".into(),
                cache: CacheStatus {
                    refreshed_at: Some(NOW - refreshed_ago + MARGIN),
                    ..cache(lifetime_minutes)
                },
                ..Reading::default()
            };
            session.update(cx, |session, cx| {
                session.set_touched_at(NOW);
                session.set_status(reading, Activity::default(), cx);
            });
            cx.update(|cx| super::watch(&session, cx));
            cx.run_until_parked();
            Self {
                window,
                session,
                now,
            }
        }

        /// Advances the wall clock for reminders and GPUI's timer clock by
        /// `ms` milliseconds in steps of up to one second.
        fn advance(&self, cx: &mut TestAppContext, ms: i64) {
            let mut left = ms;
            while left > 0 {
                let step = left.min(1_000);
                left -= step;
                self.now.set(self.now.get() + step);
                cx.executor()
                    .advance_clock(Duration::from_millis(step as u64));
                cx.run_until_parked();
            }
        }

        fn sent(&self, cx: &mut TestAppContext) -> Sent {
            cx.read(|cx| super::of(&self.session, cx).unwrap().read(cx).sent())
        }

        /// Sets session status to show `ago` milliseconds elapsed in the
        /// cache lifetime as Arko measures it.
        fn refreshed(&self, cx: &mut TestAppContext, lifetime_minutes: u64, ago: i64) {
            let reading = Reading {
                cache: CacheStatus {
                    refreshed_at: Some(self.now.get() - ago + MARGIN),
                    ..cache(lifetime_minutes)
                },
                ..Reading::default()
            };
            self.session.update(cx, |session, cx| {
                session.set_status(reading, Activity::default(), cx)
            });
            cx.run_until_parked();
        }

        /// Keep-warm's next refresh comes at `next_at`, before the cache
        /// lapses, or keep-warm is off (`None`). The cache stays as it was.
        fn keep_warm(&self, cx: &mut TestAppContext, next_at: Option<i64>) {
            let mut reading = Reading::clone(
                cx.read(|cx| self.session.read(cx).reading().clone())
                    .as_ref(),
            );
            reading.cache.keep_warm = next_at.map(|at| {
                let mut kept = arko::keep_warm::Status::default();
                kept.ends_at = Some(at + HOUR);
                kept.next_at = Some(at);
                kept
            });
            self.session.update(cx, |session, cx| {
                session.set_status(reading, Activity::default(), cx)
            });
            cx.run_until_parked();
        }

        fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
            })
            .unwrap();
            cx.run_until_parked();
        }

        fn notes(&self, cx: &mut TestAppContext) -> usize {
            cx.update_window(self.window, |_, window, cx| window.notifications(cx).len())
                .unwrap()
        }

        fn shows(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) -> bool {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id).is_some()
            })
            .unwrap()
        }
    }

    /// Keep each reminder's session title and message in the history. The
    /// first includes the cost of expiry and the last compares both
    /// choices. A failed Refresh adds the failure to the history without
    /// duplicating the restored reminder.
    #[gpui_kit::test]
    fn reminders_are_kept_in_the_history(cx: &mut TestAppContext) {
        use crate::notifications::{entries, unread};

        // 6 minutes left of an hour's.
        let reminded = Reminded::new(cx, 60, 54 * 60_000);
        reminded.advance(cx, 60_000);
        reminded.advance(cx, 4 * 60_000);
        let kept = cx.read(|cx| entries(cx).to_vec());
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].title, "Fonts");
        assert_eq!(kept[0].session.as_deref(), Some("s1"));
        assert_eq!(
            kept[0].message,
            "The prompt cache expires in 5 minutes\nLetting it expire re-caches ≈ $0.90"
        );
        assert_eq!(
            kept[1].message,
            "The prompt cache expires in a minute\nRefresh ≈ $0.04 · Letting it expire re-caches ≈ $0.90"
        );
        assert!(kept[0].at < kept[1].at);
        assert_eq!(cx.read(unread), 2);
        // Refresh fails because the session never opened.
        let key = cx.read(|cx| reminded.session.read(cx).key());
        reminded.click(cx, ("refresh-cache", key));
        reminded.advance(cx, 1_000);
        let kept = cx.read(|cx| entries(cx).to_vec());
        assert_eq!(kept.len(), 3);
        assert!(kept[2].message.starts_with("The cache wasn’t refreshed."));
        assert_eq!(kept[2].title, "Fonts");
    }

    /// Show a countdown and Refresh in the last minute of a five-minute
    /// cache. Dismiss the reminder at expiry.
    #[gpui_kit::test]
    fn the_last_minute_brings_a_reminder_that_counts_down(cx: &mut TestAppContext) {
        // 70 s left.
        let reminded = Reminded::new(cx, 5, 230_000);
        assert_eq!(reminded.sent(cx), Sent::default());
        assert_eq!(reminded.notes(cx), 0);
        reminded.advance(cx, 10_000);
        assert!(reminded.sent(cx).last);
        assert_eq!(reminded.notes(cx), 1);
        assert!(reminded.shows(cx, "cache-countdown"));
        let key = cx.read(|cx| reminded.session.read(cx).key());
        assert!(reminded.shows(cx, ("refresh-cache", key)));
        reminded.advance(cx, 61_000);
        reminded.advance(cx, 1_000);
        assert!(!reminded.shows(cx, "cache-countdown"));
    }

    /// Hide the last reminder if keep-warm will refresh the cache before
    /// expiry. Restore it if keep-warm stops before refreshing.
    #[gpui_kit::test]
    fn a_reminder_goes_while_kept_warm_and_comes_back_when_that_stops(cx: &mut TestAppContext) {
        let reminded = Reminded::new(cx, 5, 230_000);
        reminded.advance(cx, 10_000);
        assert!(reminded.shows(cx, "cache-countdown"));
        let now = reminded.now.get();
        reminded.keep_warm(cx, Some(now + 10_000));
        assert_eq!(reminded.sent(cx), Sent::default());
        // (The notification fades out.)
        reminded.advance(cx, 1_000);
        assert!(!reminded.shows(cx, "cache-countdown"));
        reminded.advance(cx, 4_000);
        assert!(!reminded.shows(cx, "cache-countdown"));
        reminded.keep_warm(cx, None);
        assert!(reminded.shows(cx, "cache-countdown"));
        assert!(reminded.sent(cx).last);
    }

    /// Show the minutes left in the headline. In the OS notification put
    /// the session title above the headline and the cost of expiry on its
    /// own line.
    #[test]
    fn reminders_read_well() {
        assert_eq!(
            super::headline(EARLY_MS),
            "The prompt cache expires in 5 minutes"
        );
        // Late, after the computer slept.
        assert_eq!(
            super::headline(3 * 60_000 - 500),
            "The prompt cache expires in 3 minutes"
        );
        assert_eq!(
            super::headline(FINAL_MS),
            "The prompt cache expires in a minute"
        );
        assert_eq!(
            super::os_text("The prompt cache expires in a minute", "Refresh ≈ $0.04"),
            "The prompt cache expires in a minute\nRefresh ≈ $0.04"
        );
        assert_eq!(
            super::os_text("The prompt cache expires in a minute", ""),
            "The prompt cache expires in a minute"
        );
    }

    /// Report a failed refresh once. Keep the session's sentence intact
    /// or add the app's explanation before the reason.
    #[test]
    fn a_failed_refresh_says_why_once() {
        assert_eq!(
            super::refresh_failed("The cache wasn't refreshed: the server is overloaded"),
            "The cache wasn't refreshed: the server is overloaded"
        );
        assert_eq!(
            super::refresh_failed("Wait for the turn to end."),
            "The cache wasn’t refreshed. Wait for the turn to end."
        );
    }

    /// Refresh asks the session to keep the cache warm. This session
    /// never opened, so the app explains the failure and restores the
    /// reminder with its countdown still running. The user can retry.
    #[gpui_kit::test]
    fn refresh_asks_the_session_and_says_why_not(cx: &mut TestAppContext) {
        let reminded = Reminded::new(cx, 5, 250_000);
        assert!(reminded.sent(cx).last);
        let key = cx.read(|cx| reminded.session.read(cx).key());
        reminded.click(cx, ("refresh-cache", key));
        reminded.advance(cx, 1_000);
        assert!(reminded.sent(cx).last);
        assert!(reminded.shows(cx, "cache-countdown"));
        assert!(reminded.shows(cx, ("refresh-cache", key)));
        // The reminder, and why the refresh failed.
        assert_eq!(reminded.notes(cx), 2);
    }

    /// A Refresh failure after expiry shouldn't bring back the reminder.
    /// Record the next idle period's reminder in the history and send it
    /// to the OS as usual.
    #[gpui_kit::test]
    fn a_refresh_failing_after_the_lapse_leaves_the_next_reminder_as_it_is(
        cx: &mut TestAppContext,
    ) {
        use crate::notifications::entries;

        // 50 s left of a 5-minute cache, so the last reminder shows.
        let reminded = Reminded::new(cx, 5, 250_000);
        assert!(reminded.sent(cx).last);
        // The failure comes after the lapse. The wall clock passes it before
        // anything looks again.
        reminded.now.set(reminded.now.get() + 60_000);
        let key = cx.read(|cx| reminded.session.read(cx).key());
        // (It fails because this session never opened.)
        reminded.click(cx, ("refresh-cache", key));
        // (The notification fades out.)
        reminded.advance(cx, 1_000);
        assert!(!reminded.shows(cx, "cache-countdown"));
        let kept = cx.read(|cx| entries(cx).len());
        // A new idle period, in the background, 70 s from its lapse.
        gpui_kit::VisualTestContext::from_window(reminded.window, cx).deactivate_window();
        reminded.refreshed(cx, 5, 230_000);
        reminded.advance(cx, 10_000);
        assert!(reminded.sent(cx).last);
        assert_eq!(
            cx.read(|cx| entries(cx).len()),
            kept + 1,
            "kept in the history"
        );
        assert_eq!(
            cx.delivered_system_notifications().len(),
            1,
            "sent to the OS"
        );
    }

    /// A late Refresh failure leaves the new idle period's reminders
    /// unchanged.
    #[gpui_kit::test]
    fn a_refresh_failing_in_a_later_idle_period_leaves_it_alone(cx: &mut TestAppContext) {
        use crate::notifications::entries;

        let reminded = Reminded::new(cx, 5, 250_000);
        assert!(reminded.sent(cx).last);
        let key = cx.read(|cx| reminded.session.read(cx).key());
        gpui_kit::VisualTestContext::from_window(reminded.window, cx).deactivate_window();
        // Refresh, and before its answer the status says the cache was
        // refreshed (by a turn), 70 s from its lapse.
        cx.update_window(reminded.window, |_, window, cx| {
            window.render_frame(cx);
            window.click(("refresh-cache", key), cx);
        })
        .unwrap();
        let reading = Reading {
            cache: CacheStatus {
                refreshed_at: Some(reminded.now.get() - 230_000 + MARGIN),
                ..cache(5)
            },
            ..Reading::default()
        };
        reminded.session.update(cx, |session, cx| {
            session.set_status(reading, Activity::default(), cx)
        });
        cx.run_until_parked();
        let kept = cx.read(|cx| entries(cx).len());
        reminded.advance(cx, 10_000);
        assert!(reminded.sent(cx).last);
        assert_eq!(
            cx.read(|cx| entries(cx).len()),
            kept + 1,
            "kept in the history"
        );
        assert_eq!(
            cx.delivered_system_notifications().len(),
            1,
            "sent to the OS"
        );
    }

    /// Refresh keeps the cache warm outside a turn. Arko replies before
    /// the new refresh time appears in its status. Keep the reminder
    /// hidden until the next idle period needs one.
    #[gpui_kit::test]
    fn a_refresh_starts_an_idle_period_with_reminders_of_its_own(cx: &mut TestAppContext) {
        // The final reminder is due with 50 seconds left.
        let reminded = Reminded::new(cx, 5, 250_000);
        assert!(reminded.sent(cx).last);
        reminded.session.update(cx, |session, _| {
            session.answer_refresh_with(Ok(arko::Refreshed::OutOfBand {
                read: 180_000,
                written: 0,
                cost: 0.04,
            }))
        });
        let key = cx.read(|cx| reminded.session.read(cx).key());
        reminded.click(cx, ("refresh-cache", key));
        reminded.advance(cx, 300);
        assert!(
            !reminded.shows(cx, "cache-countdown"),
            "the reminder came back"
        );
        assert_eq!(reminded.notes(cx), 1, "only “Cache refreshed” shows");
        // arko's status, half a second after the refresh.
        reminded.advance(cx, 200);
        reminded.refreshed(cx, 5, 500);
        assert_eq!(reminded.sent(cx), Sent::default());
        // The new idle period's last minute.
        reminded.advance(cx, 4 * 60_000);
        assert!(reminded.sent(cx).last);
        assert!(reminded.shows(cx, "cache-countdown"));
    }

    /// In the background the reminder goes to the OS's notifications too,
    /// and leaves them with the lapse.
    #[gpui_kit::test]
    fn an_os_copy_leaves_with_the_reminder(cx: &mut TestAppContext) {
        let reminded = Reminded::new(cx, 5, 230_000);
        gpui_kit::VisualTestContext::from_window(reminded.window, cx).deactivate_window();
        reminded.advance(cx, 10_000);
        assert!(reminded.sent(cx).last);
        assert_eq!(cx.delivered_system_notifications().len(), 1);
        reminded.advance(cx, 61_000);
        assert!(!reminded.shows(cx, "cache-countdown"));
        assert!(cx.delivered_system_notifications().is_empty());
    }

    /// A session that ended or didn't open leaves no reminders behind.
    #[gpui_kit::test]
    fn sessions_gone_leave_no_reminders_behind(cx: &mut TestAppContext) {
        let reminded = Reminded::new(cx, 5, 230_000);
        let other = cx.new(|cx| LiveSession::for_tests("s2", cx));
        cx.update(|cx| super::watch(&other, cx));
        for (session, event) in [
            (&reminded.session, LiveEvent::Ended),
            (&other, LiveEvent::Failed(None)),
        ] {
            assert!(cx.read(|cx| super::of(session, cx).is_some()));
            session.update(cx, |_, cx| cx.emit(event));
            cx.run_until_parked();
            assert!(cx.read(|cx| super::of(session, cx).is_none()));
        }
    }

    /// Deliver overdue reminders after wakeup. Sleep pauses timers but
    /// doesn't extend the cache lifetime.
    #[gpui_kit::test]
    fn a_reminder_due_during_sleep_comes_after_waking(cx: &mut TestAppContext) {
        // After 57 minutes asleep, the hour-long cache has three minutes
        // left. The first reminder is overdue.
        let reminded = Reminded::new(cx, 60, 0);
        reminded.now.set(reminded.now.get() + 57 * 60_000);
        reminded.advance(cx, 30_000);
        assert!(reminded.sent(cx).early);
        assert_eq!(reminded.notes(cx), 1);
    }

    /// No request keeps the cache warm while a question is pending. The
    /// final reminder explains that answering keeps the cache warm. It
    /// omits Refresh because the session can't accept it during a turn.
    #[gpui_kit::test]
    fn a_question_waiting_gets_a_reminder_to_answer(cx: &mut TestAppContext) {
        let reminded = Reminded::new(cx, 5, 230_000);
        let asking = Activity {
            working: true,
            since: Some(NOW - 240_000),
            question: Some(Question {
                id: 1,
                text: "Tabs or spaces?".into(),
            }),
            ..Activity::default()
        };
        let reading = cx.read(|cx| reminded.session.read(cx).reading().clone());
        reminded.session.update(cx, |session, cx| {
            session.set_status((*reading).clone(), asking, cx)
        });
        reminded.advance(cx, 10_000);
        assert!(reminded.sent(cx).last);
        assert!(reminded.shows(cx, "cache-countdown"));
        let key = cx.read(|cx| reminded.session.read(cx).key());
        assert!(!reminded.shows(cx, ("refresh-cache", key)));
    }

    /// An hour-long cache gets a first reminder 5 minutes before.
    #[gpui_kit::test]
    fn an_hour_long_cache_is_reminded_twice(cx: &mut TestAppContext) {
        // 6 minutes left.
        let reminded = Reminded::new(cx, 60, 54 * 60_000);
        assert_eq!(reminded.sent(cx), Sent::default());
        reminded.advance(cx, 60_000);
        assert_eq!(
            reminded.sent(cx),
            Sent {
                early: true,
                last: false
            }
        );
        assert_eq!(reminded.notes(cx), 1);
        // The session's title, and what the lapse costs. Refresh comes with
        // the last one.
        assert!(reminded.shows(cx, "cache-reminder-text"));
        let key = cx.read(|cx| reminded.session.read(cx).key());
        assert!(!reminded.shows(cx, ("refresh-cache", key)));
        reminded.advance(cx, 4 * 60_000);
        assert!(reminded.sent(cx).last);
        assert!(reminded.shows(cx, "cache-countdown"));
    }

    /// None for a session the user left alone for an hour, nor with
    /// reminders off.
    #[gpui_kit::test]
    fn sessions_left_alone_or_reminders_off_get_none(cx: &mut TestAppContext) {
        let reminded = Reminded::new(cx, 5, 230_000);
        // Left alone for an hour before the cache's last refresh.
        reminded.session.update(cx, |session, _| {
            session.set_touched_at(NOW - 230_000 - UNTOUCHED_MS)
        });
        reminded.advance(cx, 10_000);
        assert_eq!(reminded.sent(cx), Sent::default());
        assert_eq!(reminded.notes(cx), 0);
        cx.update(|cx| {
            crate::prefs::update(cx, |prefs| prefs.notifications.cache_reminders = false)
        });
        reminded
            .session
            .update(cx, |session, _| session.set_touched_at(NOW));
        reminded.advance(cx, 1_000);
        assert_eq!(reminded.notes(cx), 0);
    }

    /// A session on screen in the window in front counts as touched, how
    /// long ago the user last sent it something.
    #[gpui_kit::test]
    fn a_session_on_screen_counts_as_touched(cx: &mut TestAppContext) {
        let reminded = Reminded::new(cx, 5, 230_000);
        let workspace = cx
            .update_window(reminded.window, |root, _, cx| {
                root.downcast::<gpui_kit::base::Root>()
                    .unwrap()
                    .read(cx)
                    .view()
                    .clone()
                    .downcast::<crate::workspace::Workspace>()
                    .unwrap()
            })
            .unwrap();
        cx.update_window(reminded.window, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.show_session(reminded.session.clone(), window, cx)
            })
        })
        .unwrap();
        reminded.session.update(cx, |session, _| {
            session.set_touched_at(NOW - 3 * UNTOUCHED_MS)
        });
        reminded.advance(cx, 10_000);
        assert!(reminded.sent(cx).last);
    }

    /// All open sessions' reminders and two windows showing different
    /// sessions, one behind the other.
    struct Apart {
        front: AnyWindowHandle,
        front_workspace: Entity<crate::workspace::Workspace>,
        /// In front, behind, and shown nowhere.
        sessions: [Entity<LiveSession>; 3],
        titles: [String; 3],
        now: Rc<Cell<i64>>,
    }

    impl Apart {
        fn new(cx: &mut TestAppContext) -> Self {
            use crate::backend::Backend as _;
            let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
            let entries = backend.sessions().unwrap();
            cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
            let (front, front_workspace) = open(cx, 1300.);
            let (behind, behind_workspace) = open(cx, 1300.);
            let now = Rc::new(Cell::new(NOW));
            let clock = now.clone();
            cx.update(|cx| cx.set_global(ReminderClock(Rc::new(move || clock.get()))));
            // Each is watched from the moment it opens. (The third sample
            // session is open elsewhere.)
            let chosen = [0, 1, 3];
            let sessions: [Entity<LiveSession>; 3] = std::array::from_fn(|index| {
                cx.update(|cx| LiveSession::resume(&entries[chosen[index]], cx))
            });
            let titles = std::array::from_fn(|index| entries[chosen[index]].title.clone());
            cx.update_window(front, |_, window, cx| {
                front_workspace.update(cx, |workspace, cx| {
                    workspace.show_session(sessions[0].clone(), window, cx)
                })
            })
            .unwrap();
            cx.update_window(behind, |_, window, cx| {
                behind_workspace.update(cx, |workspace, cx| {
                    workspace.show_session(sessions[1].clone(), window, cx)
                })
            })
            .unwrap();
            cx.update_window(front, |_, window, _| window.activate_window())
                .unwrap();
            cx.run_until_parked();
            Self {
                front,
                front_workspace,
                sessions,
                titles,
                now,
            }
        }

        /// Sets a cache lifetime of `lifetime_minutes` with `ago`
        /// milliseconds elapsed by Arko's count.
        fn cache(&self, cx: &mut TestAppContext, session: usize, lifetime_minutes: u64, ago: i64) {
            let reading = Reading {
                cache: CacheStatus {
                    refreshed_at: Some(self.now.get() - ago + MARGIN),
                    ..cache(lifetime_minutes)
                },
                ..Reading::default()
            };
            self.sessions[session].update(cx, |session, cx| {
                session.set_touched_at(NOW);
                session.set_status(reading, Activity::default(), cx)
            });
            cx.run_until_parked();
        }

        fn sent(&self, cx: &mut TestAppContext, session: usize) -> Sent {
            cx.read(|cx| {
                super::of(&self.sessions[session], cx)
                    .unwrap()
                    .read(cx)
                    .sent()
            })
        }

        fn key(&self, cx: &mut TestAppContext, session: usize) -> u64 {
            cx.read(|cx| self.sessions[session].read(cx).key())
        }
    }

    /// Show reminders for every open session, even those out of view.
    /// Each card links to its session by name and brings it forward on
    /// click.
    #[gpui_kit::test]
    fn reminders_come_for_sessions_out_of_view_too(cx: &mut TestAppContext) {
        let apart = Apart::new(cx);
        // 50 s of a 5-minute cache, then 4 minutes of an hour's, twice.
        apart.cache(cx, 0, 5, 250_000);
        apart.cache(cx, 1, 60, 56 * 60_000);
        apart.cache(cx, 2, 60, 56 * 60_000);
        assert!(apart.sent(cx, 0).last);
        assert_eq!(
            apart.sent(cx, 1),
            Sent {
                early: true,
                last: false
            }
        );
        assert!(apart.sent(cx, 2).early);
        // Show the cards in the front window.
        let notes = cx
            .update_window(apart.front, |_, window, cx| window.notifications(cx).len())
            .unwrap();
        assert_eq!(notes, 3);
        for session in 0..3 {
            let key = apart.key(cx, session);
            let label = cx
                .update_window(apart.front, |_, window, cx| {
                    window.render_frame(cx);
                    window.find(("open-session", key)).label().map(String::from)
                })
                .unwrap();
            assert_eq!(
                label,
                Some(format!("Open session {}", apart.titles[session]))
            );
        }
        // The link of the session no window shows brings it forward.
        let key = apart.key(cx, 2);
        cx.update_window(apart.front, |_, window, cx| {
            window.render_frame(cx);
            window.click(("open-session", key), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            crate::tests::open_title(&apart.front_workspace, cx),
            Some(apart.titles[2].clone())
        );
    }

    /// Sessions that only sit in the sidebar have no running agent, so no
    /// cache to remind of.
    #[gpui_kit::test]
    fn a_session_only_in_the_sidebar_has_no_reminders(cx: &mut TestAppContext) {
        let apart = Apart::new(cx);
        apart.cache(cx, 0, 5, 250_000);
        let listed = cx.read(|cx| {
            crate::live::LiveSessions::all(cx)
                .iter()
                .filter_map(|session| session.read(cx).id().cloned())
                .count()
        });
        // Only the three sessions opened here count. The sample sidebar
        // lists more.
        assert_eq!(listed, 3);
        let more = cx.read(|cx| {
            apart
                .front_workspace
                .read(cx)
                .sidebar()
                .read(cx)
                .sessions()
                .len()
        });
        assert!(more > listed);
    }

    /// For an hour-long cache, show reminders with five minutes left and
    /// one minute left. The OS displays the session title above the time
    /// remaining.
    #[gpui_kit::test]
    fn an_hour_long_cache_is_reminded_at_five_and_at_one_minute_left(cx: &mut TestAppContext) {
        let reminded = Reminded::new(cx, 60, 0);
        gpui_kit::VisualTestContext::from_window(reminded.window, cx).deactivate_window();
        let mut posted: Vec<(i64, String, String)> = Vec::new();
        let start = reminded.now.get();
        // Every 5 seconds for an hour and a minute.
        for _ in 0..(61 * 12) {
            reminded.advance(cx, 5_000);
            for shown in cx.shown_system_notifications().iter().skip(posted.len()) {
                posted.push((
                    reminded.now.get() - start,
                    shown.title.to_string(),
                    shown.body.to_string(),
                ));
            }
        }
        assert_eq!(posted.len(), 2, "{posted:?}");
        let (first, last) = (&posted[0], &posted[1]);
        // The checks look again at least every 30 seconds.
        assert!(
            (55 * 60_000..=55 * 60_000 + 30_000).contains(&first.0),
            "{first:?}"
        );
        assert!(
            (59 * 60_000..=59 * 60_000 + 30_000).contains(&last.0),
            "{last:?}"
        );
        assert_eq!(first.1, "Fonts");
        assert!(
            first
                .2
                .starts_with("The prompt cache expires in 5 minutes\n")
        );
        assert_eq!(last.1, "Fonts");
        assert!(last.2.starts_with("The prompt cache expires in a minute\n"));
    }

    #[test]
    fn a_lapse_without_a_reminder_shown_does_nothing() {
        assert_eq!(
            plan(&cache(5), false, None, 0, Sent::default(), true, 300_000),
            (None, None)
        );
    }
}
