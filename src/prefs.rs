//! Studio saves preferences in `<arko folder>/studio.json`. Each field
//! has a default so both newer and older versions can read the file.
//! Studio reads one field at a time. An unreadable value (for example, a
//! choice from a newer version or a number entered by hand) defaults
//! without affecting the other settings.
//!
//! Studio preserves unknown fields and unreadable values when saving
//! unless the user changed the corresponding setting. After a short
//! pause, a background thread writes a temporary file and renames it over
//! the old file so a crash can't leave a partial file.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, BorrowAppContext as _, Global, Task};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The delay between the last change and the next write.
pub const SAVE_DELAY: Duration = Duration::from_millis(400);

/// Everything Arko Studio remembers between runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub appearance: Appearance,
    pub input: Input,
    pub notifications: Notifications,
    pub window: Option<WindowPlacement>,
    pub sidebar: SidebarPrefs,
    pub workers_panel: PanelPrefs,
    /// The transcript detail level across all sessions.
    pub view: TranscriptView,
    pub sessions: SessionPrefs,
    /// Sharing sessions on the web page (Settings › Web page).
    pub web_page: WebPagePrefs,
    /// Defaults for new sessions.
    pub new_sessions: NewSessions,
    /// Which of Arko's built-in skills sessions get (Settings › Extensions).
    pub extensions: ExtensionsPrefs,
    pub advanced: AdvancedPrefs,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            appearance: Appearance::default(),
            input: Input::default(),
            notifications: Notifications::default(),
            window: None,
            sidebar: SidebarPrefs::default(),
            workers_panel: PanelPrefs::default(),
            view: TranscriptView::Full,
            sessions: SessionPrefs::default(),
            web_page: WebPagePrefs::default(),
            new_sessions: NewSessions::default(),
            extensions: ExtensionsPrefs::default(),
            advanced: AdvancedPrefs::default(),
        }
    }
}

/// The default address for sharing on every network connected to this
/// computer. A phone or another computer on the same network can open the
/// page.
pub const DEFAULT_WEB_PAGE_ADDRESS: &str = "0.0.0.0";

/// The address that keeps the web page to this computer.
pub const THIS_COMPUTER_ONLY: &str = "127.0.0.1";

/// The web page address and whether sharing starts when a session opens.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebPagePrefs {
    /// Every session serves its web page as it opens.
    pub share_by_default: bool,
    /// The IP address to serve on. `None` uses every connected network
    /// ([`DEFAULT_WEB_PAGE_ADDRESS`]). [`THIS_COMPUTER_ONLY`] restricts
    /// access to this computer. The file stores this field as `ip`.
    /// Earlier versions used `address` and defaulted to this computer
    /// only (see [`migrate`]).
    #[serde(rename = "ip", skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The port to use. `None` selects Arko's port (8765) or any free
    /// port if it's taken.
    pub port: Option<u16>,
}

impl WebPagePrefs {
    /// Returns the selected address or the default.
    pub fn address(&self) -> &str {
        self.address
            .as_deref()
            .map(str::trim)
            .filter(|address| !address.is_empty())
            .unwrap_or(DEFAULT_WEB_PAGE_ADDRESS)
    }

    /// Parses the selected IP address. Returns `None` for a host name or
    /// other non-IP value entered by hand.
    pub fn ip(&self) -> Option<std::net::IpAddr> {
        self.address()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse()
            .ok()
    }

    /// Builds the bind argument for `/remote` (for example, `0.0.0.0`,
    /// `0.0.0.0:9000`, `127.0.0.1` or `[::]:9000`). Always includes the
    /// address because Arko defaults to this computer only and a session
    /// can reuse its last address if none is supplied. An invalid IP
    /// address restricts sharing to this computer.
    pub fn bind_argument(&self) -> String {
        let ip = self
            .ip()
            .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
        match self.port {
            Some(port) => std::net::SocketAddr::new(ip, port).to_string(),
            None => ip.to_string(),
        }
    }
}

/// Migrates older preferences in place. The former `address` field
/// defaulted to this computer only and couldn't distinguish a local
/// choice from the default. Preserves the address as `ip` for a different
/// address or when automatic sharing was on. An inactive local default
/// follows the new default.
fn migrate(file: &mut Value) {
    // Older files lack `last_mode` and used Agent as the default. Migrate
    // Agent to Last used. The first session still defaults to Agent until
    // the user starts a chat.
    if let Some(new) = file.get_mut("new_sessions").and_then(Value::as_object_mut)
        && !new.contains_key("last_mode")
        && new.get("mode").and_then(Value::as_str) == Some("agent")
    {
        new.insert("mode".into(), Value::String("last".into()));
    }
    let Some(page) = file.get_mut("web_page").and_then(Value::as_object_mut) else {
        return;
    };
    let Some(old) = page.remove("address") else {
        return;
    };
    let automatic = page.get("share_by_default").and_then(Value::as_bool) == Some(true);
    let chosen = old
        .as_str()
        .map(str::trim)
        .filter(|address| !address.is_empty() && (*address != THIS_COMPUTER_ONLY || automatic));
    if let Some(address) = chosen
        && !page.contains_key("ip")
    {
        page.insert("ip".into(), Value::String(address.to_string()));
    }
}

/// App-wide session preferences (Settings › Sessions).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionPrefs {
    /// Whether to ask before quitting or closing a session if that would
    /// stop background jobs or workers.
    pub ask_before_quit: bool,
    /// Whether to explain the cost and ask before switching an open
    /// session between Chat and Agent or changing the main agent's model.
    /// Changing models starts a new conversation.
    pub ask_before_switch: bool,
    /// Whether to ask before editing or regenerating a message and show
    /// how many later messages will be removed.
    pub ask_before_edit: bool,
}

impl Default for SessionPrefs {
    fn default() -> Self {
        Self {
            ask_before_quit: true,
            ask_before_switch: true,
            ask_before_edit: true,
        }
    }
}

