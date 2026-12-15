//! The status bar counts down to prompt cache expiry while a session is
//! idle ("cache 3:12"). It warns in the last minute. After expiry it
//! shows "cache expired" and the amount the next message will cache
//! again. The timer stays hidden if the provider doesn't specify a
//! lifetime or requests are running. Each request refreshes the cache.
//! Waiting for the user to answer a question pauses requests, so the
//! timer appears.
//!
//! If keep-warm will refresh the cache before expiry, the bar shows
//! "cache warm until 7:00AM MDT" instead of a warning. Click the timer to
//! keep the cache warm for one or eight hours or stop keep-warm, as on
//! the web page.
//!
//! Arko calculates the time from the latest request's send time and
//! subtracts a safety margin ([`arko::cache_timer`]). Studio, the
//! terminal app, and the web page use the same calculation. Studio
//! displays times on the user's clock.

use arko::cache_timer::{CacheTimer, KEEP_WARM_WAITS, recache, refresh_each};
use arko::remote::CacheStatus;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use crate::figures::{Times, when};
use crate::live::LiveSession;
use crate::status_bar::{run, tabular_figures};

/// Formats Arko's cache timer using the user's clock for the end of
/// keep-warm. Examples include "cache 3:12", "cache warm until 7:00AM
/// MDT", and "cache warm, 9 refreshes left".
pub fn cache_label(timer: CacheTimer, now: i64, times: &Times) -> String {
    match timer {
        CacheTimer::KeptWarm {
            ends_at: Some(at), ..
        } => format!("cache warm until {}", when(at.div_euclid(1000), now, times)),
        timer => timer.label(),
    }
}

/// Returns the cache timer tooltip.
pub fn cache_tooltip(timer: CacheTimer, cache: &CacheStatus, now: i64, times: &Times) -> String {
    match timer {
        CacheTimer::Counting { .. } => {
            let until = cache
                .expires_at()
                .map(|at| when(at.div_euclid(1000), now, times))
                .unwrap_or_default();
            let mut text = format!("The prompt cache keeps this conversation until {until}.");
            if let Some(recache) = recache(cache) {
                text.push_str(&format!(" Letting it expire re-caches {recache}."));
            }
            if cache.keep_warm.is_some_and(|kept| kept.waits) {
                text.push(' ');
                text.push_str(&KEEP_WARM_WAITS.replace('\'', "’"));
            }
            text
        }
        CacheTimer::KeptWarm { ends_at, left } => {
            let mut text = "Keep-warm refreshes the prompt cache before it expires".to_string();
            match (ends_at, left) {
                (Some(at), _) => text.push_str(&format!(
                    ", until {}",
                    when(at.div_euclid(1000), now, times)
                )),
                (None, Some(1)) => text.push_str(" once more"),
                (None, Some(left)) => text.push_str(&format!(", {left} more times")),
                (None, None) => {}
            }
            text.push('.');
            if let Some(each) = refresh_each(cache) {
                text.push(' ');
                text.push_str(&each);
            }
            text
        }
        _ => match recache(cache) {
            Some(recache) => format!("The next message re-caches {recache}."),
            None => "The prompt cache has expired.".to_string(),
        },
    }
}

/// Formats keep-warm for Session info ("On until 7:00AM MDT", "On for 9
/// more refreshes", or "Off").
pub fn keep_warm_state(cache: &CacheStatus, now: i64, times: &Times) -> String {
    let Some(kept) = cache.keep_warm else {
        return "Off".to_string();
    };
    match (kept.ends_at, kept.left) {
        (Some(at), _) => format!("On until {}", when(at.div_euclid(1000), now, times)),
        (None, Some(left)) => format!(
            "On for {}",
            crate::figures::plural(left, "more refresh", "more refreshes")
        ),
        (None, None) => "On".to_string(),
    }
}

/// Tells Session info whether keep-warm was set for all sessions in
/// Settings or for this session alone.
pub fn keep_warm_origin(kept: &arko::keep_warm::Status) -> &'static str {
    if kept.follows_setting {
        "Set in Settings for every session."
    } else {
        "Set for this session."
    }
}

/// A keep-warm choice with its timer menu label, label beside "Keep warm"
/// in Session info, and command.
pub type KeepWarmChoice = (&'static str, &'static str, &'static str);

/// Lists the same options as the web page. When keep-warm is `on`, offers
/// Stop. Otherwise offers one or eight hours.
pub fn keep_warm_choices(on: bool) -> &'static [KeepWarmChoice] {
    if on {
        &[("Stop", "Stop", "/keep-warm off")]
    } else {
        &[
            ("Keep warm for 1 hour", "For 1 hour", "/keep-warm 1h"),
            ("Keep warm for 8 hours", "For 8 hours", "/keep-warm 8h"),
        ]
    }
}

