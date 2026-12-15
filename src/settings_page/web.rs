//! Settings › Web page controls whether sessions start sharing on open,
//! where they serve their pages, and what the pages allow. Each shared page
//! has links, a QR code, and the actions New key and Stop sharing.

use std::net::IpAddr;

use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::{ActiveTheme as _, IconName, StyledExt as _, v_flex};
use gpui_kit::*;

use super::fields::{self, TextKind, TextSetting};
use crate::live::{LiveSession, LiveSessions};
use crate::prefs::{self, DEFAULT_WEB_PAGE_ADDRESS, THIS_COMPUTER_ONLY};
use crate::web_page::WebPagePanel;

pub use crate::web_page::WHAT_IT_ALLOWS;

/// A sharing session with its title, web page, and devices awaiting approval.
type Shared = (
    Entity<LiveSession>,
    SharedString,
    arko::remote::Page,
    Vec<arko::remote::DeviceRequest>,
);

/// The address and port fields and the open sessions monitored for changes
/// in sharing.
pub struct WebPageSettings {
    address: TextSetting<String>,
    port: TextSetting<u16>,
    /// The preferences as the page last showed them.
    seen: prefs::Prefs,
    /// The last list of sessions sharing a page and the number of changes to
    /// that list.
    shared: Vec<Shared>,
    shared_revision: u64,
    _subscriptions: Vec<Subscription>,
    _sessions: Vec<Subscription>,
}

/// Returns the open sessions currently sharing a web page.
fn shared_now(cx: &App) -> Vec<Shared> {
    LiveSessions::all(cx)
        .into_iter()
        .filter_map(|session| {
            let live = session.read(cx);
            let page = live.reading().page.clone()?;
            let title = live.title().clone();
            let devices: Vec<_> = live.devices().into_iter().cloned().collect();
            Some((session, title, page, devices))
        })
        .collect()
}

