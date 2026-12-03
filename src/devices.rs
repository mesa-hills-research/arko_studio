//! A device that opened a link to the session's web page and waits for the
//! user to let it in, in a card above the message box, apart from the
//! approval tray, and in the Web page panel in place of the QR code.
//!
//! Allow and Deny take a click only once the request could be read: its
//! line, which names the device and where it asked from, and the buttons
//! have been whole in sight together for half a second, within everything
//! that clips the card and clear of what covers its edges ([`Sight`]). A
//! request that leaves sight before then waits again. Where the window
//! is too short for the card, it drops the sentence of what allowing
//! means, then the rest of the request's line but the device and its
//! address, so the line and the buttons can always be in sight together.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use arko::approvals::ShownApprovals;
use arko::remote::{ALLOW_DEVICE, DENY_DEVICE, DEVICE_ALLOWS};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::live::LiveSession;

/// How long a request's line and buttons show together before they take a
/// click, so a click meant for something else can't answer it.
const READ: Duration = Duration::from_millis(ShownApprovals::READ_MS);

/// How much of the card shows, all of it where there is room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Layout {
    #[default]
    Full,
    /// The request's line and the buttons, closer together.
    Compact,
    /// The device and its address, and the buttons.
    Tight,
}

impl Layout {
    fn tighter(self) -> Option<Self> {
        match self {
            Layout::Full => Some(Layout::Compact),
            Layout::Compact => Some(Layout::Tight),
            Layout::Tight => None,
        }
    }
}

/// Where a part of the card was placed in the last frame, with what of
/// the window it could be seen in (everything that clips it).
type Placed = Option<(Bounds<Pixels>, Bounds<Pixels>)>;

/// What a card keeps between frames: the request it shows, since when its
/// line and buttons have been in sight together, and the layout that lets
/// them be.
pub struct Sight {
    /// The request shown, by its engine and its number.
    request: Option<(u64, u64)>,
    /// Since when the line and the buttons have been whole in sight
    /// together.
    since: Option<Instant>,
    layout: Layout,
    /// The window's size and rem the layout was chosen for. Another size
    /// tries all of the card again.
    chosen_for: Option<(Size<Pixels>, Pixels)>,
    /// The line and the buttons, as their frame placed them.
    line: Rc<RefCell<Placed>>,
    buttons: Rc<RefCell<Placed>>,
    /// Draws again once the request can be answered.
    timer: Option<Task<()>>,
}

impl Sight {
    fn new() -> Self {
        Self {
            request: None,
            since: None,
            layout: Layout::Full,
            chosen_for: None,
            line: Rc::default(),
            buttons: Rc::default(),
            timer: None,
        }
    }

    /// The layout for this frame. A window of another size than the one
    /// it was chosen for tries all of the card again.
    fn layout(&mut self, window: &Window) -> Layout {
        let here = (window.viewport_size(), window.rem_size());
        if self.chosen_for.is_some_and(|chosen| chosen != here) {
            self.layout = Layout::Full;
            self.chosen_for = None;
        }
        self.layout
    }

    /// Takes where the frame placed the line and the buttons of `request`.
    /// `exposed` says the card can be seen at all (its view shows in the
    /// active window), and `inset` how far the edges of what clips it are
    /// covered (the composer and the transcript over the scroll's shadow
    /// room). Where the two can't be in sight together, the next frame
    /// shows less of the card.
    fn placed(
        &mut self,
        request: (u64, u64),
        exposed: bool,
        inset: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let line = self.line.borrow_mut().take();
        let buttons = self.buttons.borrow_mut().take();
        if self.request != Some(request) {
            self.request = Some(request);
            self.since = None;
        }
        let (Some((line, line_seen)), Some((buttons, buttons_seen))) = (line, buttons) else {
            self.since = None;
            return;
        };
        let room = |seen: Bounds<Pixels>| {
            let top = seen.top() + inset;
            (top, (seen.bottom() - inset).max(top))
        };
        let whole = |part: Bounds<Pixels>, seen: Bounds<Pixels>| {
            let (top, bottom) = room(seen);
            part.size.height > px(0.)
                && part.top() >= top - px(1.)
                && part.bottom() <= bottom + px(1.)
                && part.left() >= seen.left() - px(1.)
                && part.right() <= seen.right() + px(1.)
        };
        // Too tall to show together, however it scrolls.
        let (top, bottom) = room(line_seen);
        if buttons.bottom() - line.top() > bottom - top + px(1.)
            && let Some(tighter) = self.layout.tighter()
        {
            self.layout = tighter;
            self.chosen_for = Some((window.viewport_size(), window.rem_size()));
            self.since = None;
            self.timer = None;
            cx.notify();
            return;
        }
        let together = exposed
            && window.is_window_active()
            && whole(line, line_seen)
            && whole(buttons, buttons_seen);
        if !together {
            self.since = None;
            self.timer = None;
            return;
        }
        if self.since.is_none() {
            self.since = Some(cx.background_executor().now());
            self.timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(READ).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            }));
        }
    }

    /// Whether `request` has been in sight long enough to answer.
    fn ready(&self, request: (u64, u64), now: Instant) -> bool {
        self.request == Some(request) && self.since.is_some_and(|since| now >= since + READ)
    }
}