/// Builds the timer with an explanatory tooltip and a menu that sends
/// keep-warm commands to `session`.
pub fn cache_timer(
    timer: CacheTimer,
    cache: &CacheStatus,
    now: i64,
    session: Option<Entity<LiveSession>>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let times = Times::of(cx);
    let choices = keep_warm_choices(cache.keep_warm.is_some());
    // What a refresh costs, beside the choices that start them.
    let each = refresh_each(cache).filter(|_| cache.keep_warm.is_none());
    Button::new("status-cache")
        .ghost()
        .xsmall()
        .font_features(tabular_figures())
        .text_color(if timer.warns() {
            theme.warning
        } else {
            theme.muted_foreground
        })
        .icon(Icon::new(gpui_kit::assets::IconName::Timer).xsmall())
        .label(cache_label(timer, now, &times))
        .tooltip(cache_tooltip(timer, cache, now, &times))
        .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
            for (name, _, command) in choices {
                let session = session.clone();
                menu = menu.item(
                    PopupMenuItem::new(*name)
                        .disabled(session.is_none())
                        .on_click(move |_, window, cx| {
                            if let Some(session) = &session {
                                run(session, command, window, cx);
                            }
                        }),
                );
            }
            if let Some(each) = &each {
                menu = menu
                    .item(PopupMenuItem::separator())
                    .item(PopupMenuItem::label(each.clone()));
            }
            menu
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{cache_label, cache_tooltip, keep_warm_choices, keep_warm_origin, keep_warm_state};
    use crate::figures::{Times, Zone};
    use crate::prefs::HourCycle;
    use arko::cache_timer::CacheTimer;
    use arko::remote::CacheStatus;
    use std::time::Duration;

    fn cache(lifetime_minutes: u64, refreshed_at: i64) -> CacheStatus {
        CacheStatus {
            lifetime: Some(Duration::from_secs(lifetime_minutes * 60)),
            refreshed_at: Some(refreshed_at),
            tokens: Some(180_000),
            read: Some(170_000),
            written: Some(10_000),
            miss_cost: Some(0.9),
            refresh_cost: Some(0.04),
            on_plan: None,
            keep_warm: None,
        }
    }

    /// Match Arko's expiry time 30 seconds before the cache lifetime
    /// ends.
    #[test]
    fn the_cache_timer_lapses_early_as_arko_counts_it() {
        let cache = cache(5, 0);
        let timer = CacheTimer::of(&cache, false, 0).unwrap();
        assert_eq!(timer.label(), "cache 4:30");
        assert_eq!(
            CacheTimer::of(&cache, false, 270_000),
            Some(CacheTimer::Expired)
        );
    }

    #[test]
    fn the_cache_timers_tooltip_says_until_when_and_what_a_miss_costs() {
        let times = Times {
            hour_cycle: HourCycle::Twelve,
            zone: Zone::Named(jiff::tz::TimeZone::get("America/Denver").unwrap()),
        };
        assert_eq!(
            cache_tooltip(CacheTimer::Expired, &cache(5, 0), 400_000, &times),
            "The next message re-caches about 180k tokens, ≈ $0.90."
        );
        // The five-minute cache refreshed at 2:00PM on Oct 16, 2026 in
        // Denver. It expires 30 seconds early. Future times include the
        // time zone.
        let refreshed = 1_792_180_800_000;
        let counting = cache_tooltip(
            CacheTimer::Counting { left: 270_000 },
            &cache(5, refreshed),
            refreshed,
            &times,
        );
        assert!(
            counting.starts_with("The prompt cache keeps this conversation until 2:04PM MDT."),
            "{counting}"
        );
        let mut on_plan = cache(5, 0);
        on_plan.miss_cost = None;
        on_plan.refresh_cost = None;
        on_plan.on_plan = Some("your Claude plan");
        assert_eq!(
            cache_tooltip(CacheTimer::Expired, &on_plan, 400_000, &times),
            "The next message re-caches about 180k tokens of your Claude plan."
        );
    }

    /// If keep-warm will refresh the cache before expiry, show its end
    /// time on the user's clock or the remaining refresh count. Include
    /// the cost per refresh in the tooltip.
    #[test]
    fn keep_warm_says_until_when_on_the_users_clock() {
        let mut times = Times {
            hour_cycle: HourCycle::Twelve,
            zone: Zone::Named(jiff::tz::TimeZone::get("America/Denver").unwrap()),
        };
        // 2:00PM in Denver on Oct 16, 2026, kept warm for eight hours.
        let now = 1_792_180_800_000;
        let until = CacheTimer::KeptWarm {
            ends_at: Some(now + 8 * 3_600_000),
            left: None,
        };
        assert_eq!(
            cache_label(until, now, &times),
            "cache warm until 10:00PM MDT"
        );
        assert_eq!(
            cache_tooltip(until, &cache(5, now), now, &times),
            "Keep-warm refreshes the prompt cache before it expires, until 10:00PM MDT. Each refresh ≈ $0.04."
        );
        times.hour_cycle = HourCycle::TwentyFour;
        assert_eq!(
            cache_label(until, now, &times),
            "cache warm until 22:00 MDT"
        );
        // Past midnight, it names the day.
        let tomorrow = CacheTimer::KeptWarm {
            ends_at: Some(now + 12 * 3_600_000),
            left: None,
        };
        assert_eq!(
            cache_label(tomorrow, now, &times),
            "cache warm until Sat 02:00 MDT"
        );
        let counted = CacheTimer::KeptWarm {
            ends_at: None,
            left: Some(9),
        };
        assert_eq!(
            cache_label(counted, now, &times),
            "cache warm, 9 refreshes left"
        );
        assert!(!counted.warns());
        let mut on_plan = cache(5, now);
        on_plan.refresh_cost = None;
        on_plan.on_plan = Some("your Claude plan");
        assert_eq!(
            cache_tooltip(counted, &on_plan, now, &times),
            "Keep-warm refreshes the prompt cache before it expires, 9 more times. Each refresh reads 180k cached tokens of your Claude plan."
        );
        let last = CacheTimer::KeptWarm {
            ends_at: None,
            left: Some(1),
        };
        assert_eq!(cache_label(last, now, &times), "cache warm, 1 refresh left");
    }

    /// Show who chose keep-warm and the end time or remaining refresh
    /// count in Session info. The countdown tooltip explains when
    /// keep-warm is waiting for the next message.
    #[test]
    fn keep_warm_says_its_state_and_whose_choice_it_is() {
        let times = Times {
            hour_cycle: HourCycle::Twelve,
            zone: Zone::Named(jiff::tz::TimeZone::get("America/Denver").unwrap()),
        };
        let now = 1_792_180_800_000;
        let mut kept = arko::keep_warm::Status::default();
        kept.ends_at = Some(now + 8 * 3_600_000);
        kept.next_at = Some(now + 240_000);
        let mut cache = cache(5, now);
        cache.keep_warm = Some(kept);
        assert_eq!(keep_warm_state(&cache, now, &times), "On until 10:00PM MDT");
        assert_eq!(keep_warm_origin(&kept), "Set for this session.");
        kept.follows_setting = true;
        assert_eq!(
            keep_warm_origin(&kept),
            "Set in Settings for every session."
        );
        kept.ends_at = None;
        kept.left = Some(9);
        cache.keep_warm = Some(kept);
        assert_eq!(
            keep_warm_state(&cache, now, &times),
            "On for 9 more refreshes"
        );
        for (left, said) in [
            (0, "On for 0 more refreshes"),
            (1, "On for 1 more refresh"),
            (2, "On for 2 more refreshes"),
        ] {
            kept.left = Some(left);
            cache.keep_warm = Some(kept);
            assert_eq!(keep_warm_state(&cache, now, &times), said);
        }
        cache.keep_warm = None;
        assert_eq!(keep_warm_state(&cache, now, &times), "Off");

        kept.next_at = None;
        kept.waits = true;
        cache.keep_warm = Some(kept);
        let counting = cache_tooltip(CacheTimer::Counting { left: 60_000 }, &cache, now, &times);
        assert!(
            counting.ends_with(
                " Keep-warm waits for your next message, as Arko can’t tell how long ago the cache was used."
            ),
            "{counting}"
        );
    }

    /// Match the web page's commands. The menu stops keep-warm if active
    /// or starts it for one or eight hours otherwise.
    #[test]
    fn the_timers_menu_offers_what_the_web_pages_does() {
        assert_eq!(
            keep_warm_choices(false),
            [
                ("Keep warm for 1 hour", "For 1 hour", "/keep-warm 1h"),
                ("Keep warm for 8 hours", "For 8 hours", "/keep-warm 8h")
            ]
        );
        assert_eq!(
            keep_warm_choices(true),
            [("Stop", "Stop", "/keep-warm off")]
        );
    }
}