impl WebPageSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = TextSetting::new(
            TextKind {
                get: |prefs| {
                    let address = prefs.web_page.address();
                    (address != DEFAULT_WEB_PAGE_ADDRESS).then(|| address.to_string())
                },
                set: |prefs, address| prefs.web_page.address = address,
                parse: parse_address,
                show: |address| address.clone(),
            },
            DEFAULT_WEB_PAGE_ADDRESS,
            window,
            cx,
        );
        let port = TextSetting::new(
            TextKind {
                get: |prefs| prefs.web_page.port,
                set: |prefs, port| prefs.web_page.port = port,
                parse: parse_port,
                show: |port| port.to_string(),
            },
            &arko::remote::DEFAULT_PORT.to_string(),
            window,
            cx,
        );
        let subscriptions = vec![
            fields::subscribe(|page: &mut Self| &mut page.address, address.input(), cx),
            fields::subscribe(|page: &mut Self| &mut page.port, port.input(), cx),
            cx.observe_global_in::<prefs::PrefsStore>(window, |this, window, cx| {
                if !super::shown_changed(&mut this.seen, cx) {
                    return;
                }
                this.address.follow(window, cx);
                this.port.follow(window, cx);
                cx.notify();
            }),
            cx.observe_global::<LiveSessions>(|this, cx| {
                this.hear_sessions(cx);
                this.sync_shared(cx);
            }),
        ];
        // Closing Settings saves pending edits.
        cx.on_release(|this, cx| {
            this.address.commit(cx);
            this.port.commit(cx);
        })
        .detach();
        let mut this = Self {
            address,
            port,
            seen: super::shown_prefs(prefs::get(cx)),
            shared: shared_now(cx),
            shared_revision: 0,
            _subscriptions: subscriptions,
            _sessions: Vec::new(),
        };
        this.hear_sessions(cx);
        this
    }

    /// Subscribes to each open session to track when sharing starts and
    /// stops.
    fn hear_sessions(&mut self, cx: &mut Context<Self>) {
        self._sessions = LiveSessions::all(cx)
            .iter()
            .map(|session| cx.observe(session, |this, _, cx| this.sync_shared(cx)))
            .collect();
    }

    /// Redraws when sharing starts, stops, or changes and when a device
    /// requests access or receives an answer. Other session changes such as
    /// streaming replies don't trigger a redraw. Each device card redraws
    /// itself when the request can be answered.
    fn sync_shared(&mut self, cx: &mut Context<Self>) {
        let shared = shared_now(cx);
        if shared != self.shared {
            self.shared = shared;
            self.shared_revision += 1;
            cx.notify();
        }
    }

    /// Returns any validation errors that prevent saving the address and
    /// port.
    pub fn errors(&self) -> [Option<SharedString>; 2] {
        [self.address.error(), self.port.error()]
    }

    pub fn page(&self, cx: &App) -> SettingPage {
        let defaults = prefs::WebPagePrefs::default();
        let shown = &prefs::get(cx).web_page;
        let errors = self.errors();
        let sharing = (
            shown.share_by_default,
            &shown.address,
            shown.port,
            errors.each_ref().map(|error| error.as_deref()),
        );
        let served = if self.shared.is_empty() {
            vec![
                SettingItem::new(
                    "No session is shared",
                    SettingField::render(|_, _, _| div()),
                )
                .description(
                    "A shared session’s links and QR code show here, and in its status bar.",
                )
                .keywords(["links", "qr code", "new key"]),
            ]
        } else {
            self.shared
                .iter()
                .cloned()
                .enumerate()
                .map(|(ix, (session, title, page, _))| {
                    SettingItem::render(move |_, _, cx| {
                        v_flex()
                            .id(("shared-session", ix))
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(title.clone()),
                            )
                            .child(WebPagePanel::new(&page).session(&session))
                    })
                    .keywords(["links", "qr code", "new key", "stop sharing"])
                })
                .collect()
        };
        SettingPage::new(super::PAGES[super::WEB_PAGE_PAGE]).icon(IconName::Globe).groups([
            SettingGroup::new()
                .key(super::group_key("Sharing", &sharing))
                .title("Sharing")
                .description(WHAT_IT_ALLOWS)
                .items([
                    super::switch(
                        "Share every session",
                        "Each session serves its web page as it opens, as arko --remote does. Off, a session serves it once you share it.",
                        |prefs| prefs.web_page.share_by_default,
                        |prefs, on| prefs.web_page.share_by_default = on,
                        defaults.share_by_default,
                    )
                    .keywords(["remote", "share", "phone", "browser"]),
                    self.address
                        .item("Address", "web-page-address")
                        .description(format!(
                            "Leave it empty to serve the page on every network this computer is on ({DEFAULT_WEB_PAGE_ADDRESS}), where devices on the same network, a VPN, or Tailscale can open a session’s link. {THIS_COMPUTER_ONLY} keeps it to this computer.",
                        ))
                        .keywords(["bind", "ip", "network", "remote"]),
                    self.port
                        .item("Port", "web-page-port")
                        .description(format!(
                            "Left empty, it’s {}, or any free port when that one is taken. A port set here goes to the first session that shares its page, and the others take any free port.",
                            arko::remote::DEFAULT_PORT
                        ))
                        .keywords(["bind", "remote"]),
                ]),
            SettingGroup::new()
                .key(super::group_key("Shared now", &self.shared_revision))
                .title("Shared now")
                .items(served),
        ])
    }
}

/// Parses the IP address for the web page. An empty field or the default
/// address selects all networks connected to this computer.
pub fn parse_address(text: &str) -> Result<Option<String>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let ip: IpAddr = text
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .map_err(|_| "Give an IP address, such as 0.0.0.0 or 127.0.0.1.".to_string())?;
    let ip = ip.to_string();
    Ok((ip != DEFAULT_WEB_PAGE_ADDRESS).then_some(ip))
}

/// Parses a port number. An empty field uses Arko's default.
pub fn parse_port(text: &str) -> Result<Option<u16>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<u16>()
        .ok()
        .filter(|port| *port > 0)
        .map(Some)
        .ok_or_else(|| "Give a port from 1 to 65535.".to_string())
}

#[cfg(test)]
mod tests {
    use super::{parse_address, parse_port};

    #[test]
    fn addresses_are_ip_addresses() {
        assert_eq!(parse_address(""), Ok(None));
        assert_eq!(parse_address(" 0.0.0.0 "), Ok(None), "the default");
        assert_eq!(parse_address("127.0.0.1"), Ok(Some("127.0.0.1".into())));
        assert_eq!(parse_address("[::1]"), Ok(Some("::1".into())));
        assert!(parse_address("my-laptop").is_err());
        assert!(parse_address("0.0.0.0:9000").is_err());
    }

    #[test]
    fn ports_are_from_1_to_65535() {
        assert_eq!(parse_port(""), Ok(None));
        assert_eq!(parse_port("9000"), Ok(Some(9000)));
        assert!(parse_port("0").is_err());
        assert!(parse_port("70000").is_err());
        assert!(parse_port("http").is_err());
    }
}