/// The initial mode before the user chooses one in the composer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NewSessionMode {
    /// As the session started last (Agent before any).
    #[default]
    Last,
    Chat,
    Agent,
}

/// The project's instruction files (AGENTS.md and CLAUDE.md) to give
/// agents through Arko's `--project-instructions` option.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectInstructions {
    /// AGENTS.md, else CLAUDE.md.
    #[default]
    One,
    Both,
    Off,
}

/// Defaults for new sessions in Settings › Models & accounts and Settings
/// › Sessions. Changes leave existing sessions untouched. `None` lets
/// Arko choose as it does in the terminal app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewSessions {
    pub mode: NewSessionMode,
    /// The initial mode (Chat or Agent) of the last session started.
    /// [`NewSessionMode::Last`] uses this value.
    pub last_mode: Option<NewSessionMode>,
    /// The main agent's model in `/model` syntax. `None` uses the last
    /// session's model or a model available with the current credentials.
    pub model: Option<String>,
    /// The effort level in `/model` syntax (for example, `high`). `None`
    /// uses Arko's default of xhigh.
    pub effort: Option<String>,
    /// The worker model. With `None`, reuse the last session's worker
    /// model if the main agent starts on the same model as last time.
    /// Otherwise use the main agent's model.
    pub worker_model: Option<String>,
    /// The worker effort level. `None` uses the main agent's effort.
    pub worker_effort: Option<String>,
    /// The extended prompt cache lasts one hour on Claude models and 12
    /// hours on OpenAI GPT-5.6 and later with an API key. `None` uses
    /// `ARKO_CACHE_1H` from the environment or a `.env` file and defaults
    /// to off.
    pub cache_1h: Option<bool>,
    /// The main agent's handover size in tokens. `None` uses the model's
    /// default.
    pub handover_at: Option<usize>,
    /// The workers' handover size in tokens. `None` uses the main agent's
    /// size.
    pub workers_handover_at: Option<usize>,
    /// Seconds before a running shell command moves to the background.
    /// Use 0 to disable this or `None` for Arko's default of 10 minutes.
    pub background_after: Option<u64>,
    /// How long after the last user message a monitor's expiry warning
    /// can wake the agent. Uses `/monitor-wakes` syntax (`auto`, `2h`,
    /// `always`, `off`). `None` uses Arko's default of `auto`.
    pub monitor_wakes: Option<String>,
    /// Who chooses the worker models, as set by `/worker-models`.
    pub worker_models: arko::ModelChoice,
    /// Whether workers may use models billed per token
    /// (`/worker-billing`). `None` uses `ARKO_WORKER_BILLING` and
    /// defaults to asking first.
    pub worker_billing: Option<arko::WorkerBilling>,
    /// Whether to enable Arko's default daily API budget as with
    /// `/api-budget on`. `None` uses `ARKO_API_BUDGET` and defaults to
    /// off.
    pub api_budget: Option<bool>,
    /// The tools available to agents (`/tools`). `None` uses `ARKO_TOOLS`
    /// and defaults to classic.
    pub tools: Option<arko::code_mode::Tools>,
    /// The maximum worker depth from 1 to 4 (`/worker-depth`).
    pub worker_depth: u32,
    /// Whether a worker fails after consecutive failed model requests
    /// reach Arko's default limit, as with `/worker-retry-cap on`.
    pub worker_retry_cap: bool,
    /// Whether the agent that started a worker receives copies of
    /// messages the user sends that worker (`/message-copies`).
    pub message_copies: bool,
    /// The agents may change files outside the session's folder.
    pub outside_access: bool,
    /// The main agent ends its turns with a reply in text (else with
    /// `complete_task`).
    pub text_replies: bool,
    /// Agents on `cc:` models let Claude Code compact their conversation at
    /// the handover size (else they hand over).
    pub cc_compact: bool,
    pub project_instructions: ProjectInstructions,
    /// Workers get the project's instructions too.
    pub worker_project_instructions: bool,
    /// Instructions for a new chat in addition to Arko's own
    /// instructions.
    pub chat_instructions: String,
}

impl NewSessions {
    /// Returns the selected mode (Chat or Agent) for a new session. Last
    /// used takes the mode of the previous session.
    pub fn starting_mode(&self) -> NewSessionMode {
        match self.mode {
            NewSessionMode::Last => match self.last_mode {
                Some(NewSessionMode::Chat) => NewSessionMode::Chat,
                _ => NewSessionMode::Agent,
            },
            mode => mode,
        }
    }
}

impl Default for NewSessions {
    fn default() -> Self {
        Self {
            mode: NewSessionMode::Last,
            last_mode: None,
            model: None,
            effort: None,
            worker_model: None,
            worker_effort: None,
            cache_1h: None,
            handover_at: None,
            workers_handover_at: None,
            background_after: None,
            monitor_wakes: None,
            worker_models: arko::ModelChoice::default(),
            worker_billing: None,
            api_budget: None,
            tools: None,
            worker_depth: arko::workers::DEFAULT_DEPTH,
            worker_retry_cap: false,
            message_copies: false,
            outside_access: false,
            text_replies: true,
            cc_compact: true,
            project_instructions: ProjectInstructions::One,
            worker_project_instructions: true,
            chat_instructions: String::new(),
        }
    }
}

/// Built-in skills for new and resumed sessions (Settings › Extensions).
/// Open sessions retain their initial skills. Until the user sets a
/// field, `None` defers to Arko's `ARKO_BUILTIN_SKILLS` and
/// `ARKO_BUILTIN_SKILLS_OFF` settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionsPrefs {
    /// Whether the agents get the built-in skills at all.
    pub builtin_skills: Option<bool>,
    /// Names of excluded built-in skills.
    pub builtin_skills_off: Option<Vec<String>>,
}

impl ExtensionsPrefs {
    /// Returns whether built-in skills are enabled as a group.
    pub fn builtin_skills_on(&self) -> bool {
        self.builtin_skills.unwrap_or(true)
    }

