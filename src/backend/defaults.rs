//! Session defaults from the app's preferences. New sessions use the models
//! and settings from Models & accounts and Sessions in Settings. MCP config
//! files and web page sharing apply whenever a session opens.

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use arko::code_mode::Tools;

use crate::prefs::{self, Prefs};

use super::Mode;

/// The app's current preferences for starting sessions. Sessions start on
/// threads that can't access app state, so the backend keeps a copy (see
/// [`super::Backend::set_defaults`]).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionDefaults {
    pub mode: Mode,
    /// The main agent's model in `/model` format. `None` lets Arko choose.
    pub model: Option<String>,
    pub effort: Option<arko::Effort>,
    pub worker_model: Option<String>,
    pub worker_effort: Option<arko::Effort>,
    /// The long prompt cache setting. `None` uses `ARKO_CACHE_1H`.
    pub cache_1h: Option<bool>,
    pub handover_at: Option<usize>,
    pub workers_handover_at: Option<usize>,
    /// Seconds before a running command moves to the background. Zero
    /// disables the move and `None` uses Arko's default.
    pub background_after: Option<u64>,
    /// How long monitor warnings can wake the agent. `None` uses Arko's
    /// default.
    pub monitor_wakes: Option<arko::monitors::Wakes>,
    /// Who chooses the workers' models.
    pub worker_models: arko::ModelChoice,
    /// Whether workers can use models billed per token. `None` uses
    /// `ARKO_WORKER_BILLING`.
    pub worker_billing: Option<arko::WorkerBilling>,
    /// Whether to enable the daily API budget at Arko's default amount.
    /// `None` uses `ARKO_API_BUDGET`.
    pub api_budget: Option<bool>,
    /// Tools available to agents. `None` uses `ARKO_TOOLS`.
    pub tools: Option<Tools>,
    /// The number of worker levels allowed. Invalid depths become `None`.
    pub worker_depth: Option<u32>,
    /// Whether to fail a worker when it reaches Arko's limit on consecutive
    /// failed model requests.
    pub worker_retry_cap: bool,
    /// Whether the agent that started a worker gets a copy of each message
    /// the user sends to that worker.
    pub message_copies: bool,
    pub outside_access: bool,
    pub text_replies: bool,
    pub cc_compact: bool,
    pub project_instructions: arko::ProjectFiles,
    pub worker_project_instructions: bool,
    /// Instructions for a new chat or `None` if there are none.
    pub chat_instructions: Option<String>,
    /// The Windows shell. `None` uses `ARKO_SHELL`.
    pub shell: Option<arko::WindowsShell>,
    /// MCP config files for every session (Arko's `--mcp-config`).
    pub mcp_config: Vec<PathBuf>,
    /// Whether to enable Arko's built-in skills in every session. `None`
    /// uses `ARKO_BUILTIN_SKILLS`.
    pub builtin_skills: Option<bool>,
    /// Names of built-in skills to omit from every session. Studio skips
    /// names Arko doesn't recognize. `None` uses `ARKO_BUILTIN_SKILLS_OFF`.
    pub builtin_skills_off: Option<Vec<String>>,
    /// The address and port for sharing the web page when a session opens.
    /// `None` disables automatic sharing.
    pub web_page: Option<arko::remote::Bind>,
}

impl Default for SessionDefaults {
    fn default() -> Self {
        Self::from_prefs(&Prefs::default())
    }
}