/// The first device that waits, with Deny and Allow.
#[derive(IntoElement)]
pub struct DeviceCard {
    session: Entity<LiveSession>,
    /// Drawn inside another surface (the Web page panel), without a card's
    /// own border and shadow.
    bare: bool,
    /// The card can be seen at all, as its view shows in the window.
    exposed: bool,
    /// How far the edges of what clips the card are covered.
    inset: Pixels,
}

impl DeviceCard {
    /// The card of `session`'s first device that waits, or nothing while
    /// none does.
    pub fn new(session: &Entity<LiveSession>) -> Self {
        Self {
            session: session.clone(),
            bare: false,
            exposed: true,
            inset: px(0.),
        }
    }

    /// Without a card's own border and shadow, inside another surface.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// Whether the card can be seen at all, as its view shows in the
    /// window (`false` while Settings shows in its place).
    pub fn exposed(mut self, exposed: bool) -> Self {
        self.exposed = exposed;
        self
    }

    /// How far what covers the edges of the scroll the card is in reaches
    /// into it, which doesn't count as in sight.
    pub fn inset(mut self, inset: Pixels) -> Self {
        self.inset = inset;
        self
    }

    /// Whether `session` has a device that waits.
    pub fn shows(session: &Entity<LiveSession>, cx: &App) -> bool {
        !session.read(cx).devices().is_empty()
    }

    /// The names of the card, its line and its buttons, of their own in a
    /// panel, where several sessions' cards may show at once (Settings ›
    /// Web page).
    fn ids(&self) -> [ElementId; 5] {
        if !self.bare {
            return [
                "device-card".into(),
                "device-line".into(),
                "device-allows".into(),
                "device-deny".into(),
                "device-allow".into(),
            ];
        }
        let session = self.session.entity_id().as_u64();
        [
            "web-page-device",
            "web-page-device-line",
            "web-page-device-allows",
            "web-page-device-deny",
            "web-page-device-allow",
        ]
        .map(|name| ElementId::NamedInteger(name.into(), session))
    }
}

impl RenderOnce for DeviceCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let [card_id, line_id, allows_id, deny_id, allow_id] = self.ids();
        let live = self.session.read(cx);
        let devices = live.devices();
        let count = devices.len();
        let Some(request) = devices.first().map(|request| (*request).clone()) else {
            return div().into_any_element();
        };
        let key = (live.engine_attempt(), request.id);
        let session_id = self.session.entity_id().as_u64();
        let sight = window.use_keyed_state(
            ElementId::NamedInteger("device-sight".into(), session_id),
            cx,
            |_, _| Sight::new(),
        );
        let layout = sight.update(cx, |sight, _| sight.layout(window));
        let now = cx.background_executor().now();
        let ready = sight.read(cx).ready(key, now);
        let (line_placed, buttons_placed) = {
            let sight = sight.read(cx);
            (sight.line.clone(), sight.buttons.clone())
        };
        let theme = cx.theme();
        let asks = request.asks();
        let id = request.id;
        let answer = |allow: bool| {
            let session = self.session.clone();
            let sight = sight.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let now = cx.background_executor().now();
                if sight.read(cx).ready(key, now) {
                    session.update(cx, |session, cx| session.answer_device(id, allow, cx));
                }
            }
        };
        let line = match layout {
            Layout::Tight => request.named(),
            _ => asks.clone(),
        };
        let (exposed, inset) = (self.exposed, self.inset);
        v_flex()
            .id(card_id)
            .test_support()
            .role(Role::Group)
            .aria_label(asks)
            .w_full()
            .map(|this| match layout {
                Layout::Full => this.gap_2(),
                _ => this.gap_1(),
            })
            .when(!self.bare, |this| {
                this.map(|this| match layout {
                    Layout::Full => this.p_3(),
                    _ => this.p_2(),
                })
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius_lg)
                .shadow_md()
            })
            // Where the line is placed, which says whether it's in sight.
            .child(
                div()
                    .on_children_prepainted(move |bounds, window, _| {
                        let seen = window.content_mask().bounds;
                        *line_placed.borrow_mut() = bounds.first().map(|line| (*line, seen));
                    })
                    .child(
                        div()
                            .id(line_id)
                            .test_support()
                            .text_sm()
                            .font_medium()
                            .child(line),
                    ),
            )
            .when(layout == Layout::Full, |this| {
                this.child(
                    div()
                        .id(allows_id)
                        .test_support()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(DEVICE_ALLOWS),
                )
                .when(count > 1, |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("1 of {count}")),
                    )
                })
            })
            .child(
                div()
                    .on_children_prepainted(move |bounds, window, _| {
                        let seen = window.content_mask().bounds;
                        *buttons_placed.borrow_mut() =
                            bounds.first().map(|buttons| (*buttons, seen));
                    })
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new(deny_id)
                                    .outline()
                                    .small()
                                    .label(DENY_DEVICE)
                                    .disabled(!ready)
                                    .on_click(answer(false)),
                            )
                            .child(
                                Button::new(allow_id)
                                    .primary()
                                    .small()
                                    .label(ALLOW_DEVICE)
                                    .disabled(!ready)
                                    .on_click(answer(true)),
                            ),
                    ),
            )
            // Once the line and the buttons are placed, whether they're in
            // sight together.
            .child(
                canvas(
                    move |_, window, cx| {
                        sight.update(cx, |sight, cx| {
                            sight.placed(key, exposed, inset, window, cx)
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0(),
            )
            .into_any_element()
    }
}
