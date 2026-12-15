//! The status bar shows the main agent's context usage as a ring and a
//! label ("142k / 1M"). A tick marks the handover size. The ring warns at
//! 90% of that size.
//!
//! The popover breaks down the latest request by section and compares the
//! context size with the handover threshold. It also shows cache reads
//! and writes, plan usage windows, and an option to hand over now.

use std::sync::Arc;

use arko::remote::Reading;
use gpui_kit::component::progress::{ProgressCircle, ProgressSegment, UsageBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::figures::{self, exact, tokens};
use crate::live::LiveSession;
use crate::status_bar::tabular_figures;

/// The main agent's context usage, model window, and threshold for
/// handover or Claude Code compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextSize {
    /// Input tokens in the latest request.
    pub tokens: usize,
    /// The model's context window, if known.
    pub window: Option<usize>,
    /// The handover size, if known.
    pub handover_at: Option<usize>,
    /// Claude Code compacts the conversation at that size.
    pub compacts: bool,
    /// Whether this is a chat. At the threshold the model writes a
    /// summary and the chat continues from it.
    pub chat: bool,
}

impl ContextSize {
    /// Returns context figures from `reading` once a request has reported
    /// its size.
    pub fn of(reading: &Reading) -> Option<Self> {
        let tokens = reading.context_tokens?;
        let handover_at = Some(reading.settings.handover_at).filter(|at| *at > 0);
        Some(Self {
            tokens,
            window: reading.context_window.filter(|window| *window > 0),
            handover_at,
            compacts: reading.models.main.starts_with("cc:") && reading.settings.cc_compact,
            chat: false,
        })
    }

    /// Marks the figures as belonging to a chat when passed `true`. Chats
    /// summarize at the handover size.
    pub fn in_chat(mut self, chat: bool) -> Self {
        self.chat = chat;
        self
    }

    /// Returns the percentage of the context window in use (0–100) if the
    /// window size is known.
    pub fn percent(&self) -> Option<f32> {
        self.window
            .map(|window| (self.tokens as f32 / window as f32 * 100.).clamp(0., 100.))
    }

    /// Returns the handover tick position as a percentage of the window.
    pub fn tick(&self) -> Option<f32> {
        let (window, at) = (self.window?, self.handover_at?);
        Some((at as f32 / window as f32 * 100.).clamp(0., 100.))
    }

    /// Returns whether context usage has reached the ring's warning
    /// threshold of 90% of the handover size.
    pub fn near_handover(&self) -> bool {
        self.handover_at
            .is_some_and(|at| self.tokens.saturating_mul(10) >= at.saturating_mul(9))
    }

    /// Formats the context label ("142k / 1M" or "142k" if the window
    /// size is unknown).
    pub fn label(&self) -> String {
        match self.window {
            Some(window) => format!("{} / {}", tokens(self.tokens), tokens(window)),
            None => tokens(self.tokens),
        }
    }

    /// Describes the action at the handover size ("hands over at 950k",
    /// "compacts at 950k", or "summarizes at 950k").
    pub fn at_handover(&self) -> Option<String> {
        let verb = if self.compacts {
            "compacts"
        } else if self.chat {
            "summarizes"
        } else {
            "hands over"
        };
        self.handover_at
            .map(|at| format!("{verb} at {}", tokens(at)))
    }

    /// Formats exact counts and usage ("142,318 of 1,000,000 tokens · 14%
    /// · hands over at 950k").
    pub fn exact(&self) -> String {
        let mut parts = vec![match self.window {
            Some(window) => format!("{} of {} tokens", exact(self.tokens), exact(window)),
            None => format!("{} tokens", exact(self.tokens)),
        }];
        if let Some(percent) = self.percent() {
            parts.push(figures::percent(percent as f64));
        }
        parts.extend(self.at_handover());
        parts.join(" · ")
    }
}

/// Estimated token counts by section of the main agent's latest request.
/// The total matches the provider's count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Split {
    pub instructions: usize,
    pub conversation: usize,
    pub tool_results: usize,
    pub images: usize,
}