impl SessionDefaults {
    pub fn from_prefs(prefs: &Prefs) -> Self {
        let new = &prefs.new_sessions;
        let effort = |effort: &Option<String>| effort.as_deref().and_then(|e| e.parse().ok());
        let instructions = new.chat_instructions.trim();
        Self {
            mode: match new.starting_mode() {
                prefs::NewSessionMode::Chat => Mode::Chat,
                _ => Mode::Agent,
            },
            model: new.model.clone().filter(|model| !model.trim().is_empty()),
            effort: effort(&new.effort),
            worker_model: new
                .worker_model
                .clone()
                .filter(|model| !model.trim().is_empty()),
            worker_effort: effort(&new.worker_effort),
            cache_1h: new.cache_1h,
            handover_at: new.handover_at,
            workers_handover_at: new.workers_handover_at,
            background_after: new.background_after,
            monitor_wakes: new
                .monitor_wakes
                .as_deref()
                .and_then(|wakes| arko::monitors::parse_wakes(wakes).ok()),
            worker_models: new.worker_models,
            worker_billing: new.worker_billing,
            api_budget: new.api_budget,
            // Builds without code mode have no Tools setting. Leave the
            // choice to Arko so preferences saved by a build with code mode
            // can't remove file tools from a session.
            tools: new.tools.filter(|_| cfg!(feature = "code-mode")),
            worker_depth: arko::workers::check_depth(new.worker_depth).ok(),
            worker_retry_cap: new.worker_retry_cap,
            message_copies: new.message_copies,
            outside_access: new.outside_access,
            text_replies: new.text_replies,
            cc_compact: new.cc_compact,
            project_instructions: match new.project_instructions {
                prefs::ProjectInstructions::One => arko::ProjectFiles::One,
                prefs::ProjectInstructions::Both => arko::ProjectFiles::Both,
                prefs::ProjectInstructions::Off => arko::ProjectFiles::Off,
            },
            worker_project_instructions: new.worker_project_instructions,
            chat_instructions: (!instructions.is_empty()).then(|| instructions.to_string()),
            shell: prefs.advanced.windows_shell.map(|shell| match shell {
                prefs::WindowsShell::Cmd => arko::WindowsShell::Cmd,
                prefs::WindowsShell::Powershell => arko::WindowsShell::Powershell,
            }),
            mcp_config: prefs.advanced.mcp_config.clone(),
            builtin_skills: prefs.extensions.builtin_skills,
            // Unknown names trigger warnings in every session and have no
            // switch on this page to clear them.
            builtin_skills_off: prefs.extensions.builtin_skills_off.as_ref().map(|names| {
                names
                    .iter()
                    .filter(|name| arko::builtin_skills::names().contains(&name.as_str()))
                    .cloned()
                    .collect()
            }),
            web_page: prefs
                .web_page
                .share_by_default
                .then(|| web_page_bind(&prefs.web_page))
                .flatten(),
        }
    }

    /// Applies the preferences to `options` when a session starts. A
    /// resumed session (`new` is `None`) keeps its original models and
    /// settings, so only preferences common to all sessions apply.
    ///
    /// For a new session, the preferences fill in choices the user left
    /// open in the composer. The engine resolves any remaining model choice
    /// before checking which settings the model supports.
    pub fn apply(&self, options: &mut arko::Options, new: Option<Mode>) {
        options.mcp_config.extend(self.mcp_config.iter().cloned());
        // Apply the built-in skill settings whenever a session opens. In
        // resumed sessions they affect subsequent conversations.
        options.builtin_skills = self.builtin_skills;
        options.builtin_skills_off = self.builtin_skills_off.clone();
        if options.remote.is_none() {
            options.remote = self.web_page;
            options.remote_port_fallback = self.web_page.is_some();
        }
        let Some(mode) = new else {
            return;
        };
        if options.model.is_none() {
            options.model = self.model.clone();
        }
        if options.worker_model.is_none() {
            options.worker_model = self.worker_model.clone();
        }
        if options.worker_effort.is_none() {
            options.worker_effort = self.worker_effort;
        }
        // The engine checks cache support after choosing the default model,
        // even on the first run with no saved or selected model.
        options.cache_1h = self.cache_1h;
        options.handover_at = self.handover_at;
        options.workers_handover_at = self.workers_handover_at;
        options.background_after = self.background_after;
        options.monitor_wakes = self.monitor_wakes;
        options.worker_models = Some(self.worker_models);
        options.worker_billing = self.worker_billing;
        options.api_budget = self
            .api_budget
            .map(|on| on.then_some(arko::workers::DEFAULT_BUDGET));
        options.worker_depth = self.worker_depth;
        options.worker_retry_cap = self
            .worker_retry_cap
            .then_some(arko::workers::DEFAULT_RETRY_CAP);
        options.message_copies = Some(self.message_copies);
        // Keep the tool selection in case the chat switches to Agent.
        options.tools = self.tools;
        if cfg!(windows) {
            options.shell = self.shell;
        }
        match mode {
            Mode::Agent => {
                options.allow_outside_workspace = self.outside_access;
                options.text_replies = Some(self.text_replies);
                options.cc_compact = Some(self.cc_compact);
                options.project_instructions = Some(self.project_instructions);
                options.worker_project_instructions = Some(self.worker_project_instructions);
            }
            Mode::Chat => options.chat_instructions = self.chat_instructions.clone(),
        }
    }
}