    /// Checks whether `name` is absent from the list of excluded built-in
    /// skills.
    pub fn builtin_skill_on(&self, name: &str) -> bool {
        !self
            .builtin_skills_off
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|off| off == name)
    }

    /// Adds `name` to the built-in skill exclusions or removes it.
    pub fn set_builtin_skill(&mut self, name: &str, on: bool) {
        let off = self.builtin_skills_off.get_or_insert_with(Vec::new);
        off.retain(|left| left != name);
        if !on {
            off.push(name.to_string());
        }
    }
}

/// The shell new sessions run commands in on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowsShell {
    Cmd,
    Powershell,
}

/// Settings › Advanced.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdvancedPrefs {
    /// The shell for Windows. `None` uses `ARKO_SHELL` or PowerShell if
    /// unset.
    pub windows_shell: Option<WindowsShell>,
    /// Additional MCP configuration files for every session (Arko's
    /// `--mcp-config`). Sessions start these servers alongside those in
    /// the project's `.mcp.json` and Arko's `mcp.json`.
    pub mcp_config: Vec<PathBuf>,
}

/// The transcript's views (the terminal app's Ctrl+O).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptView {
    /// Everything.
    #[default]
    Full,
    /// Calls in a few words, those of a kind together, and each thought
    /// as its first line.
    Quiet,
    /// Only the messages, questions, and answers.
    Messages,
}

impl TranscriptView {
    /// Returns the next view in View › Next transcript view order.
    pub fn next(self) -> Self {
        match self {
            TranscriptView::Full => TranscriptView::Quiet,
            TranscriptView::Quiet => TranscriptView::Messages,
            TranscriptView::Messages => TranscriptView::Full,
        }
    }
}

/// Light mode, dark mode, or the system appearance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// The animation policy. Follow the system's reduced-motion setting,
/// always play animations, or never play them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    #[default]
    System,
    On,
    Off,
}

/// The clock format for times of day ("8:00PM" on a 12-hour clock or
/// "20:00" on a 24-hour clock).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HourCycle {
    #[default]
    #[serde(rename = "12-hour")]
    Twelve,
    #[serde(rename = "24-hour")]
    TwentyFour,
}

pub const DEFAULT_LIGHT_THEME: &str = "macOS Classic Light";
pub const DEFAULT_DARK_THEME: &str = "macOS Classic Dark";
pub const DEFAULT_UI_FONT: &str = gpui_kit::assets::fonts::WORK_SANS_FAMILY;
pub const DEFAULT_CODE_FONT: &str = gpui_kit::assets::fonts::JETBRAINS_MONO_FAMILY;
/// The base interface size at 100% zoom. It defines the rem that all
/// other sizes use.
pub const DEFAULT_UI_SIZE: f32 = 16.;
pub const DEFAULT_CODE_SIZE: f32 = 13.;

/// The browser-style zoom steps used by Mod+= and Mod+-.
pub const ZOOM_STEPS: [f32; 11] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme_mode: ThemeMode,
    pub light_theme: String,
    pub dark_theme: String,
    /// Resting on a theme in a theme list shows it.
    pub theme_previews: bool,
    /// The notice that previews can flash was answered.
    pub flash_notice: bool,
    pub ui_font: FontChoice,
    pub code_font: FontChoice,
    /// 1.0 is 100 %.
    pub zoom: f32,
    pub motion: Motion,
    pub render_markdown: bool,
    pub stream_fade: bool,
    pub expand_thinking: bool,
    /// The code font joins characters such as `->` into ligatures.
    pub code_ligatures: bool,
    /// The clock times of day are shown on.
    pub hour_cycle: HourCycle,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::System,
            light_theme: DEFAULT_LIGHT_THEME.into(),
            dark_theme: DEFAULT_DARK_THEME.into(),
            theme_previews: true,
            flash_notice: false,
            ui_font: FontChoice::new(DEFAULT_UI_FONT, DEFAULT_UI_SIZE),
            code_font: FontChoice::new(DEFAULT_CODE_FONT, DEFAULT_CODE_SIZE),
            zoom: 1.0,
            motion: Motion::System,
            render_markdown: true,
            stream_fade: false,
            expand_thinking: false,
            code_ligatures: true,
            hour_cycle: HourCycle::Twelve,
        }
    }
}

impl Appearance {
    /// Returns the zoom level clamped to the range of available steps.
    pub fn zoom(&self) -> f32 {
        if self.zoom.is_finite() {
            self.zoom
                .clamp(ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1])
        } else {
            1.0
        }
    }
}

/// Returns the next step up from `zoom` for a positive `direction` or
/// down otherwise.
pub fn step_zoom(zoom: f32, direction: i32) -> f32 {
    if direction > 0 {
        ZOOM_STEPS
            .iter()
            .copied()
            .find(|step| *step > zoom + 0.001)
            .unwrap_or(ZOOM_STEPS[ZOOM_STEPS.len() - 1])
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|step| *step < zoom - 0.001)
            .unwrap_or(ZOOM_STEPS[0])
    }
}

/// A font family and its size in pixels at 100 % zoom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontChoice {
    pub family: String,
    pub size: f32,
}

impl FontChoice {
    pub fn new(family: &str, size: f32) -> Self {
        Self {
            family: family.into(),
            size,
        }
    }

    /// Returns the size clamped to the range offered by the font picker.
    pub fn size(&self) -> f32 {
        if self.size.is_finite() {
            self.size.clamp(6., 96.)
        } else {
            DEFAULT_UI_SIZE
        }
    }
}

impl Default for FontChoice {
    fn default() -> Self {
        Self::new(DEFAULT_UI_FONT, DEFAULT_UI_SIZE)
    }
}

/// Which chord sends a message from the composer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SendKey {
    #[default]
    Enter,
    ModEnter,
    ShiftEnter,
}