impl Split {
    /// Estimates the breakdown of the latest request if `reading`
    /// contains measurements. Converts bytes per section to tokens and
    /// scales the estimates to sum to the provider's context token count.
    pub fn of(reading: &Reading) -> Option<Self> {
        let request = reading.last_request.as_ref()?;
        let sizes = request.sizes.as_ref()?;
        let per_token = if request.bytes_per_token > 0. {
            request.bytes_per_token
        } else {
            4.
        };
        let estimate = |bytes: usize| bytes as f64 / per_token;
        let parts = [
            estimate(sizes.system_prompt + sizes.tool_definitions),
            estimate(sizes.user_text + sizes.assistant_text + sizes.tool_calls),
            estimate(sizes.tool_results),
            sizes.image_tokens as f64,
        ];
        let sum: f64 = parts.iter().sum();
        if sum <= 0. {
            return None;
        }
        let scale = reading
            .context_tokens
            .map_or(1., |measured| measured as f64 / sum);
        let [instructions, conversation, tool_results, images] =
            parts.map(|part| (part * scale).round() as usize);
        Some(Self {
            instructions,
            conversation,
            tool_results,
            images,
        })
    }

    /// Returns each named section in display order.
    pub fn parts(&self) -> [(&'static str, usize); 4] {
        [
            ("System prompt and tools", self.instructions),
            ("Conversation", self.conversation),
            ("Tool results", self.tool_results),
            ("Images", self.images),
        ]
    }
}

/// Builds the ring and label that open the context popover. Calls
/// `details` at render time to use the latest status.
pub fn context_button(
    context: ContextSize,
    details: impl Fn(&App) -> ContextDetails + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let color = if context.near_handover() {
        theme.warning
    } else {
        theme.progress_bar
    };
    let ring = ProgressCircle::new("context-ring")
        .size(rems(1.))
        .value(context.percent().unwrap_or(0.))
        .color(color)
        .when_some(context.tick(), |this, tick| this.tick(tick))
        .accessibility_label("Context")
        .accessibility_value(context.exact());
    Popover::new("context-popover")
        .anchor(Anchor::BottomRight)
        .trigger(
            Button::new("status-context")
                .ghost()
                .xsmall()
                .tooltip(context.exact())
                .child(
                    h_flex()
                        .gap_1p5()
                        .font_features(tabular_figures())
                        .when(context.window.is_some(), |this| this.child(ring))
                        .child(context.label()),
                ),
        )
        .content(move |_, _, cx| details(cx))
        .into_any_element()
}

/// The context popover shows the estimated breakdown of the main agent's
/// latest request, context usage relative to the handover size, cache
/// reads and writes, and plan usage windows. It also offers Hand over now.
#[derive(IntoElement)]
pub struct ContextDetails {
    reading: Arc<Reading>,
    now: i64,
    /// The target session for Hand over now. A preview has none.
    session: Option<Entity<LiveSession>>,
}

impl ContextDetails {
    pub fn new(reading: &Arc<Reading>, now: i64) -> Self {
        Self {
            reading: reading.clone(),
            now,
            session: None,
        }
    }

    /// Sets the session whose context is shown and which Hand over now
    /// acts on.
    pub fn session(mut self, session: &Entity<LiveSession>) -> Self {
        self.session = Some(session.clone());
        self
    }
}

impl RenderOnce for ContextDetails {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let reading = &self.reading;
        let chat = self
            .session
            .as_ref()
            .is_some_and(|session| session.read(cx).mode() == crate::backend::Mode::Chat);
        let context = ContextSize::of(reading).map(|context| context.in_chat(chat));
        let muted = theme.muted_foreground;
        let colors = [theme.chart_1, theme.chart_2, theme.chart_3, theme.chart_4];
        let window = context.and_then(|context| context.window);
        // Scale the bars to the model's context window. Fall back to the
        // handover size and then to current usage.
        let whole = window
            .or(context.and_then(|context| context.handover_at))
            .or(context.map(|context| context.tokens))
            .unwrap_or(1)
            .max(1) as f32;
        let share = |tokens: usize| tokens as f32 / whole * 100.;