/// The environment variable that controls whether workers in new sessions
/// can use models billed per token (`plans`, `ask`, or `api`).
pub const WORKER_BILLING_VARIABLE: &str = "ARKO_WORKER_BILLING";

/// The environment variable for the daily API budget in new sessions (a
/// dollar amount or `off`).
pub const API_BUDGET_VARIABLE: &str = "ARKO_API_BUDGET";

/// The environment variable that selects the tools available to agents in
/// new sessions (`classic`, `both`, or `code`).
pub const TOOLS_VARIABLE: &str = "ARKO_TOOLS";

/// Where a variable is set for every session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetIn {
    /// The app's environment. It takes precedence over all `.env` files.
    Environment,
    /// The `.env` file in Arko's folder or beside the program. For sessions
    /// in a project, the project's `.env` takes precedence over this file.
    File,
}

/// The defaults for worker billing, API budgets, and tools in new sessions.
/// Arko uses these values when the user leaves the preferences unset. The
/// lookup checks the environment for [`WORKER_BILLING_VARIABLE`],
/// [`API_BUDGET_VARIABLE`], and [`TOOLS_VARIABLE`] before reading Arko's
/// `.env` files. A new session also checks the project's `.env` file after
/// the environment but before Arko's files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VariablesFromEnv {
    /// The worker billing policy or `None` if unset or invalid.
    pub worker_billing: Option<arko::WorkerBilling>,
    /// The daily budget in dollars. `Some(None)` disables the budget.
    /// `None` means the variable is unset or invalid.
    pub api_budget: Option<Option<f64>>,
    /// The invalid value of [`WORKER_BILLING_VARIABLE`], if any. Arko
    /// refuses to start sessions that rely on it for worker billing.
    pub bad_worker_billing: Option<String>,
    /// The invalid value of [`API_BUDGET_VARIABLE`], if any. Arko refuses
    /// to start sessions that rely on it for the budget.
    pub bad_api_budget: Option<String>,
    /// Where [`WORKER_BILLING_VARIABLE`] is set, if it is.
    pub billing_set_in: Option<SetIn>,
    /// Where [`API_BUDGET_VARIABLE`] is set, if it is.
    pub budget_set_in: Option<SetIn>,
    /// The tool selection or `None` if unset or invalid.
    pub tools: Option<Tools>,
    /// The invalid value of [`TOOLS_VARIABLE`], if any. Arko refuses to
    /// start sessions that rely on it for tool selection.
    pub bad_tools: Option<String>,
    /// Where [`TOOLS_VARIABLE`] is set, if it is.
    pub tools_set_in: Option<SetIn>,
}

impl VariablesFromEnv {
    /// Reads the current variables using `root` as Arko's folder.
    pub fn read(root: &Path) -> Self {
        let env = arko::Env::for_folder_in(None, true, Some(root));
        let billing = env.var(WORKER_BILLING_VARIABLE);
        let worker_billing = billing.as_deref().and_then(arko::WorkerBilling::parse);
        let budget = env.var(API_BUDGET_VARIABLE);
        let api_budget = budget
            .as_deref()
            .and_then(|value| arko::workers::parse_budget(value).ok());
        let tools_value = env.var(TOOLS_VARIABLE);
        let tools = tools_value.as_deref().and_then(Tools::parse);
        let set_in = |name: &str, value: &Option<String>| {
            value.as_ref().map(|_| {
                let set = std::env::var(name).is_ok_and(|value| !value.trim().is_empty());
                if set { SetIn::Environment } else { SetIn::File }
            })
        };
        Self {
            billing_set_in: set_in(WORKER_BILLING_VARIABLE, &billing),
            budget_set_in: set_in(API_BUDGET_VARIABLE, &budget),
            bad_worker_billing: billing.filter(|_| worker_billing.is_none()),
            bad_api_budget: budget.filter(|_| api_budget.is_none()),
            worker_billing,
            api_budget,
            tools_set_in: set_in(TOOLS_VARIABLE, &tools_value),
            bad_tools: tools_value.filter(|_| tools.is_none()),
            tools,
        }
    }