/// How eagerly word suggestions come up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Suggestions {
    Off,
    #[default]
    Quiet,
    Eager,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Keymap {
    #[default]
    Standard,
    Emacs,
    Vim,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Input {
    pub send_key: SendKey,
    pub smooth_typing: bool,
    pub spell_check: bool,
    pub suggestions: Suggestions,
    pub keymap: Keymap,
    /// Pastes longer than this many lines become a token.
    pub paste_token_lines: u32,
    /// Whether the composer uses its expanded height across the app.
    pub composer_expanded: bool,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            send_key: SendKey::Enter,
            smooth_typing: true,
            spell_check: true,
            suggestions: Suggestions::Quiet,
            keymap: Keymap::Standard,
            paste_token_lines: 20,
            composer_expanded: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    pub turn_ended: bool,
    pub question: bool,
    /// Notifications for reports from workers started by the main agent
    /// and for failures or stops of any worker.
    pub workers: bool,
    pub cache_reminders: bool,
    pub sound: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            turn_ended: true,
            question: true,
            workers: true,
            cache_reminders: true,
            sound: false,
        }
    }
}

/// Where the main window was, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowPlacement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

pub const DEFAULT_SIDEBAR_WIDTH: f32 = 16.;
pub const MIN_SIDEBAR_WIDTH: f32 = 13.;
pub const MAX_SIDEBAR_WIDTH: f32 = 26.;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarPrefs {
    /// In rem, so it follows the zoom.
    pub width: f32,
    pub open: bool,
    /// Collapsed group IDs. Each ID is `chats` or a folder path.
    pub collapsed: Vec<String>,
}

impl Default for SidebarPrefs {
    fn default() -> Self {
        Self {
            width: DEFAULT_SIDEBAR_WIDTH,
            open: true,
            collapsed: Vec::new(),
        }
    }
}

impl SidebarPrefs {
    pub fn width(&self) -> f32 {
        if self.width.is_finite() {
            self.width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
        } else {
            DEFAULT_SIDEBAR_WIDTH
        }
    }
}

pub const DEFAULT_PANEL_WIDTH: f32 = 22.;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelPrefs {
    /// In rem.
    pub width: f32,
}

impl Default for PanelPrefs {
    fn default() -> Self {
        Self {
            width: DEFAULT_PANEL_WIDTH,
        }
    }
}

impl Prefs {
    /// Reads `path`, field by field ([`PrefsStore::load`]).
    pub fn load(path: &Path) -> Self {
        PrefsStore::load(path).prefs
    }
}

/// Unknown fields and unreadable values with their original locations in
/// the file. A save restores each entry if its setting hasn't changed
/// since loading.
#[derive(Debug, Clone, Default, PartialEq)]
struct Unread {
    /// Each value, by its path of keys in the file.
    values: Vec<(Vec<String>, Value)>,
    /// The original preferences used to detect later changes.
    read: Value,
}

impl Unread {
    /// Restores unread values in the preferences being saved (`value`)
    /// for settings unchanged since loading.
    fn restore(&self, mut value: Value) -> Value {
        for (path, kept) in &self.values {
            let pointer = pointer(path);
            if value.pointer(&pointer) == self.read.pointer(&pointer) {
                put(&mut value, path, kept.clone());
            }
        }
        value
    }
}

/// Reads preferences from `file` one field at a time. Invalid values fall
/// back to defaults. Preserves those values and unknown fields for the
/// next save.
fn read_fields(file: &Value) -> (Prefs, Unread) {
    let mut values = Vec::new();
    let mut prefs = serde_json::from_value::<Prefs>(file.clone()).unwrap_or_else(|_| {
        let mut accepted = serde_json::to_value(Prefs::default()).unwrap_or_default();
        take_fields(&mut accepted, file, &mut Vec::new(), &mut values);
        serde_json::from_value(accepted).unwrap_or_default()
    });
    if prefs.web_page.address.is_none()
        && file.pointer("/web_page/ip").is_some_and(|ip| !ip.is_null())
    {
        // An unreadable restriction must not broaden automatic sharing.
        prefs.web_page.address = Some(THIS_COMPUTER_ONLY.to_string());
    }
    let read = serde_json::to_value(&prefs).unwrap_or_default();
    unknown_fields(file, &read, &mut Vec::new(), &mut values);
    (prefs, Unread { values, read })
}

/// Adds fields at `path` in `file` to `accepted` if the preferences still
/// parse after each addition. Tries individual fields in invalid sections
/// and stores rejected values in `unread`. Leaves unknown fields to
/// [`unknown_fields`].
fn take_fields(
    accepted: &mut Value,
    file: &Value,
    path: &mut Vec<String>,
    unread: &mut Vec<(Vec<String>, Value)>,
) {
    let Value::Object(fields) = file else {
        return;
    };
    for (key, value) in fields {
        path.push(key.clone());
        // A default serialization may omit a valid optional field. Let
        // deserialization decide whether each supplied value is usable.
        let before = accepted
            .pointer(&pointer(path))
            .cloned()
            .unwrap_or(Value::Null);
        put(accepted, path, value.clone());
        if serde_json::from_value::<Prefs>(accepted.clone()).is_err() {
            put(accepted, path, before.clone());
            if value.is_object() && before.is_object() {
                take_fields(accepted, value, path, unread);
            } else {
                unread.push((path.clone(), value.clone()));
            }
        }
        path.pop();
    }
}

/// Finds fields at `path` in `file` missing from the parsed preferences
/// `known`.
fn unknown_fields(
    file: &Value,
    known: &Value,
    path: &mut Vec<String>,
    unread: &mut Vec<(Vec<String>, Value)>,
) {
    let (Value::Object(fields), Value::Object(known)) = (file, known) else {
        return;
    };
    for (key, value) in fields {
        path.push(key.clone());
        match known.get(key) {
            None => unread.push((path.clone(), value.clone())),
            Some(known) => unknown_fields(value, known, path, unread),
        }
        path.pop();
    }
}

/// The JSON pointer of `path`.
fn pointer(path: &[String]) -> String {
    path.iter()
        .map(|key| format!("/{}", key.replace('~', "~0").replace('/', "~1")))
        .collect()
}

