//! A device opening a session link waits for the user's approval. Its
//! request appears in a card above the message box separate from the
//! approval tray. In the Web page panel the card replaces the QR code.
//!
//! Allow and Deny accept clicks only after the request line and buttons
//! have been fully visible together for half a second. The line
//! identifies the device and the origin of the request. [`Sight`]
//! accounts for clipping and anything covering the edges of the card. The
//! wait restarts if the request leaves view too early.
//!
//! In short windows, the card first omits the explanation of what
//! approval means. If necessary it shortens the request line to just the
//! device and address so the line and buttons can stay visible together.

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

/// How long the request line and buttons must be visible together before
/// a click counts. This prevents clicks meant for something else from
/// answering a new request.
const READ: Duration = Duration::from_millis(ShownApprovals::READ_MS);

/// How much of the card to show. Show the full card when it fits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Layout {
    #[default]
    Full,
    /// Less space between the request line and the buttons.
    Compact,
    /// Only the device, address, and buttons.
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

/// The bounds and clipping area of a card element in the last frame.
type Placed = Option<(Bounds<Pixels>, Bounds<Pixels>)>;

/// The request and layout retained between frames and the time when the
/// request line and buttons became visible together.
pub struct Sight {
    /// The engine and request number on the card.
    request: Option<(u64, u64)>,
    /// When the line and buttons first became fully visible together.
    since: Option<Instant>,
    layout: Layout,
    /// The window and rem sizes used for this layout. A change in either
    /// size gives the full card another chance to fit.
    chosen_for: Option<(Size<Pixels>, Pixels)>,
    /// The positions of the line and buttons in the current frame.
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

    /// Returns the layout for this frame. Tries the full card again if
    /// the window or rem size changed.
    fn layout(&mut self, window: &Window) -> Layout {
        let here = (window.viewport_size(), window.rem_size());
        if self.chosen_for.is_some_and(|chosen| chosen != here) {
            self.layout = Layout::Full;
            self.chosen_for = None;
        }
        self.layout
    }

    /// Checks whether the line and buttons for `request` fit together in
    /// this frame. If not, tries a tighter layout in the next frame.
    ///
    /// `exposed` indicates that the card's view is visible in the active
    /// window. `inset` accounts for space at the top and bottom of the
    /// clip area where the composer and transcript cover the scroll
    /// area's shadows.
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

    /// Checks whether `request` has been visible long enough to answer.
    fn ready(&self, request: (u64, u64), now: Instant) -> bool {
        self.request == Some(request) && self.since.is_some_and(|since| now >= since + READ)
    }
}

/// The first pending device request with Deny and Allow buttons.
#[derive(IntoElement)]
pub struct DeviceCard {
    session: Entity<LiveSession>,
    /// Whether to omit the card's border and shadow inside the Web page
    /// panel.
    bare: bool,
    /// Whether the card's view is visible in the window.
    exposed: bool,
    /// How much of the clipping area is covered at each edge.
    inset: Pixels,
}

impl DeviceCard {
    /// Creates a card for the first device waiting on `session`. It
    /// displays nothing if there are no pending requests.
    pub fn new(session: &Entity<LiveSession>) -> Self {
        Self {
            session: session.clone(),
            bare: false,
            exposed: true,
            inset: px(0.),
        }
    }

    /// Removes the border and shadow for use inside another surface.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// Sets whether the window shows the card's view. Use `false` while
    /// Settings covers it.
    pub fn exposed(mut self, exposed: bool) -> Self {
        self.exposed = exposed;
        self
    }

    /// Excludes the covered edges of the scroll area from the visible
    /// bounds by the given inset.
    pub fn inset(mut self, inset: Pixels) -> Self {
        self.inset = inset;
        self
    }

    /// Returns whether a device is waiting for access to `session`.
    pub fn shows(session: &Entity<LiveSession>, cx: &App) -> bool {
        !session.read(cx).devices().is_empty()
    }

    /// Returns IDs for the card, request line, and buttons. Settings ›
    /// Web page can show several cards at once, so each session gets
    /// distinct IDs in that panel.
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
            // Record the line's position to check whether it's visible.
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