    /// Returns the tools for new sessions. Arko uses `chosen` if set, then
    /// `ARKO_TOOLS`, then its default.
    pub fn tools(&self, chosen: Option<Tools>) -> Tools {
        chosen.or(self.tools).unwrap_or(Tools::NEW_SESSION)
    }

    /// Returns the worker billing policy for new sessions. Arko uses
    /// `chosen` if set, then `ARKO_WORKER_BILLING`, then its default.
    pub fn worker_billing(&self, chosen: Option<arko::WorkerBilling>) -> arko::WorkerBilling {
        chosen.or(self.worker_billing).unwrap_or_default()
    }

    /// Returns the daily API budget in dollars for new sessions. `chosen`
    /// enables the default amount or disables the budget. If unset, Arko
    /// uses `ARKO_API_BUDGET` or leaves the budget off.
    pub fn api_budget(&self, chosen: Option<bool>) -> Option<f64> {
        match chosen {
            Some(on) => on.then_some(arko::workers::DEFAULT_BUDGET),
            None => self.api_budget.flatten(),
        }
    }
}

/// Returns the configured address and port for the web page, or `None` if
/// the address isn't an IP address.
pub fn web_page_bind(page: &prefs::WebPagePrefs) -> Option<arko::remote::Bind> {
    let address = page.address();
    let address = address.trim_start_matches('[').trim_end_matches(']');
    Some(arko::remote::Bind {
        ip: address.parse::<IpAddr>().ok()?,
        port: page.port,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_first_session_keeps_its_long_cache_preference() {
        let mut prefs = Prefs::default();
        prefs.new_sessions.cache_1h = Some(true);
        let mut options = arko::Options::default();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.model, None);
        assert_eq!(options.cache_1h, Some(true));
    }

    use super::*;

    fn new_options() -> arko::Options {
        arko::Options::default()
    }

    #[test]
    fn the_defaults_leave_every_choice_to_arko() {
        let mut options = new_options();
        SessionDefaults::default().apply(&mut options, Some(Mode::Agent));
        let plain = new_options();
        assert_eq!(options.model, plain.model);
        assert_eq!(options.worker_model, plain.worker_model);
        assert_eq!(options.cache_1h, None);
        assert_eq!(options.handover_at, None);
        assert_eq!(options.background_after, None);
        assert_eq!(options.monitor_wakes, None);
        // Studio passes Arko's worker defaults explicitly.
        assert_eq!(options.worker_models, Some(arko::ModelChoice::Agent));
        assert_eq!(options.worker_depth, Some(arko::workers::DEFAULT_DEPTH));
        assert!(!options.allow_outside_workspace);
        assert_eq!(options.text_replies, Some(true));
        assert_eq!(options.cc_compact, Some(true));
        assert_eq!(options.project_instructions, Some(arko::ProjectFiles::One));
        assert_eq!(options.remote, None);
        assert!(options.mcp_config.is_empty());
        assert_eq!(options.builtin_skills, None);
        assert_eq!(options.builtin_skills_off, None);
    }

    /// The built-in skill preferences apply to new and resumed sessions,
    /// including chats. Studio filters out unknown names to avoid a warning
    /// from Arko in every session.
    #[test]
    fn the_built_in_skill_choice_reaches_new_and_resumed_sessions() {
        let mut prefs = Prefs::default();
        prefs.extensions.builtin_skills = Some(false);
        prefs.extensions.builtin_skills_off = Some(vec![
            "worker-choice".into(),
            "dropped-by-a-later-arko".into(),
        ]);
        let defaults = SessionDefaults::from_prefs(&prefs);
        for mode in [Some(Mode::Agent), Some(Mode::Chat), None] {
            let mut options = new_options();
            defaults.apply(&mut options, mode);
            assert_eq!(options.builtin_skills, Some(false), "{mode:?}");
            assert_eq!(
                options.builtin_skills_off,
                Some(vec!["worker-choice".to_string()]),
                "{mode:?}"
            );
        }
        // Re-enabling built-in skills restores them even in a resumed
        // session that had them disabled.
        prefs.extensions.builtin_skills = Some(true);
        prefs.extensions.builtin_skills_off = Some(Vec::new());
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, None);
        assert_eq!(options.builtin_skills, Some(true));
        assert_eq!(options.builtin_skills_off, Some(Vec::new()));
    }

    #[test]
    fn a_new_agent_session_gets_the_preferences() {
        let mut prefs = Prefs::default();
        let new = &mut prefs.new_sessions;
        new.model = Some("claude-opus-5-5".into());
        new.worker_model = Some("gpt-6.1-sol".into());
        new.worker_effort = Some("medium".into());
        new.cache_1h = Some(true);
        new.handover_at = Some(950_000);
        new.workers_handover_at = Some(300_000);
        new.background_after = Some(0);
        new.monitor_wakes = Some("always".into());
        new.worker_models = arko::ModelChoice::Profiles;
        new.worker_depth = 3;
        new.outside_access = true;
        new.text_replies = false;
        new.cc_compact = false;
        new.project_instructions = prefs::ProjectInstructions::Both;
        new.worker_project_instructions = false;
        new.chat_instructions = "Answer briefly.".into();
        prefs.advanced.mcp_config = vec![PathBuf::from("/home/ada/mcp.json")];
        let defaults = SessionDefaults::from_prefs(&prefs);
        let mut options = new_options();
        defaults.apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(options.worker_model.as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(options.worker_effort, Some(arko::Effort::Medium));
        assert_eq!(options.cache_1h, Some(true));
        assert_eq!(options.handover_at, Some(950_000));
        assert_eq!(options.workers_handover_at, Some(300_000));
        assert_eq!(options.background_after, Some(0));
        assert_eq!(options.monitor_wakes, Some(arko::monitors::Wakes::Always));
        assert_eq!(options.worker_models, Some(arko::ModelChoice::Profiles));
        assert_eq!(options.worker_depth, Some(3));
        assert!(options.allow_outside_workspace);
        assert_eq!(options.text_replies, Some(false));
        assert_eq!(options.cc_compact, Some(false));
        assert_eq!(options.project_instructions, Some(arko::ProjectFiles::Both));
        assert_eq!(options.worker_project_instructions, Some(false));
        assert_eq!(options.chat_instructions, None, "an agent has no chat's");
        assert_eq!(options.mcp_config, [PathBuf::from("/home/ada/mcp.json")]);
    }

    /// New sessions have no worker retry cap unless the preference enables
    /// Arko's default cap. Resumed sessions keep their own setting.
    #[test]
    fn the_worker_retry_cap_is_off_in_a_new_session_unless_chosen() {
        let mut prefs = Prefs::default();
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.worker_retry_cap, None);
        prefs.new_sessions.worker_retry_cap = true;
        let defaults = SessionDefaults::from_prefs(&prefs);
        let mut options = new_options();
        defaults.apply(&mut options, Some(Mode::Agent));
        assert_eq!(
            options.worker_retry_cap,
            Some(arko::workers::DEFAULT_RETRY_CAP)
        );
        let mut options = new_options();
        defaults.apply(&mut options, None);
        assert_eq!(options.worker_retry_cap, None);
    }

    /// New sessions start with message copies off unless the preference
    /// enables them. Resumed sessions keep their own setting.
    #[test]
    fn message_copies_are_off_in_a_new_session_unless_chosen() {
        let mut prefs = Prefs::default();
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.message_copies, Some(false));
        prefs.new_sessions.message_copies = true;
        let defaults = SessionDefaults::from_prefs(&prefs);
        let mut options = new_options();
        defaults.apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.message_copies, Some(true));
        let mut options = new_options();
        defaults.apply(&mut options, None);
        assert_eq!(options.message_copies, None);
    }

    /// Unless preferences override them, worker billing and the daily API
    /// budget come from Arko's environment. By default Arko asks first and
    /// sets no budget. Enabling the budget in Settings uses Arko's default
    /// amount. Resumed sessions keep their own settings.
    #[test]
    fn worker_billing_and_the_budget_are_arkos_until_chosen() {
        let mut prefs = Prefs::default();
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.worker_billing, None);
        assert_eq!(options.api_budget, None);
        prefs.new_sessions.worker_billing = Some(arko::WorkerBilling::Plans);
        prefs.new_sessions.api_budget = Some(true);
        let defaults = SessionDefaults::from_prefs(&prefs);
        let mut options = new_options();
        defaults.apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.worker_billing, Some(arko::WorkerBilling::Plans));
        assert_eq!(
            options.api_budget,
            Some(Some(arko::workers::DEFAULT_BUDGET))
        );
        let mut options = new_options();
        defaults.apply(&mut options, None);
        assert_eq!(options.worker_billing, None);
        assert_eq!(options.api_budget, None);
        // An explicit off setting overrides ARKO_API_BUDGET.
        prefs.new_sessions.api_budget = Some(false);
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.api_budget, Some(None));
    }

    /// Worker billing and the budget come from preferences, then environment
    /// variables, then Arko's defaults. Enabling the budget in preferences
    /// uses Arko's default amount.
    #[test]
    fn billing_left_to_arko_follows_the_variables() {
        use arko::WorkerBilling;
        let unset = VariablesFromEnv::default();
        assert_eq!(unset.worker_billing(None), WorkerBilling::Ask);
        assert_eq!(unset.api_budget(None), None);
        let set = VariablesFromEnv {
            worker_billing: Some(WorkerBilling::Plans),
            api_budget: Some(Some(20.0)),
            ..VariablesFromEnv::default()
        };
        assert_eq!(set.worker_billing(None), WorkerBilling::Plans);
        assert_eq!(set.api_budget(None), Some(20.0));
        assert_eq!(
            set.worker_billing(Some(WorkerBilling::Api)),
            WorkerBilling::Api
        );
        assert_eq!(set.api_budget(Some(false)), None);
        assert_eq!(
            unset.api_budget(Some(true)),
            Some(arko::workers::DEFAULT_BUDGET)
        );
        let off = VariablesFromEnv {
            api_budget: Some(None),
            ..VariablesFromEnv::default()
        };
        assert_eq!(off.api_budget(None), None);
    }

    /// Studio looks up variables as Arko does, including in the `.env` file
    /// in Arko's folder. It treats invalid values as unset but keeps them
    /// for error messages.
    #[test]
    fn the_billing_variables_are_read_from_arkos_env_file() {
        // The test environment takes precedence over the file.
        if std::env::var_os(WORKER_BILLING_VARIABLE).is_some()
            || std::env::var_os(API_BUDGET_VARIABLE).is_some()
        {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(".env"),
            "ARKO_WORKER_BILLING=plans\nARKO_API_BUDGET=25\n",
        )
        .unwrap();
        let read = VariablesFromEnv::read(root.path());
        assert_eq!(read.worker_billing, Some(arko::WorkerBilling::Plans));
        assert_eq!(read.api_budget, Some(Some(25.0)));
        assert_eq!(read.billing_set_in, Some(SetIn::File));
        assert_eq!(read.budget_set_in, Some(SetIn::File));
        // A new session checks its project's .env before Arko's file, so the
        // latter supplies only a default.
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join(".env"), "ARKO_WORKER_BILLING=api\n").unwrap();
        let session = arko::Env::for_folder_in(Some(project.path()), true, Some(root.path()));
        assert_eq!(session.var(WORKER_BILLING_VARIABLE).as_deref(), Some("api"));
        assert_eq!(session.var(API_BUDGET_VARIABLE).as_deref(), Some("25"));
        std::fs::write(
            root.path().join(".env"),
            "ARKO_WORKER_BILLING=sometimes\nARKO_API_BUDGET=off\n",
        )
        .unwrap();
        let read = VariablesFromEnv::read(root.path());
        assert_eq!(read.worker_billing, None);
        assert_eq!(read.bad_worker_billing.as_deref(), Some("sometimes"));
        assert_eq!(read.api_budget, Some(None));
        assert_eq!(read.bad_api_budget, None);
        std::fs::write(root.path().join(".env"), "ARKO_API_BUDGET=lots\n").unwrap();
        let read = VariablesFromEnv::read(root.path());
        assert_eq!(read.api_budget, None);
        assert_eq!(read.bad_api_budget.as_deref(), Some("lots"));
        assert_eq!(read.bad_worker_billing, None);
    }

    /// New agent sessions use the selected tools. New chats keep the choice
    /// for a switch to Agent. Arko chooses if the user didn't. Resumed
    /// sessions keep their own tools.
    #[cfg(feature = "code-mode")]
    #[test]
    fn the_tools_chosen_reach_new_sessions() {
        use arko::code_mode::Tools;
        let mut prefs = Prefs::default();
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.tools, None);
        prefs.new_sessions.tools = Some(Tools::Both);
        let defaults = SessionDefaults::from_prefs(&prefs);
        for mode in [Mode::Agent, Mode::Chat] {
            let mut options = new_options();
            defaults.apply(&mut options, Some(mode));
            assert_eq!(options.tools, Some(Tools::Both), "{mode:?}");
        }
        let mut options = new_options();
        defaults.apply(&mut options, None);
        assert_eq!(options.tools, None);
    }

    /// A build without code mode lets Arko choose the tools regardless of
    /// any choice saved by a build with code mode.
    #[cfg(not(feature = "code-mode"))]
    #[test]
    fn without_code_mode_the_tools_are_arkos() {
        use arko::code_mode::Tools;
        let mut prefs = Prefs::default();
        prefs.new_sessions.tools = Some(Tools::Code);
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.tools, None);
    }

    /// An explicit choice overrides ARKO_TOOLS. Without either, Arko uses
    /// classic tools.
    #[test]
    fn the_tools_left_to_arko_follow_the_variable() {
        use arko::code_mode::Tools;
        assert_eq!(VariablesFromEnv::default().tools(None), Tools::Classic);
        let set = VariablesFromEnv {
            tools: Some(Tools::Code),
            ..VariablesFromEnv::default()
        };
        assert_eq!(set.tools(None), Tools::Code);
        assert_eq!(set.tools(Some(Tools::Both)), Tools::Both);
    }

    /// The model chosen in the composer wins over the default.
    #[test]
    fn what_the_composer_chose_stays() {
        let mut prefs = Prefs::default();
        prefs.new_sessions.model = Some("claude-opus-5-5".into());
        let mut options = new_options();
        options.model = Some("sonnet".into());
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.model.as_deref(), Some("sonnet"));
    }

    /// If a hand-edited file specifies a worker depth Arko would reject,
    /// Studio lets Arko choose the depth instead.
    #[test]
    fn a_worker_depth_out_of_range_is_left_to_arko() {
        for depth in [0, 5, 100] {
            let mut prefs = Prefs::default();
            prefs.new_sessions.worker_depth = depth;
            let mut options = new_options();
            SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
            assert_eq!(options.worker_depth, None, "{depth}");
        }
    }

    #[test]
    fn a_new_chat_gets_its_instructions_and_no_agent_settings() {
        let mut prefs = Prefs::default();
        prefs.new_sessions.chat_instructions = "  Answer briefly.\n".into();
        prefs.new_sessions.outside_access = true;
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Chat));
        assert_eq!(
            options.chat_instructions.as_deref(),
            Some("Answer briefly.")
        );
        assert!(!options.allow_outside_workspace);
        assert_eq!(options.text_replies, None);
        assert_eq!(options.project_instructions, None);
    }

    /// Resumed sessions keep their own models and settings. Passing
    /// different values would only trigger a notice from Arko.
    #[test]
    fn a_resumed_session_gets_only_the_mcp_files_and_the_web_page() {
        let mut prefs = Prefs::default();
        prefs.new_sessions.model = Some("claude-opus-5-5".into());
        prefs.new_sessions.handover_at = Some(300_000);
        prefs.new_sessions.worker_models = arko::ModelChoice::Session;
        prefs.new_sessions.outside_access = true;
        prefs.advanced.mcp_config = vec![PathBuf::from("/home/ada/mcp.json")];
        prefs.web_page.share_by_default = true;
        prefs.web_page.address = Some("0.0.0.0".into());
        prefs.web_page.port = Some(9000);
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, None);
        assert_eq!(options.model, None);
        assert_eq!(options.handover_at, None);
        assert_eq!(options.workers_handover_at, None);
        assert_eq!(options.worker_models, None);
        assert_eq!(options.worker_depth, None);
        assert!(!options.allow_outside_workspace);
        assert_eq!(options.text_replies, None);
        assert_eq!(options.mcp_config.len(), 1);
        let bind = options.remote.unwrap();
        assert_eq!(bind.ip.to_string(), "0.0.0.0");
        assert_eq!(bind.port, Some(9000));
    }

    #[test]
    fn the_engine_applies_the_cache_preference_after_choosing_its_models() {
        let mut prefs = Prefs::default();
        prefs.new_sessions.cache_1h = Some(true);
        let defaults = SessionDefaults::from_prefs(&prefs);
        for model in [
            None,
            Some("claude-sonnet-5-5"),
            Some("cc:opus"),
            Some("gpt-6.1-sol"),
        ] {
            let mut options = new_options();
            options.model = model.map(str::to_string);
            defaults.apply(&mut options, Some(Mode::Agent));
            assert_eq!(options.cache_1h, Some(true));
        }
        // An explicit off setting overrides ARKO_CACHE_1H.
        prefs.new_sessions.cache_1h = Some(false);
        let mut options = new_options();
        SessionDefaults::from_prefs(&prefs).apply(&mut options, Some(Mode::Agent));
        assert_eq!(options.cache_1h, Some(false));
    }

    #[test]
    fn the_web_page_is_served_from_the_start_only_when_asked() {
        let mut prefs = Prefs::default();
        assert_eq!(SessionDefaults::from_prefs(&prefs).web_page, None);
        prefs.web_page.share_by_default = true;
        // The default covers every network this computer is on.
        let bind = SessionDefaults::from_prefs(&prefs).web_page.unwrap();
        assert_eq!(bind.ip.to_string(), "0.0.0.0");
        assert_eq!(bind.port, None);
        prefs.web_page.address = Some("127.0.0.1".into());
        let bind = SessionDefaults::from_prefs(&prefs).web_page.unwrap();
        assert_eq!(bind, arko::remote::Bind::default(), "arko's own");
        prefs.web_page.address = Some("[::1]".into());
        assert_eq!(
            SessionDefaults::from_prefs(&prefs)
                .web_page
                .unwrap()
                .ip
                .to_string(),
            "::1"
        );
        prefs.web_page.address = Some("my-laptop".into());
        assert_eq!(SessionDefaults::from_prefs(&prefs).web_page, None);
    }

    #[test]
    fn efforts_and_empty_names_are_read_as_arko_reads_them() {
        let mut prefs = Prefs::default();
        prefs.new_sessions.effort = Some("HIGH".into());
        prefs.new_sessions.worker_effort = Some("lots".into());
        prefs.new_sessions.model = Some("  ".into());
        let defaults = SessionDefaults::from_prefs(&prefs);
        assert_eq!(defaults.effort, Some(arko::Effort::High));
        assert_eq!(defaults.worker_effort, None);
        assert_eq!(defaults.model, None);
    }
}