/// Sets the value at `path` in `value` and creates intermediate objects
/// as needed.
fn put(value: &mut Value, path: &[String], new: Value) {
    let Some((last, parents)) = path.split_last() else {
        *value = new;
        return;
    };
    let mut at = value;
    for key in parents {
        if !at.is_object() {
            *at = Value::Object(Map::new());
        }
        at = at
            .as_object_mut()
            .expect("an object")
            .entry(key.clone())
            .or_insert(Value::Null);
    }
    if !at.is_object() {
        *at = Value::Object(Map::new());
    }
    at.as_object_mut()
        .expect("an object")
        .insert(last.clone(), new);
}

/// Writes `text` to a temporary file in the same folder and renames it to
/// `path`. Readers see the complete old or new file.
pub fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// Current preferences and their storage location. Observers of this
/// global receive every preference change.
pub struct PrefsStore {
    prefs: Prefs,
    /// `None` keeps them in memory only (tests, or no Arko folder).
    path: Option<PathBuf>,
    /// What the file held that this version doesn't read.
    unread: Unread,
}

impl Global for PrefsStore {}

impl PrefsStore {
    pub fn new(prefs: Prefs, path: Option<PathBuf>) -> Self {
        Self {
            prefs,
            path,
            unread: Unread::default(),
        }
    }

    /// Loads preferences from `path` and saves changes there. Each
    /// unreadable field falls back to its own default ([`read_fields`]).
    /// A missing file uses all defaults.
    ///
    /// If the file isn't JSON, Studio copies it to `studio.json.bad` in
    /// the same folder before replacing it on the first save. If the file
    /// can't be read at all, Studio leaves it untouched and skips saving
    /// changes for this run.
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Self::new(Prefs::default(), Some(path.to_path_buf()));
            }
            Err(error) => {
                tracing::warn!("couldn't read {} ({error})", path.display());
                return Self::new(Prefs::default(), None);
            }
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(mut file) if file.is_object() => {
                migrate(&mut file);
                let (prefs, unread) = read_fields(&file);
                for (keys, _) in &unread.values {
                    tracing::warn!("in {}, left {} as it is", path.display(), keys.join("."));
                }
                Self {
                    prefs,
                    path: Some(path.to_path_buf()),
                    unread,
                }
            }
            _ => {
                let kept = path.with_extension("json.bad");
                tracing::warn!(
                    "{} isn't a preferences file, so it was kept as {}",
                    path.display(),
                    kept.display()
                );
                match std::fs::write(&kept, &text) {
                    Ok(()) => Self::new(Prefs::default(), Some(path.to_path_buf())),
                    Err(error) => {
                        tracing::warn!("couldn't keep it ({error})");
                        Self::new(Prefs::default(), None)
                    }
                }
            }
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The file's text for the preferences now.
    fn text(&self) -> serde_json::Result<String> {
        let value = self.unread.restore(serde_json::to_value(&self.prefs)?);
        serde_json::to_string_pretty(&value)
    }
}

/// The saves' bookkeeping, apart from [`PrefsStore`] so that writing the
/// file doesn't look like a change to its observers.
#[derive(Default)]
struct Saver {
    /// Counts the changes, and the change the file holds.
    changes: u64,
    saved: u64,
    pending: Option<Task<()>>,
}

impl Global for Saver {}

/// Returns the file path, text, and change number if a save is pending.
fn unsaved(cx: &App) -> Option<(PathBuf, String, u64)> {
    let store = cx.global::<PrefsStore>();
    let saver = cx.global::<Saver>();
    let path = store.path.clone()?;
    if saver.saved == saver.changes {
        return None;
    }
    match store.text() {
        Ok(text) => Some((path, text, saver.changes)),
        Err(error) => {
            tracing::error!("couldn't write the preferences ({error})");
            None
        }
    }
}

/// Installs the preferences for the app.
pub fn init(store: PrefsStore, cx: &mut App) {
    cx.set_global(store);
    cx.set_global(Saver::default());
    // A change still waiting for its save is written before the app quits.
    cx.on_app_quit(|cx| {
        cx.global_mut::<Saver>().pending = None;
        let save = unsaved(cx);
        async move {
            if let Some((path, text, _)) = save
                && let Err(error) = write_atomically(&path, &text)
            {
                tracing::error!("couldn't save {} ({error})", path.display());
            }
        }
    })
    .detach();
}

/// Returns the current preferences.
pub fn get(cx: &App) -> &Prefs {
    &cx.global::<PrefsStore>().prefs
}

/// Updates the preferences and saves them after [`SAVE_DELAY`]. Notifies
/// observers of [`PrefsStore`] only if something changed.
pub fn update(cx: &mut App, change: impl FnOnce(&mut Prefs)) {
    let mut prefs = get(cx).clone();
    change(&mut prefs);
    if prefs == *get(cx) {
        return;
    }
    cx.update_global::<PrefsStore, _>(|store, _| store.prefs = prefs);
    cx.global_mut::<Saver>().changes += 1;
    schedule_save(cx);
}

fn schedule_save(cx: &mut App) {
    if cx.global::<PrefsStore>().path.is_none() {
        return;
    }
    // Replacing the task drops the one waiting, so only the last change of a
    // burst is written.
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DELAY).await;
        let Some((path, text, change)) = cx.update(|cx| unsaved(cx)) else {
            return;
        };
        let written = cx
            .background_executor()
            .spawn({
                let path = path.clone();
                async move { write_atomically(&path, &text) }
            })
            .await;
        match written {
            Ok(()) => cx.update(|cx| {
                let saver = cx.global_mut::<Saver>();
                saver.saved = saver.saved.max(change);
            }),
            Err(error) => tracing::error!("couldn't save {} ({error})", path.display()),
        }
    });
    cx.global_mut::<Saver>().pending = Some(task);
}

