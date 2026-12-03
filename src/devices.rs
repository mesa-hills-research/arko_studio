//! A device that opened a link to the session's web page and waits for the
//! user to let it in, in a card above the message box, apart from the
//! approval tray, and in the Web page panel in place of the QR code. Allow
//! and Deny take no click until the request has shown long enough to read
//! ([`LiveSession::device_ready`]).

use arko::remote::{ALLOW_DEVICE, DENY_DEVICE, DEVICE_ALLOWS};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::live::LiveSession;

/// The first device that waits, with Deny and Allow.
#[derive(IntoElement)]
pub struct DeviceCard {
    session: Entity<LiveSession>,
    /// Drawn inside another surface (the Web page panel), without a card's
    /// own border and shadow.
    bare: bool,
}

impl DeviceCard {
    /// The card of `session`'s first device that waits, or nothing while
    /// none does.
    pub fn new(session: &Entity<LiveSession>) -> Self {
        Self {
            session: session.clone(),
            bare: false,
        }
    }

    /// Without a card's own border and shadow, inside another surface.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// Whether `session` has a device that waits.
    pub fn shows(session: &Entity<LiveSession>, cx: &App) -> bool {
        !session.read(cx).devices().is_empty()
    }
}

impl DeviceCard {
    /// The card's element and its buttons' names, of their own in a panel,
    /// where several sessions' cards may show at once (Settings › Web page).
    fn ids(&self) -> [ElementId; 3] {
        if !self.bare {
            return [
                "device-card".into(),
                "device-deny".into(),
                "device-allow".into(),
            ];
        }
        let session = self.session.entity_id().as_u64();
        [
            "web-page-device",
            "web-page-device-deny",
            "web-page-device-allow",
        ]
        .map(|name| ElementId::NamedInteger(name.into(), session))
    }
}

impl RenderOnce for DeviceCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let [card_id, deny_id, allow_id] = self.ids();
        let live = self.session.read(cx);
        let devices = live.devices();
        let count = devices.len();
        let request = devices.first().map(|request| (*request).clone());
        let ready = request
            .as_ref()
            .is_some_and(|request| live.device_ready(request.id, cx));
        let Some(request) = request else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let asks = request.asks();
        let id = request.id;
        let answer = |allow: bool| {
            let session = self.session.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                session.update(cx, |session, cx| session.answer_device(id, allow, cx));
            }
        };
        v_flex()
            .id(card_id)
            .test_support()
            .role(Role::Group)
            .aria_label(asks.clone())
            .w_full()
            .gap_2()
            .when(!self.bare, |this| {
                this.p_3()
                    .bg(theme.popover)
                    .text_color(theme.popover_foreground)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius_lg)
                    .shadow_md()
            })
            .child(div().text_sm().font_medium().child(asks))
            .child(
                div()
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
            )
            .into_any_element()
    }
}