        let split = context.map(|context| {
            let bar = UsageBar::new("context-split", "Context").value_text(context.label());
            let bar = match Split::of(reading) {
                Some(split) => bar.segments(
                    split
                        .parts()
                        .into_iter()
                        .zip(colors)
                        .filter(|((_, tokens), _)| *tokens > 0)
                        .map(|((name, tokens), color)| {
                            ProgressSegment::new(share(tokens), color)
                                .with_label(name)
                                .with_value_text(format!("about {}", figures::tokens(tokens)))
                        }),
                ),
                None => bar.value(share(context.tokens)),
            };
            // The tick marks the handover size used as the scale for the bar
            // below.
            bar.when_some(context.tick().filter(|_| window.is_some()), |bar, tick| {
                bar.tick(tick)
            })
        });
        let handover = context.and_then(|context| {
            let at = context.handover_at?;
            let percent = (context.tokens as f32 / at as f32 * 100.).clamp(0., 100.);
            let verb = if context.compacts {
                "Until compaction"
            } else if context.chat {
                "Until the summary"
            } else {
                "Until the handover"
            };
            Some(
                UsageBar::new("context-handover", verb)
                    .small()
                    .value(percent)
                    .value_text(format!(
                        "{} / {}",
                        figures::tokens(context.tokens),
                        figures::tokens(at)
                    ))
                    .when(context.near_handover(), |bar| bar.color(theme.warning)),
            )
        });
        let cache = match (reading.cache.read, reading.cache.written) {
            (None, None) => None,
            (read, written) => Some(format!(
                "Last request’s cache · {} read · {} written",
                figures::tokens(read.unwrap_or(0)),
                figures::tokens(written.unwrap_or(0))
            )),
        };
        let times = figures::Times::of(cx);
        let plans: Vec<AnyElement> = reading
            .plans
            .iter()
            .enumerate()
            .map(|(ix, plan)| {
                v_flex()
                    .gap_2()
                    .child(div().text_xs().text_color(muted).child(plan.plan.clone()))
                    .children(plan.windows.iter().enumerate().map(|(jx, window)| {
                        UsageBar::new(
                            ("plan-window", ix * 16 + jx),
                            format!("{} limit", window.label),
                        )
                        .small()
                        .value(window.used_percent as f32)
                        .value_text(figures::percent(window.used_percent))
                        .when(window.used_percent >= 80., |bar| bar.color(theme.warning))
                        .when_some(window.resets_at, |bar, at| {
                            bar.description(format!(
                                "Resets {}",
                                figures::resets(at, self.now, &times)
                            ))
                        })
                    }))
                    // A ChatGPT plan's credits, and the logins set aside.
                    .children(figures::plan_extras(plan).map(|extras| {
                        let mut chars = extras.chars();
                        let line: String = chars
                            .next()
                            .map(|first| first.to_uppercase().chain(chars).collect())
                            .unwrap_or_default();
                        div()
                            .id(SharedString::from(format!("plan-extras-{ix}")))
                            .test_support()
                            .text_xs()
                            .text_color(muted)
                            .child(line)
                    }))
                    .into_any_element()
            })
            .collect();
        let session = self.session.clone();
        v_flex()
            .id("context-details")
            .test_support()
            .w(rems(20.))
            .gap_3()
            .children(split)
            .children(handover)
            .when_some(cache, |this, cache| {
                this.child(div().text_xs().text_color(muted).child(cache))
            })
            .children(plans)
            .child(
                h_flex().justify_end().child(
                    Button::new("hand-over-now")
                        .outline()
                        .small()
                        .label(if chat { "Summarize now" } else { "Hand over now" })
                        .tooltip(if chat {
                            "The model writes a summary, and the chat goes on from it in a fresh conversation"
                        } else {
                            "The agent writes a report and goes on from it in a fresh conversation"
                        })
                        .disabled(session.is_none())
                        .on_click(move |_, window, cx| {
                            if let Some(session) = &session {
                                crate::status_bar::run(session, "/handover", window, cx);
                            }
                        }),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{ContextSize, Split};
    use arko::remote::{LiveSettings, Models, Reading};

    fn reading(tokens: usize, window: usize, handover: usize) -> Reading {
        Reading {
            context_tokens: Some(tokens),
            context_window: Some(window),
            settings: LiveSettings {
                handover_at: handover,
                ..LiveSettings::default()
            },
            ..Reading::default()
        }
    }

    #[test]
    fn the_context_reads_against_the_window_with_the_handover_marked() {
        let context = ContextSize::of(&reading(142_318, 1_000_000, 950_000)).unwrap();
        assert_eq!(context.label(), "142k / 1M");
        assert!((context.percent().unwrap() - 14.2318).abs() < 1e-4);
        assert_eq!(context.tick(), Some(95.));
        assert!(!context.near_handover());
        assert_eq!(
            context.exact(),
            "142,318 of 1,000,000 tokens · 14% · hands over at 950k"
        );
        // The ring warns at 90% of the handover size.
        assert!(
            ContextSize::of(&reading(855_000, 1_000_000, 950_000))
                .unwrap()
                .near_handover()
        );
        assert!(
            !ContextSize::of(&reading(854_000, 1_000_000, 950_000))
                .unwrap()
                .near_handover()
        );
        // Hide the ring until there's a measurement.
        assert_eq!(ContextSize::of(&Reading::default()), None);
        // Claude Code compacting.
        let mut cc = reading(1_000, 200_000, 150_000);
        cc.models = Models {
            main: "cc:claude-opus-5-5".into(),
            ..Models::default()
        };
        cc.settings.cc_compact = true;
        assert_eq!(
            ContextSize::of(&cc).unwrap().at_handover().as_deref(),
            Some("compacts at 150k")
        );
        // Show only the count if the window size is unknown.
        let mut unknown = reading(8_200, 0, 0);
        unknown.context_window = None;
        let context = ContextSize::of(&unknown).unwrap();
        assert_eq!(context.label(), "8.2k");
        assert_eq!(context.percent(), None);
        assert_eq!(context.exact(), "8,200 tokens");
    }

    /// A chat summarizes at the handover size.
    #[test]
    fn a_chat_summarizes_at_the_handover_size() {
        let context = ContextSize::of(&reading(142_318, 1_000_000, 950_000))
            .unwrap()
            .in_chat(true);
        assert_eq!(context.at_handover().as_deref(), Some("summarizes at 950k"));
        assert!(context.exact().ends_with("summarizes at 950k"));
    }

    #[test]
    fn the_split_is_scaled_to_the_measured_size() {
        let mut reading = reading(10_000, 200_000, 150_000);
        reading.last_request = Some(arko::remote::LastRequest {
            at: 0,
            model: "claude-opus-5-5".into(),
            sizes: Some(Default::default()),
            bytes_per_token: 4.,
        });
        assert_eq!(Split::of(&reading), None, "nothing measured");
        let sizes = reading
            .last_request
            .as_mut()
            .and_then(|request| request.sizes.as_mut())
            .unwrap();
        sizes.system_prompt = 4_000;
        sizes.tool_definitions = 4_000;
        sizes.user_text = 8_000;
        sizes.tool_results = 16_000;
        sizes.image_tokens = 2_000;
        // The estimates (2k + 2k + 4k + 2k) match the 10k measurement.
        // Keep them unchanged.
        assert_eq!(
            Split::of(&reading),
            Some(Split {
                instructions: 2_000,
                conversation: 2_000,
                tool_results: 4_000,
                images: 2_000,
            })
        );
        // A measurement twice the estimate doubles each part.
        reading.context_tokens = Some(20_000);
        assert_eq!(Split::of(&reading).unwrap().tool_results, 8_000);
    }
}