#[cfg(test)]
mod tests {
    /// A file saved when Agent was the default mode gets Last used, once.
    /// A chat, or Agent chosen after Last used came, stays.
    #[test]
    fn the_old_default_mode_becomes_last_used() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        for (file, mode) in [
            (
                serde_json::json!({"new_sessions": {"mode": "agent"}}),
                NewSessionMode::Last,
            ),
            (
                serde_json::json!({"new_sessions": {"mode": "chat"}}),
                NewSessionMode::Chat,
            ),
            (
                serde_json::json!({"new_sessions": {"mode": "agent", "last_mode": null}}),
                NewSessionMode::Agent,
            ),
            (serde_json::json!({}), NewSessionMode::Last),
        ] {
            std::fs::write(&path, file.to_string()).unwrap();
            assert_eq!(Prefs::load(&path).new_sessions.mode, mode, "{file}");
        }
    }

    #[test]
    fn last_used_starts_in_the_last_sessions_mode_else_agent() {
        let mut new = NewSessions::default();
        assert_eq!(new.starting_mode(), NewSessionMode::Agent);
        new.last_mode = Some(NewSessionMode::Chat);
        assert_eq!(new.starting_mode(), NewSessionMode::Chat);
        new.mode = NewSessionMode::Agent;
        assert_eq!(new.starting_mode(), NewSessionMode::Agent);
    }

    #[test]
    fn an_unreadable_sharing_restriction_falls_back_to_this_computer() {
        let (prefs, _) = read_fields(&serde_json::json!({
            "web_page": { "ip": 127, "share_by_default": true }
        }));
        assert_eq!(prefs.web_page.address(), THIS_COMPUTER_ONLY);
        assert!(prefs.web_page.share_by_default);
    }

    #[test]
    fn old_automatic_local_sharing_stays_local() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        for automatic in [false, true] {
            let file = serde_json::json!({"web_page": {
                "address": "127.0.0.1", "port": 8765, "share_by_default": automatic
            }});
            std::fs::write(&path, file.to_string()).unwrap();
            let prefs = Prefs::load(&path);
            assert_eq!(
                prefs.web_page.address(),
                if automatic { "127.0.0.1" } else { "0.0.0.0" }
            );
            assert_eq!(prefs.web_page.share_by_default, automatic);
        }
    }

    #[test]
    fn an_invalid_sibling_preserves_the_chosen_sharing_address() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        for page in [
            serde_json::json!({"ip": "127.0.0.1", "port": -1, "share_by_default": true}),
            serde_json::json!({"ip": "127.0.0.1", "port": 9000, "share_by_default": "yes"}),
            serde_json::json!({"ip": "127.0.0.1", "port": -1, "share_by_default": true, "future": {"x": 1}}),
        ] {
            let file = serde_json::json!({"web_page": page, "appearance": {"theme_mode": "dark"}});
            std::fs::write(&path, file.to_string()).unwrap();
            let prefs = Prefs::load(&path);
            assert_eq!(prefs.web_page.address(), "127.0.0.1");
            assert_eq!(
                prefs.web_page.share_by_default,
                page["share_by_default"] == true
            );
            assert_eq!(
                prefs.web_page.port,
                page["port"].as_u64().map(|port| port as u16)
            );
            assert_eq!(prefs.appearance.theme_mode, ThemeMode::Dark);
        }
    }

    use super::*;

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(
            Prefs::load(&folder.path().join("studio.json")),
            Prefs::default()
        );
    }

    #[test]
    fn missing_and_unknown_fields_keep_their_defaults() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        std::fs::write(
            &path,
            r#"{ "appearance": { "dark_theme": "Alduin", "future": 1 }, "later": [] }"#,
        )
        .unwrap();
        let prefs = Prefs::load(&path);
        assert_eq!(prefs.appearance.dark_theme, "Alduin");
        assert_eq!(prefs.appearance.light_theme, DEFAULT_LIGHT_THEME);
        assert_eq!(prefs.sidebar, SidebarPrefs::default());
    }

    /// The worker defaults are Arko's own until chosen, read back as saved,
    /// and a choice this version doesn't know keeps only its own default.
    #[test]
    fn the_worker_defaults_start_as_arkos_and_read_back() {
        let new = Prefs::default().new_sessions;
        assert_eq!(new.worker_models, arko::ModelChoice::Agent);
        assert_eq!(new.worker_depth, arko::workers::DEFAULT_DEPTH);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        // A file from before they were there.
        std::fs::write(&path, r#"{ "new_sessions": { "handover_at": 300000 } }"#).unwrap();
        let prefs = Prefs::load(&path);
        assert_eq!(prefs.new_sessions.handover_at, Some(300_000));
        assert_eq!(prefs.new_sessions.worker_models, arko::ModelChoice::Agent);
        assert_eq!(prefs.new_sessions.worker_depth, 2);
        std::fs::write(
            &path,
            r#"{ "new_sessions": { "worker_models": "profiles", "worker_depth": 3 } }"#,
        )
        .unwrap();
        let prefs = Prefs::load(&path);
        assert_eq!(
            prefs.new_sessions.worker_models,
            arko::ModelChoice::Profiles
        );
        assert_eq!(prefs.new_sessions.worker_depth, 3);
        std::fs::write(
            &path,
            r#"{ "new_sessions": { "worker_models": "everyone", "worker_depth": 3 } }"#,
        )
        .unwrap();
        let prefs = Prefs::load(&path);
        assert_eq!(prefs.new_sessions.worker_models, arko::ModelChoice::Agent);
        assert_eq!(prefs.new_sessions.worker_depth, 3);
    }

    /// Let Arko choose the built-in skills by default. Preserve an
    /// explicit choice when reloading preferences. Older files lack the
    /// setting.
    #[test]
    fn the_built_in_skill_choice_starts_with_arko_and_reads_back() {
        assert_eq!(Prefs::default().extensions, ExtensionsPrefs::default());
        let none = ExtensionsPrefs::default();
        assert!(none.builtin_skills_on());
        assert!(none.builtin_skill_on("repo-docs-style"));
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        std::fs::write(&path, r#"{ "new_sessions": { "handover_at": 300000 } }"#).unwrap();
        assert_eq!(Prefs::load(&path).extensions, ExtensionsPrefs::default());
        let mut prefs = Prefs::default();
        prefs.extensions.builtin_skills = Some(false);
        prefs.extensions.set_builtin_skill("repo-docs-style", false);
        prefs
            .extensions
            .set_builtin_skill("user-facing-prose", false);
        prefs
            .extensions
            .set_builtin_skill("user-facing-prose", true);
        std::fs::write(&path, serde_json::to_string(&prefs).unwrap()).unwrap();
        let read = Prefs::load(&path).extensions;
        assert!(!read.builtin_skills_on());
        assert!(!read.builtin_skill_on("repo-docs-style"));
        assert!(read.builtin_skill_on("user-facing-prose"));
        assert_eq!(
            read.builtin_skills_off,
            Some(vec!["repo-docs-style".into()])
        );
        // A value this version can't read keeps only its own default.
        std::fs::write(
            &path,
            r#"{ "extensions": { "builtin_skills": "no", "builtin_skills_off": ["a"] } }"#,
        )
        .unwrap();
        let read = Prefs::load(&path).extensions;
        assert_eq!(read.builtin_skills, None);
        assert_eq!(read.builtin_skills_off, Some(vec!["a".into()]));
    }

    /// A file that isn't JSON gives the defaults, and is kept beside, since
    /// the next save replaces it.
    #[test]
    fn a_broken_file_gives_the_defaults_and_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        std::fs::write(&path, "{ not json").unwrap();
        let store = PrefsStore::load(&path);
        assert_eq!(store.prefs, Prefs::default());
        assert_eq!(store.path(), Some(path.as_path()));
        assert_eq!(
            std::fs::read_to_string(folder.path().join("studio.json.bad")).unwrap(),
            "{ not json"
        );
    }

    /// Use the default only for an invalid value. An option from a newer
    /// version or a negative number entered by hand shouldn't affect
    /// other settings.
    #[test]
    fn a_value_that_doesnt_read_keeps_only_its_own_default() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        std::fs::write(
            &path,
            r#"{ "appearance": { "theme_mode": "dark", "light_theme": "Solarized Light" },
                 "new_sessions": { "handover_at": 950000, "project_instructions": "medium" } }"#,
        )
        .unwrap();
        let prefs = Prefs::load(&path);
        assert_eq!(prefs.appearance.theme_mode, ThemeMode::Dark);
        assert_eq!(prefs.appearance.light_theme, "Solarized Light");
        assert_eq!(prefs.new_sessions.handover_at, Some(950_000));
        assert_eq!(
            prefs.new_sessions.project_instructions,
            ProjectInstructions::One
        );
        std::fs::write(
            &path,
            r#"{ "appearance": { "theme_mode": "dark" },
                 "new_sessions": { "handover_at": -5, "text_replies": false },
                 "window": { "x": "left" } }"#,
        )
        .unwrap();
        let prefs = Prefs::load(&path);
        assert_eq!(prefs.appearance.theme_mode, ThemeMode::Dark);
        assert_eq!(prefs.new_sessions.handover_at, None);
        assert!(!prefs.new_sessions.text_replies);
        assert_eq!(prefs.window, None);
    }

    /// Preserve unrecognized values and fields when saving until the user
    /// changes the corresponding setting.
    #[gpui_kit::test]
    async fn what_isnt_read_is_saved_as_it_was(cx: &mut gpui_kit::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        std::fs::write(
            &path,
            r#"{ "appearance": { "zoom": 1.25, "glow": true },
                 "new_sessions": { "extra_rules": "small", "project_instructions": "medium" },
                 "later": [1] }"#,
        )
        .unwrap();
        cx.update(|cx| init(PrefsStore::load(&path), cx));
        let saved = |cx: &mut gpui_kit::TestAppContext| {
            cx.executor().advance_clock(SAVE_DELAY);
            cx.run_until_parked();
            serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap()).unwrap()
        };
        cx.update(|cx| update(cx, |prefs| prefs.appearance.zoom = 1.5));
        let file = saved(cx);
        assert_eq!(file["appearance"]["zoom"], 1.5);
        assert_eq!(file["appearance"]["glow"], true);
        assert_eq!(file["new_sessions"]["extra_rules"], "small");
        assert_eq!(file["new_sessions"]["project_instructions"], "medium");
        assert_eq!(file["later"], serde_json::json!([1]));
        cx.update(|cx| {
            update(cx, |prefs| {
                prefs.new_sessions.project_instructions = ProjectInstructions::Both
            })
        });
        let file = saved(cx);
        assert_eq!(file["new_sessions"]["project_instructions"], "both");
        assert_eq!(file["new_sessions"]["extra_rules"], "small");
    }

    #[test]
    fn writes_replace_the_file_whole() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested").join("studio.json");
        let mut prefs = Prefs::default();
        prefs.appearance.zoom = 1.25;
        write_atomically(&path, &serde_json::to_string_pretty(&prefs).unwrap()).unwrap();
        assert_eq!(Prefs::load(&path), prefs);
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, ["studio.json"]);
    }

    #[test]
    fn the_web_page_address_becomes_the_remote_argument() {
        let page = |address: &str, port: Option<u16>| WebPagePrefs {
            share_by_default: false,
            address: Some(address.into()),
            port,
        };
        // Studio defaults to all networks unlike Arko. Always supply the
        // address.
        assert_eq!(WebPagePrefs::default().bind_argument(), "0.0.0.0");
        assert_eq!(page("", None).bind_argument(), "0.0.0.0");
        assert_eq!(page("127.0.0.1", None).bind_argument(), "127.0.0.1");
        assert_eq!(
            page("127.0.0.1", Some(9000)).bind_argument(),
            "127.0.0.1:9000"
        );
        assert_eq!(page(" 0.0.0.0 ", None).bind_argument(), "0.0.0.0");
        assert_eq!(page("0.0.0.0", Some(9000)).bind_argument(), "0.0.0.0:9000");
        assert_eq!(page("::", Some(9000)).bind_argument(), "[::]:9000");
        assert_eq!(page("[::1]", None).bind_argument(), "::1");
        // Treat neither a word nor a host name as a command or lookup.
        // Keep the page local.
        for address in ["off", "new-key", "my-laptop"] {
            assert_eq!(page(address, None).ip(), None);
            assert_eq!(page(address, None).bind_argument(), "127.0.0.1");
        }
        // Each reads back as the same address and port.
        for (address, port) in [
            ("0.0.0.0", Some(9000)),
            ("127.0.0.1", None),
            ("::", Some(9000)),
            ("::1", None),
        ] {
            let bind = arko::remote::parse_bind(&page(address, port).bind_argument()).unwrap();
            assert_eq!(bind.ip, address.parse::<std::net::IpAddr>().unwrap());
            assert_eq!(bind.port, port);
        }
    }

    /// Earlier versions saved this computer only as the web page's
    /// address whether or not it was chosen. It follows the new default
    /// unless automatic sharing is on. Other explicit addresses stay.
    #[test]
    fn an_earlier_web_page_address_moves_to_the_new_default() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        let read = |text: &str| {
            std::fs::write(&path, text).unwrap();
            Prefs::load(&path).web_page
        };
        let page = read(
            r#"{"web_page": {"share_by_default": true, "address": "127.0.0.1", "port": 9000}}"#,
        );
        assert_eq!(page.address.as_deref(), Some("127.0.0.1"));
        assert_eq!(page.address(), "127.0.0.1");
        assert!(page.share_by_default);
        assert_eq!(page.port, Some(9000));
        assert_eq!(
            read(r#"{"web_page": {"address": "192.168.1.5"}}"#)
                .address
                .as_deref(),
            Some("192.168.1.5")
        );
        assert_eq!(read(r#"{"web_page": {"address": ""}}"#).address, None);
        // This computer only, chosen in this version, is kept as chosen.
        assert_eq!(
            read(r#"{"web_page": {"ip": "127.0.0.1"}}"#)
                .address
                .as_deref(),
            Some("127.0.0.1")
        );
    }

    /// Save only explicitly chosen addresses. Reload default and explicit
    /// choices unchanged.
    #[test]
    fn web_page_addresses_round_trip() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        for address in [None, Some("127.0.0.1"), Some("0.0.0.0")] {
            let mut prefs = Prefs::default();
            prefs.web_page.address = address.map(str::to_string);
            let text = serde_json::to_string_pretty(&prefs).unwrap();
            assert_eq!(text.contains("\"ip\""), address.is_some(), "{text}");
            assert!(!text.contains("\"address\""), "{text}");
            write_atomically(&path, &text).unwrap();
            assert_eq!(Prefs::load(&path).web_page.address.as_deref(), address);
        }
    }

    /// Default to a 12-hour clock and preserve a switch to the 24-hour
    /// clock after saving.
    #[test]
    fn the_clock_is_12_hour_until_chosen_and_reads_back() {
        assert_eq!(Prefs::default().appearance.hour_cycle, HourCycle::Twelve);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        let mut prefs = Prefs::default();
        prefs.appearance.hour_cycle = HourCycle::TwentyFour;
        let text = serde_json::to_string_pretty(&prefs).unwrap();
        assert!(text.contains(r#""hour_cycle": "24-hour""#), "{text}");
        write_atomically(&path, &text).unwrap();
        assert_eq!(Prefs::load(&path), prefs);
        let (read, _) = read_fields(&serde_json::json!({
            "appearance": { "hour_cycle": "36-hour", "zoom": 1.25 }
        }));
        assert_eq!(read.appearance.hour_cycle, HourCycle::Twelve);
        assert_eq!(read.appearance.zoom, 1.25);
    }

    #[test]
    fn zoom_steps_move_and_stop_at_the_ends() {
        assert_eq!(step_zoom(1.0, 1), 1.1);
        assert_eq!(step_zoom(1.0, -1), 0.9);
        assert_eq!(step_zoom(2.0, 1), 2.0);
        assert_eq!(step_zoom(0.5, -1), 0.5);
        // Between steps, use the next step in the chosen direction.
        assert_eq!(step_zoom(1.17, 1), 1.25);
        assert_eq!(step_zoom(1.17, -1), 1.1);
    }

    #[test]
    fn out_of_range_values_are_held_in_range() {
        let mut prefs = Prefs::default();
        prefs.appearance.zoom = 9.;
        prefs.sidebar.width = 2.;
        prefs.appearance.ui_font.size = f32::NAN;
        assert_eq!(prefs.appearance.zoom(), 2.0);
        assert_eq!(prefs.sidebar.width(), MIN_SIDEBAR_WIDTH);
        assert_eq!(prefs.appearance.ui_font.size(), DEFAULT_UI_SIZE);
    }

    #[gpui_kit::test]
    async fn changes_are_saved_once_after_a_pause(cx: &mut gpui_kit::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("studio.json");
        cx.update(|cx| init(PrefsStore::new(Prefs::default(), Some(path.clone())), cx));
        cx.update(|cx| update(cx, |prefs| prefs.sidebar.width = 20.));
        cx.update(|cx| update(cx, |prefs| prefs.sidebar.width = 21.));
        cx.run_until_parked();
        assert!(!path.exists(), "saved before the pause");
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        assert_eq!(Prefs::load(&path).sidebar.width, 21.);
    }

    #[gpui_kit::test]
    fn an_update_that_changes_nothing_is_not_announced(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| init(PrefsStore::new(Prefs::default(), None), cx));
        let heard = std::rc::Rc::new(std::cell::Cell::new(0));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.observe_global::<PrefsStore>(move |_| heard.set(heard.get() + 1))
                .detach();
        });
        cx.update(|cx| update(cx, |prefs| prefs.sidebar.open = true));
        assert_eq!(heard.get(), 0);
        cx.update(|cx| update(cx, |prefs| prefs.sidebar.open = false));
        assert_eq!(heard.get(), 1);
    }
}
