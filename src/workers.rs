//! Worker ordering and formatting for lists.

use std::collections::HashMap;

use arko::remote::{WorkerState, WorkerSummary};
use arko::workers::MODELS_APPLIES;
use arko::{ModelChoice, WorkerBilling};

/// The time a finished worker stays in the current list before moving to
/// the "Finished" group at the bottom.
pub const ENDED_SHOWS_FOR_MS: i64 = 5 * 60 * 1000;

/// Replaces straight apostrophes in Arko's text with typographic ones for
/// the app.
pub fn curly(text: &str) -> String {
    text.replace('\'', "’")
}

/// Returns Arko's description of the "Worker depth" setting.
pub fn depth_about() -> String {
    curly(arko::workers::depth_about())
}

/// Describes what `depth` allows for the current model `choice` in Arko's
/// words. Workers on the session's model can't start workers at any
/// depth.
pub fn depth_effect(depth: u32, choice: ModelChoice) -> String {
    curly(&arko::workers::depth_effect(depth, choice))
}

/// Returns Arko's description of "Worker retry cap" for the current state
/// (`on` or off).
pub fn retry_cap_about(on: bool) -> String {
    curly(&arko::workers::retry_cap_about(
        on.then_some(arko::workers::DEFAULT_RETRY_CAP),
    ))
}

/// Returns Arko's description of "Message copies" for the current state
/// (`on` or off).
pub fn copies_about(on: bool) -> String {
    curly(arko::workers::copies_about(on))
}

/// Returns Arko's line under "Models for workers" for the selected
/// `choice`, or an empty string where the choice's label says it all.
pub fn models_note(choice: ModelChoice) -> String {
    choice.note().map(curly).unwrap_or_default()
}

/// Returns Arko's line under "Worker billing" for the selected `billing`,
/// or an empty string where the choice's label says it all.
pub fn billing_note(billing: WorkerBilling) -> String {
    billing.note().map(curly).unwrap_or_default()
}

/// Returns `note` followed by Arko's sentence saying a change to a worker
/// setting applies to the next worker started, for an open session.
pub fn applies_to_next_worker(note: &str) -> String {
    let applies = curly(MODELS_APPLIES);
    if note.is_empty() {
        applies
    } else {
        format!("{note} {applies}")
    }
}

/// Returns Arko's description of "Daily API budget" for `budget` in
/// dollars or for the disabled setting.
pub fn budget_about(budget: Option<f64>) -> String {
    curly(&arko::workers::budget_about(budget))
}

/// Returns the total time worked across runs, including those before the
/// session reopened. Returns `None` for a worker waiting for its first
/// run.
pub fn run_time_ms(worker: &WorkerSummary, now: i64) -> Option<i64> {
    (worker.state != WorkerState::Queued || worker.ran_ms > 0)
        .then(|| i64::try_from(worker.run_time_ms(now)).unwrap_or(i64::MAX))
}

/// The section of the list containing a worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    /// Running or waiting, or ended less than [`ENDED_SHOWS_FOR_MS`] ago.
    Current,
    /// The collapsed "Finished" group holds older results and workers
    /// that ended before the session opened.
    Finished,
}

/// Returns the section for `worker` at `now`. A failure stays visible
/// until the user has `seen` it by opening it in the panel.
pub fn section(worker: &WorkerSummary, now: i64, seen: bool) -> Section {
    if worker.state.is_active() || (worker.state == WorkerState::Failed && !seen) {
        return Section::Current;
    }
    // A worker restored without a start time ended before this session
    // opened.
    match (worker.started_at, worker.ended_at) {
        (Some(_), Some(ended)) if now - ended < ENDED_SHOWS_FOR_MS => Section::Current,
        _ => Section::Finished,
    }
}

/// Returns the next time after `now` when a worker will move to
/// "Finished", if any. `seen` identifies workers the user has opened.
pub fn next_move(workers: &[WorkerSummary], now: i64, seen: impl Fn(&str) -> bool) -> Option<i64> {
    workers
        .iter()
        .filter(|worker| {
            section(worker, now, seen(&worker.id)) == Section::Current
                && !worker.state.is_active()
                && (worker.state != WorkerState::Failed || seen(&worker.id))
        })
        .filter_map(|worker| worker.ended_at)
        .map(|ended| ended + ENDED_SHOWS_FOR_MS)
        .min()
}

/// Formats the worker setup as in the terminal. Lists the shortest
/// identifying model name, effort, and profile followed by any
/// restrictions on skills and MCP servers ("sol · high · 3d-judge · 2
/// skills · no MCP"). Returns `None` until the session records the setup.
pub fn setup_label(worker: &WorkerSummary) -> Option<String> {
    let parts = setup_words(worker);
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Returns the parts of [`setup_label`] as separate items.
pub fn setup_words(worker: &WorkerSummary) -> Vec<String> {
    let known = |text: &Option<String>| text.clone().filter(|text| !text.is_empty());
    let mut parts: Vec<String> = Vec::new();
    parts.extend(known(&worker.model).map(|model| arko::workers::short_model_name(&model)));
    parts.extend(known(&worker.effort));
    parts.extend(known(&worker.profile));
    parts.extend(narrowed_words(worker));
    parts
}

/// Arko's label for workers billed per token. Workers on a plan have no
/// billing label.
pub const BILLED_PER_TOKEN: &str = "billed per token";

/// The one-word label used in model lists for per-token billing. Worker
/// rows use it to save space.
pub const BILLED_PER_TOKEN_SHORT: &str = "API";

/// Checks whether Arko bills `worker` per token for the session's
/// `models`. Returns false if the model hasn't been recorded yet.
pub fn billed_per_token(worker: &WorkerSummary, models: &arko::remote::Models) -> bool {
    worker
        .model
        .as_deref()
        .filter(|model| !model.is_empty())
        .is_some_and(|model| arko::models::billing(models, model).is_some())
}

/// Counts the skills and MCP servers available to a restricted worker as
/// on the web page ("2 skills", "no skills", "1 MCP server", or "no MCP").
/// Omits counts if the worker has the same access as the agent that
/// started it.
pub fn narrowed_words(worker: &WorkerSummary) -> Vec<String> {
    let count = |names: &[String], one: &str, many: &str, none: &str| match names.len() {
        0 => none.to_string(),
        count => crate::figures::plural(count, one, many),
    };
    let mut words = Vec::new();
    if let Some(skills) = &worker.skills {
        words.push(count(skills, "skill", "skills", "no skills"));
    }
    if let Some(mcp) = &worker.mcp {
        words.push(count(mcp, "MCP server", "MCP servers", "no MCP"));
    }
    words
}

/// Describes a restricted worker's setup in the format used by
/// `start_agent`. For example, "Runs sonnet at xhigh effort, profile
/// impl-light, with only the skills ponytail and release-notes and no MCP
/// servers." Returns `None` for workers with the same access as their
/// parent.
pub fn narrowed_sentence(worker: &WorkerSummary) -> Option<String> {
    let only = |noun: &str, names: &[String]| match names {
        [] => format!("no {noun}s"),
        [one] => format!("only the {noun} {one}"),
        many => format!(
            "only the {noun}s {}",
            crate::backend::extensions::and_list(many)
        ),
    };
    let mut phrases: Vec<String> = Vec::new();
    phrases.extend(worker.skills.as_deref().map(|names| only("skill", names)));
    phrases.extend(worker.mcp.as_deref().map(|names| only("MCP server", names)));
    if phrases.is_empty() {
        return None;
    }
    let known = |text: &Option<String>| text.clone().filter(|text| !text.is_empty());
    let mut runs: Vec<String> = Vec::new();
    if let Some(model) = known(&worker.model) {
        runs.push(match known(&worker.effort) {
            Some(effort) => format!("Runs {model} at {effort} effort"),
            None => format!("Runs {model}"),
        });
    }
    runs.extend(known(&worker.profile).map(|profile| format!("profile {profile}")));
    let has = phrases.join(" and ");
    Some(if runs.is_empty() {
        format!("Has {has}.")
    } else {
        format!("{}, with {has}.", runs.join(", "))
    })
}

/// The session's default model and effort for workers. A worker card
/// names the model or effort only when it differs from the default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usual {
    pub model: String,
    pub effort: String,
}

impl Usual {
    pub fn of(models: &arko::remote::Models) -> Self {
        Self {
            model: models.workers.clone(),
            effort: models.workers_effort.clone(),
        }
    }
}

/// Formats a transcript card's setup like Arko's worker line. Shows the
/// profile if present. Otherwise shows the model and effort if they
/// differ from the defaults. Appends any restrictions on skills and MCP
/// servers.
///
/// Examples include "impl-light", "sol · xhigh", "low effort", and
/// "impl-light · 2 skills · no MCP". Returns `None` for the usual setup.
pub fn card_setup(worker: &WorkerSummary, usual: &Usual) -> Option<String> {
    let known = |text: &Option<String>| text.clone().filter(|text| !text.is_empty());
    if let Some(profile) = known(&worker.profile) {
        let mut parts = vec![profile];
        parts.extend(narrowed_words(worker));
        return Some(parts.join(" · "));
    }
    let model = known(&worker.model)
        .filter(|model| *model != usual.model)
        .map(|model| arko::workers::short_model_name(&model));
    let effort = known(&worker.effort).filter(|effort| *effort != usual.effort);
    let mut parts: Vec<String> = match (model, effort) {
        (Some(model), Some(effort)) => vec![format!("{model} · {effort}")],
        (Some(model), None) => vec![model],
        (None, Some(effort)) => vec![format!("{effort} effort")],
        (None, None) => Vec::new(),
    };
    parts.extend(narrowed_words(worker));
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Formats the cost of the worker's model calls like the status bar.
/// Shows the amount billed or an estimate at API prices for work on a
/// plan ("≈ $0.12"). Returns `None` until there's a cost to show.
pub fn cost_label(worker: &WorkerSummary) -> Option<String> {
    if worker.cost_billed >= 0.005 {
        Some(crate::figures::dollars(worker.cost_billed))
    } else if worker.cost_list >= 0.005 {
        Some(format!("≈ {}", crate::figures::dollars(worker.cost_list)))
    } else {
        None
    }
}

/// Formats the total cost of the worker and its descendants ("$0.42 with
/// its workers" or "≈ $0.42 with its workers" when a plan covered calls).
/// As in Arko, the total appears only when descendants add to the
/// worker's own cost.
pub fn family_cost_label(worker: &WorkerSummary) -> Option<String> {
    let (billed, list) = (worker.family_cost_billed, worker.family_cost_list);
    if list < worker.cost_list + 0.005 {
        return None;
    }
    let figure = if list > billed + 0.005 {
        format!("≈ {}", crate::figures::dollars(list))
    } else {
        crate::figures::dollars(billed)
    };
    Some(format!("{figure} with its workers"))
}

/// Formats a worker row's individual cost followed by its total cost with
/// descendants.
pub fn costs_label(worker: &WorkerSummary) -> Option<String> {
    let parts: Vec<String> = [cost_label(worker), family_cost_label(worker)]
        .into_iter()
        .flatten()
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Lists running workers in the stop confirmation dialog. Each entry in
/// `running` pairs a worker ID with its parent's ID if any. Children
/// follow their parent and name it, for example "3 workers (r1, r2 under
/// r1, r3)".
pub fn running_text(running: &[(String, Option<String>)]) -> String {
    let summaries: Vec<WorkerSummary> = running
        .iter()
        .map(|(id, parent)| {
            let mut worker = WorkerSummary::new(id);
            worker.parent = parent.clone();
            worker
        })
        .collect();
    let names: Vec<String> = arko::remote::family_order(&summaries)
        .into_iter()
        .map(|index| match &running[index] {
            (id, Some(parent)) => format!("{id} under {parent}"),
            (id, None) => id.clone(),
        })
        .collect();
    format!(
        "{} ({})",
        crate::figures::plural(names.len(), "worker", "workers"),
        names.join(", ")
    )
}

/// Builds a screen reader label with the worker ID, parent if any, task,
/// and state. Uses Arko's wording for the parent, for example "r3 (under
/// r1), Fix the tokenizer tests, Running".
pub fn row_label(worker: &WorkerSummary) -> String {
    let mut label = worker.id.clone();
    if let Some(parent) = &worker.parent {
        label.push_str(&format!(" (under {parent})"));
    }
    if !worker.title.is_empty() {
        label.push_str(&format!(", {}", worker.title));
    }
    label.push_str(&format!(", {}", state_label(worker.state)));
    label
}

/// Describes Stop in the worker view. If `with_workers` is true, the
/// worker has children that will also stop.
pub fn stop_tip(with_workers: bool) -> &'static str {
    if with_workers {
        "Stop this worker and its workers (Arko can resume them)"
    } else {
        "Stop this worker (Arko can resume it)"
    }
}

/// A worker's position in a list that groups children under their parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    /// The index in the input list.
    pub index: usize,
    /// The nesting depth. Workers started by the main agent are at level
    /// 0.
    pub level: usize,
    /// The index of the worker at the root of this family.
    pub root: usize,
}

/// Lists workers in Arko's display order
/// ([`arko::remote::family_order`]). Visits each worker before its
/// children in a depth-first traversal. Siblings appear in start order. A
/// worker whose parent isn't in the list starts a new family.
pub fn tree(workers: &[WorkerSummary]) -> Vec<Placed> {
    let index_of: std::collections::HashMap<&str, usize> = workers
        .iter()
        .enumerate()
        .map(|(index, worker)| (worker.id.as_str(), index))
        .collect();
    // Assign each worker a depth and family as we reach it. Parents come
    // first unless they form a cycle. A cycle starts a family.
    let mut reached: Vec<Option<(usize, usize)>> = vec![None; workers.len()];
    arko::remote::family_order(workers)
        .into_iter()
        .map(|index| {
            let above = workers[index]
                .parent
                .as_deref()
                .and_then(|parent| index_of.get(parent).copied())
                .filter(|parent| *parent != index)
                .and_then(|parent| reached[parent]);
            let (level, root) = match above {
                Some((level, root)) => (level + 1, root),
                None => (0, index),
            };
            reached[index] = Some((level, root));
            Placed { index, level, root }
        })
        .collect()
}

/// Returns each worker's section at `now` by index in `workers`. A family
/// moves to "Finished" only when every member qualifies. This keeps
/// finished workers together with active parents. `seen` identifies
/// failures the user has opened.
pub fn family_sections(
    workers: &[WorkerSummary],
    tree: &[Placed],
    now: i64,
    seen: impl Fn(&str) -> bool,
) -> Vec<Section> {
    let mut current = vec![false; workers.len()];
    for placed in tree {
        let worker = &workers[placed.index];
        if section(worker, now, seen(&worker.id)) == Section::Current {
            current[placed.root] = true;
        }
    }
    let mut sections = vec![Section::Finished; workers.len()];
    for placed in tree {
        if current[placed.root] {
            sections[placed.index] = Section::Current;
        }
    }
    sections
}

/// Formats elapsed time in a worker list ("12 s", "4 m", or "1 h 05 m").
/// With hours present, minutes use two digits so right-aligned times line
/// up in tabular figures.
pub fn elapsed_label(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} m", seconds / 60),
        _ => format!("{} h {:02} m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// A handover size for a worker or model that overrides the default for
/// workers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandoverSize {
    /// The threshold in input tokens.
    pub at: usize,
    /// Whether Claude Code compacts the worker's conversation at this
    /// threshold.
    pub compacts: bool,
}

impl HandoverSize {
    /// Returns the handover sizes set for workers or their models in
    /// `facts`, indexed by worker ID.
    pub fn of(facts: &[arko::details::WorkerFacts]) -> HashMap<String, HandoverSize> {
        facts
            .iter()
            .filter(|worker| worker.handover_scoped)
            .filter_map(|worker| {
                let at = worker.handover_at?;
                let size = HandoverSize {
                    at,
                    compacts: worker.compacts,
                };
                Some((worker.id.clone(), size))
            })
            .collect()
    }

    /// Formats the threshold as in Arko's worker list ("hands over at
    /// 300k tokens of input").
    pub fn words(self) -> String {
        let how = if self.compacts {
            "Claude Code compacts at"
        } else {
            "hands over at"
        };
        format!(
            "{how} {} tokens of input",
            crate::session_info::handover_value(self.at)
        )
    }
}

/// Formats the context size like the status bar ("8.2k", "142k", "1.02M"
/// or "1M").
pub fn tokens_label(tokens: usize) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        // Truncate rather than round so 9,990 becomes "9.9k" instead of
        // "10.0k".
        1_000..10_000 => format!("{:.1}k", (tokens / 100) as f64 / 10.),
        10_000..1_000_000 => format!("{}k", tokens / 1_000),
        _ => {
            let millions = format!("{:.2}", (tokens / 10_000) as f64 / 100.);
            format!("{}M", millions.trim_end_matches('0').trim_end_matches('.'))
        }
    }
}

/// Returns a one-word state for tooltips and the panel header.
pub fn state_label(state: WorkerState) -> &'static str {
    match state {
        WorkerState::Queued => "Waiting",
        WorkerState::Running => "Running",
        WorkerState::Finished => "Finished",
        WorkerState::Failed => "Failed",
        WorkerState::Stopped => "Stopped",
        // A state a later arko adds.
        _ => "Ended",
    }
}

/// Returns Arko's full reason for a failure or stop if available.
pub fn end_reason(worker: &WorkerSummary) -> Option<&str> {
    matches!(worker.state, WorkerState::Failed | WorkerState::Stopped)
        .then_some(worker.error.as_deref())
        .flatten()
        .map(str::trim)
        .filter(|error| !error.is_empty())
}

/// Summarizes the last action in one line. Uses the first line of a
/// finished worker's report or a failed worker's full error because
/// `last` truncates errors. Otherwise shows the latest call or the reason
/// for stopping.
pub fn last_line(worker: &WorkerSummary) -> Option<String> {
    fn first(text: &str) -> Option<&str> {
        text.lines().find(|line| !line.trim().is_empty())
    }
    let report = (worker.state == WorkerState::Finished)
        .then_some(worker.report.as_deref())
        .flatten()
        .and_then(first);
    let error = end_reason(worker)
        .filter(|_| worker.state == WorkerState::Failed)
        .and_then(first);
    report
        .or(error)
        .or(worker.last.as_deref().and_then(first))
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
}

/// Creates a finished worker with `tokens` of conversation for tests. Its
/// prompt cache expired `expired_ms` ago (negative while still valid).
/// Rereading the conversation costs $1.36.
#[cfg(test)]
pub fn ended_with_cache(id: &str, expired_ms: i64, tokens: u64) -> WorkerSummary {
    let mut worker = WorkerSummary::new(id);
    worker.state = WorkerState::Finished;
    worker.cache_expires_at = Some(chrono::Utc::now().timestamp_millis() - expired_ms);
    worker.reread_tokens = Some(tokens);
    worker.reread_dollars = Some(1.36);
    worker
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(
        id: &str,
        state: WorkerState,
        started: Option<i64>,
        ended: Option<i64>,
    ) -> WorkerSummary {
        let mut summary = WorkerSummary::new(id);
        summary.title = format!("Task of {id}");
        summary.state = state;
        summary.tool_calls = 3;
        summary.started_at = started;
        summary.ended_at = ended;
        summary.ran_ms = started.zip(ended).map_or(0, |(s, e)| (e - s).max(0) as u64);
        summary.running_since = started.filter(|_| state == WorkerState::Running);
        summary
    }

    /// The models setting says only what the chosen option's label leaves
    /// out, in Arko's words, and an open session adds when a change applies.
    #[test]
    fn the_models_setting_reads_in_arkos_words() {
        for choice in ModelChoice::ALL {
            let note = models_note(choice);
            assert!(!note.contains("applies"), "{note}");
            assert!(!note.contains('\''), "{note}");
        }
        assert_eq!(models_note(ModelChoice::Agent), "");
        assert_eq!(
            models_note(ModelChoice::Session),
            "No worker starts workers."
        );
        assert_eq!(
            applies_to_next_worker(""),
            "Applies to the next worker started."
        );
        assert_eq!(
            applies_to_next_worker(&models_note(ModelChoice::Profiles)),
            "Can’t choose a model or effort. Applies to the next worker started."
        );
        assert_eq!(curly("Session's worker model"), "Session’s worker model");
    }

    /// The depth setting says what it does as soon as it is set, with no
    /// word about taking effect later, and nothing is left in Arko's straight
    /// apostrophes.
    #[test]
    fn the_depth_setting_reads_in_arkos_words() {
        let about = depth_about();
        assert_eq!(
            about,
            "Levels of workers, 1 to 4. At 1 only the main agent starts workers."
        );
        let agent = ModelChoice::Agent;
        assert_eq!(
            depth_effect(1, agent),
            "Only the main agent starts workers."
        );
        let three = depth_effect(3, agent);
        assert_eq!(
            three,
            "Workers can go 3 levels deep, and a worker can start workers of its own when the agent that starts it says so."
        );
        // Every worker on the session's model starts none, so the depth
        // row can't promise nesting beside a models row that rules it out.
        let session = depth_effect(3, ModelChoice::Session);
        assert_eq!(
            session,
            "No worker starts workers, because every worker runs the session’s worker model."
        );
        for text in [
            about,
            depth_effect(2, agent),
            three,
            depth_effect(1, agent),
            session,
        ] {
            assert!(!text.contains('\''), "{text}");
            assert!(!text.contains("takes effect"), "{text}");
        }
    }

    /// The dialog that asks before stopping lists each running worker with
    /// the workers it started after it, and says whose a worker is.
    #[test]
    fn the_stop_dialog_lists_running_workers_by_family() {
        let list = |workers: &[(&str, Option<&str>)]| {
            let workers: Vec<_> = workers
                .iter()
                .map(|(id, parent)| (id.to_string(), parent.map(str::to_string)))
                .collect();
            running_text(&workers)
        };
        assert_eq!(list(&[("r1", None)]), "1 worker (r1)");
        assert_eq!(
            list(&[
                ("r1", None),
                ("r2", None),
                ("r3", Some("r1")),
                ("r4", Some("r3"))
            ]),
            "4 workers (r1, r3 under r1, r4 under r3, r2)"
        );
        // A worker whose starter isn't running still says whose it is.
        assert_eq!(list(&[("r5", Some("r2"))]), "1 worker (r5 under r2)");
        assert_eq!(list(&[("r1", None), ("r2", None)]), "2 workers (r1, r2)");
    }

    /// The message copies setting says what it does with it on or off, in
    /// Arko's words with the app's apostrophes.
    #[test]
    fn the_message_copies_setting_reads_in_arkos_words() {
        use arko::workers::{COPIES_NAME, copies_command};
        assert_eq!(COPIES_NAME, "Message copies");
        assert!(copies_about(true).starts_with("The agent that started a worker gets a copy"));
        assert_eq!(
            copies_about(false),
            "Only the worker gets your messages to it."
        );
        for on in [true, false] {
            assert!(!copies_about(on).contains('\''));
            assert!(arko::commands::find(&copies_command(on)).is_some());
        }
        assert_eq!(copies_command(false), "/message-copies off");
    }

    /// Worker billing and the daily API budget say what they do in Arko's
    /// words, and their commands are Arko's.
    #[test]
    fn worker_billing_and_the_budget_read_in_arkos_words() {
        use arko::workers::{BUDGET_NAME, budget_command};
        assert_eq!(billing_note(WorkerBilling::Ask), "");
        assert_eq!(
            billing_note(WorkerBilling::Plans),
            "cc:, agy: and ChatGPT login models only."
        );
        assert_eq!(BUDGET_NAME, "Daily API budget");
        assert_eq!(budget_about(None), "On stops new API workers at $10 a day.");
        assert!(budget_about(Some(20.0)).starts_with("New API workers stop at $20 a day"));
        for billing in WorkerBilling::ALL {
            assert!(arko::commands::find(&billing.command()).is_some());
        }
        for on in [true, false] {
            assert!(arko::commands::find(&budget_command(on)).is_some());
        }
    }

    #[test]
    fn times_include_runs_before_the_session_reopened() {
        let queued = worker("r1", WorkerState::Queued, None, None);
        assert_eq!(run_time_ms(&queued, 5_000), None);
        let mut restored = worker("r1", WorkerState::Finished, None, None);
        restored.ran_ms = 60_000;
        assert_eq!(run_time_ms(&restored, 100_000), Some(60_000));
        restored.state = WorkerState::Running;
        restored.running_since = Some(200_000);
        assert_eq!(run_time_ms(&restored, 230_000), Some(90_000));
        // The clock may move backwards, but the earlier runs remain.
        assert_eq!(run_time_ms(&restored, 190_000), Some(60_000));
        restored.state = WorkerState::Queued;
        restored.running_since = None;
        assert_eq!(run_time_ms(&restored, 300_000), Some(60_000));
    }

    #[test]
    fn ended_workers_stay_five_minutes_then_go_to_finished() {
        let now = 1_000_000;
        let running = worker("r1", WorkerState::Running, Some(0), None);
        let just_done = worker("r2", WorkerState::Finished, Some(0), Some(now - 60_000));
        let long_done = worker(
            "r3",
            WorkerState::Failed,
            Some(0),
            Some(now - ENDED_SHOWS_FOR_MS),
        );
        let restored = worker("r4", WorkerState::Finished, None, Some(now));
        assert_eq!(section(&running, now, true), Section::Current);
        assert_eq!(section(&just_done, now, true), Section::Current);
        assert_eq!(section(&long_done, now, true), Section::Finished);
        assert_eq!(section(&restored, now, true), Section::Finished);
        // A failure stays in sight until the user has seen it.
        assert_eq!(section(&long_done, now, false), Section::Current);
        assert_eq!(
            next_move(std::slice::from_ref(&long_done), now, |_| false),
            None
        );
        let all = [running, just_done, long_done, restored];
        assert_eq!(
            next_move(&all, now, |_| true),
            Some(now - 60_000 + ENDED_SHOWS_FOR_MS)
        );
        assert_eq!(next_move(&all[..1], now, |_| true), None);
    }

    /// Match the terminal's short model name, effort, and profile.
    #[test]
    fn a_workers_setup_reads_in_a_few_words() {
        let mut worker = worker("r1", WorkerState::Running, Some(0), None);
        assert_eq!(setup_label(&worker), None);
        worker.model = Some("gpt-6.2-sol".into());
        assert_eq!(setup_label(&worker).as_deref(), Some("sol"));
        worker.effort = Some("high".into());
        worker.profile = Some("3d-judge".into());
        assert_eq!(
            setup_label(&worker).as_deref(),
            Some("sol · high · 3d-judge")
        );
        worker.model = Some("cc:claude-opus-5-5".into());
        worker.effort = None;
        worker.profile = None;
        assert_eq!(setup_label(&worker).as_deref(), Some("cc:opus"));
        // A model no alias names stays as it is, cut when it is long.
        worker.model = Some("openrouter:vendor/some-model-with-a-very-long-slug".into());
        let label = setup_label(&worker).unwrap();
        assert!(
            label.ends_with('…') && label.chars().count() <= 28,
            "{label}"
        );
        worker.model = None;
        worker.profile = Some("reviewer".into());
        assert_eq!(setup_label(&worker).as_deref(), Some("reviewer"));
    }

    /// Use Arko's per-token billing rules. Anthropic API models always
    /// qualify. OpenAI models qualify only with an API key. Exclude plan
    /// models and workers with no recorded model.
    #[test]
    fn a_worker_is_billed_per_token_as_arko_bills_its_model() {
        let session = |auth: &str| arko::remote::Models {
            openai_auth: Some(auth.to_string()),
            ..arko::remote::Models::default()
        };
        let (login, key) = (session("ChatGPT login"), session("OpenAI API key"));
        let mut worker = worker("r1", WorkerState::Running, Some(0), None);
        assert!(!billed_per_token(&worker, &login));
        for (model, on_login, on_key) in [
            ("claude-opus-5-5", true, true),
            ("cc:claude-opus-5-5", false, false),
            ("gpt-6.2-sol", false, true),
        ] {
            worker.model = Some(model.into());
            assert_eq!(billed_per_token(&worker, &login), on_login, "{model}");
            assert_eq!(billed_per_token(&worker, &key), on_key, "{model}");
        }
    }

    /// Show skill and server counts only for a restricted set. Match the
    /// web page's counts and use the full sentence in the tooltip. Keep
    /// the usual label for workers that inherit the parent's full set.
    #[test]
    fn a_worker_names_its_skills_and_servers_only_when_they_are_narrowed() {
        let names = |names: &[&str]| Some(names.iter().map(|name| name.to_string()).collect());
        let mut worker = worker("r5", WorkerState::Running, Some(0), None);
        worker.model = Some("cc:claude-sonnet-5-5".into());
        worker.effort = Some("xhigh".into());
        worker.profile = Some("impl-light".into());
        assert_eq!(
            setup_label(&worker).as_deref(),
            Some("cc:sonnet · xhigh · impl-light")
        );
        assert_eq!(narrowed_sentence(&worker), None);
        worker.skills = names(&["ponytail", "release-notes"]);
        worker.mcp = Some(Vec::new());
        assert_eq!(
            setup_label(&worker).as_deref(),
            Some("cc:sonnet · xhigh · impl-light · 2 skills · no MCP")
        );
        assert_eq!(
            narrowed_sentence(&worker).as_deref(),
            Some(
                "Runs cc:claude-sonnet-5-5 at xhigh effort, profile impl-light, with only the skills ponytail and release-notes and no MCP servers."
            )
        );
        worker.skills = Some(Vec::new());
        worker.mcp = names(&["github"]);
        assert_eq!(
            narrowed_words(&worker),
            ["no skills".to_string(), "1 MCP server".to_string()]
        );
        assert_eq!(
            narrowed_sentence(&worker).as_deref(),
            Some(
                "Runs cc:claude-sonnet-5-5 at xhigh effort, profile impl-light, with no skills and only the MCP server github."
            )
        );
        worker.skills = names(&["ponytail"]);
        worker.mcp = names(&["github", "sentry", "figma"]);
        assert_eq!(
            narrowed_words(&worker),
            ["1 skill".to_string(), "3 MCP servers".to_string()]
        );
        // Show the available details even before the session records the
        // model.
        worker.model = None;
        worker.effort = None;
        worker.profile = None;
        worker.mcp = None;
        assert_eq!(
            narrowed_sentence(&worker).as_deref(),
            Some("Has only the skill ponytail.")
        );
        // The card in the transcript names the narrowed sets too, after the
        // profile.
        let usual = Usual::default();
        worker.profile = Some("impl-light".into());
        assert_eq!(
            card_setup(&worker, &usual).as_deref(),
            Some("impl-light · 1 skill")
        );
        worker.profile = None;
        assert_eq!(card_setup(&worker, &usual).as_deref(), Some("1 skill"));
        worker.skills = None;
        assert_eq!(card_setup(&worker, &usual), None);
    }

    /// A card names a worker's profile, or else its model when workers start
    /// on another, and its effort when that is another too.
    #[test]
    fn a_card_names_a_workers_setup_only_when_it_is_not_the_usual_one() {
        let usual = Usual {
            model: "gpt-6-luna".into(),
            effort: "high".into(),
        };
        let card = |model: Option<&str>, effort: Option<&str>, profile: Option<&str>| {
            let mut worker = worker("r5", WorkerState::Running, Some(0), None);
            worker.model = model.map(str::to_string);
            worker.effort = effort.map(str::to_string);
            worker.profile = profile.map(str::to_string);
            card_setup(&worker, &usual)
        };
        assert_eq!(card(None, None, None), None);
        assert_eq!(card(Some("gpt-6-luna"), Some("high"), None), None);
        assert_eq!(
            card(Some("gpt-6-luna"), Some("high"), Some("impl-light")).as_deref(),
            Some("impl-light")
        );
        // A profile stands for the model and effort it sets.
        assert_eq!(
            card(Some("gpt-6.2-sol"), Some("xhigh"), Some("3d-judge")).as_deref(),
            Some("3d-judge")
        );
        assert_eq!(
            card(Some("gpt-6.2-sol"), Some("high"), None).as_deref(),
            Some("sol")
        );
        assert_eq!(
            card(Some("gpt-6.2-sol"), Some("xhigh"), None).as_deref(),
            Some("sol · xhigh")
        );
        assert_eq!(
            card(Some("gpt-6-luna"), Some("low"), None).as_deref(),
            Some("low effort")
        );
        // Nothing is known of a model the session hasn't recorded.
        assert_eq!(card(None, Some("high"), Some("")), None);
        assert_eq!(
            card(Some(""), Some("low"), None).as_deref(),
            Some("low effort")
        );
    }

    #[test]
    fn a_workers_cost_is_what_it_billed_else_the_api_price() {
        let mut worker = worker("r1", WorkerState::Running, Some(0), None);
        assert_eq!(cost_label(&worker), None);
        worker.cost_billed = 0.0004;
        worker.cost_list = 0.003;
        assert_eq!(cost_label(&worker), None, "under half a cent");
        worker.cost_list = 0.12;
        assert_eq!(cost_label(&worker).as_deref(), Some("≈ $0.12"));
        worker.cost_billed = 0.34;
        assert_eq!(cost_label(&worker).as_deref(), Some("$0.34"));
    }

    #[test]
    fn stopping_a_worker_says_it_stops_the_workers_it_started() {
        assert_eq!(stop_tip(false), "Stop this worker (Arko can resume it)");
        assert!(stop_tip(true).starts_with("Stop this worker and its workers"));
    }

    /// A family's cost reads as Arko words it, once it is more than the
    /// worker's own.
    #[test]
    fn a_family_cost_reads_as_arkos_cards_do() {
        let mut worker = worker("r1", WorkerState::Running, Some(0), None);
        assert_eq!(family_cost_label(&worker), None);
        worker.cost_billed = 0.12;
        worker.cost_list = 0.12;
        worker.family_cost_billed = 0.12;
        worker.family_cost_list = 0.12;
        assert_eq!(
            family_cost_label(&worker),
            None,
            "nothing more than its own"
        );
        worker.family_cost_billed = 0.42;
        worker.family_cost_list = 0.42;
        assert_eq!(
            family_cost_label(&worker).as_deref(),
            Some("$0.42 with its workers")
        );
        assert_eq!(
            costs_label(&worker).as_deref(),
            Some("$0.12 · $0.42 with its workers")
        );
        // Calls a plan covered cost nothing billed, and show at API prices.
        worker.family_cost_billed = 0.12;
        worker.family_cost_list = 0.9;
        assert_eq!(
            family_cost_label(&worker).as_deref(),
            Some("≈ $0.90 with its workers")
        );
        // A worker that cost nothing itself still shows what its workers did.
        worker.cost_billed = 0.;
        worker.cost_list = 0.;
        assert_eq!(
            costs_label(&worker).as_deref(),
            Some("≈ $0.90 with its workers")
        );
    }

    fn child(id: &str, parent: &str) -> WorkerSummary {
        let mut child = worker(id, WorkerState::Running, Some(0), None);
        child.parent = Some(parent.into());
        child
    }

    /// The workers of a worker follow it, in the order they were given, and
    /// the families keep the order of their first workers.
    #[test]
    fn workers_stand_under_the_worker_that_started_them() {
        let workers = [
            worker("r1", WorkerState::Running, Some(0), None),
            worker("r2", WorkerState::Running, Some(0), None),
            child("r3", "r1"),
            child("r4", "r1"),
            child("r5", "r3"),
            child("r6", "r2"),
        ];
        let at = |placed: &[Placed]| -> Vec<(usize, usize)> {
            placed
                .iter()
                .map(|placed| (placed.index, placed.level))
                .collect()
        };
        let placed = tree(&workers);
        // r1, r3, r5, r4, r2, r6.
        assert_eq!(
            at(&placed),
            [(0, 0), (2, 1), (4, 2), (3, 1), (1, 0), (5, 1)]
        );
        assert_eq!(
            placed.iter().map(|placed| placed.root).collect::<Vec<_>>(),
            [0, 0, 0, 0, 1, 1]
        );
        // Keep the original order if there are no parents.
        let flat: Vec<WorkerSummary> = (1..=3)
            .map(|n| worker(&format!("r{n}"), WorkerState::Running, Some(0), None))
            .collect();
        assert_eq!(at(&tree(&flat)), [(0, 0), (1, 0), (2, 0)]);
    }

    /// Match Arko's family order even with interleaved families, a parent
    /// listed after a child, a missing parent, or a cycle.
    #[test]
    fn the_list_goes_by_arkos_order_of_a_family() {
        let arrangements: [Vec<WorkerSummary>; 4] = [
            vec![
                worker("r1", WorkerState::Running, Some(0), None),
                worker("r2", WorkerState::Running, Some(0), None),
                child("r3", "r1"),
                child("r4", "r2"),
                child("r5", "r1"),
                child("r6", "r5"),
            ],
            // A worker listed before the worker that started it.
            vec![
                child("r2", "r1"),
                worker("r1", WorkerState::Running, Some(0), None),
            ],
            vec![child("r1", "r9"), child("r2", "r1"), child("r3", "r2")],
            vec![child("r1", "r2"), child("r2", "r1"), child("r3", "r2")],
        ];
        for workers in arrangements {
            let ours: Vec<usize> = tree(&workers).iter().map(|placed| placed.index).collect();
            assert_eq!(ours, arko::remote::family_order(&workers), "{workers:?}");
        }
    }

    /// A worker whose parent isn't listed, one that is its own parent, and
    /// two that are each other's still show, once each.
    #[test]
    fn a_parent_that_is_missing_or_a_loop_loses_no_worker() {
        let workers = [
            child("r1", "r9"),
            child("r2", "r2"),
            child("r3", "r4"),
            child("r4", "r3"),
        ];
        let placed = tree(&workers);
        let mut indexes: Vec<usize> = placed.iter().map(|placed| placed.index).collect();
        indexes.sort();
        assert_eq!(indexes, [0, 1, 2, 3]);
        assert_eq!(placed[0].level, 0);
        assert_eq!(placed[1].level, 0);
    }

    /// Move a parent and its children to "Finished" together. Even older
    /// results stay visible while any family member still belongs in the
    /// list.
    #[test]
    fn a_family_moves_to_finished_together() {
        let now = 10_000_000;
        let long_ago = now - ENDED_SHOWS_FOR_MS - 1;
        let ended = |id: &str, parent: Option<&str>, at: i64| {
            let mut worker = worker(id, WorkerState::Finished, Some(0), Some(at));
            worker.parent = parent.map(str::to_string);
            worker
        };
        let sections = |workers: &[WorkerSummary], seen: bool| {
            family_sections(workers, &tree(workers), now, |_| seen)
        };
        // All ended long ago.
        let family = [
            ended("r1", None, long_ago),
            ended("r2", Some("r1"), long_ago - 1_000),
        ];
        assert_eq!(sections(&family, true), [Section::Finished; 2]);
        // A worker that ended just now keeps its family in sight.
        let family = [
            ended("r1", None, long_ago),
            ended("r2", Some("r1"), now - 1_000),
        ];
        assert_eq!(sections(&family, true), [Section::Current; 2]);
        // So does one still running, and an unseen failure.
        let mut running = [
            ended("r1", None, long_ago),
            worker("r2", WorkerState::Running, Some(0), None),
        ];
        running[1].parent = Some("r1".into());
        assert_eq!(sections(&running, true), [Section::Current; 2]);
        let mut failed = [
            ended("r1", None, long_ago),
            ended("r2", Some("r1"), long_ago),
        ];
        failed[1].state = WorkerState::Failed;
        assert_eq!(sections(&failed, false), [Section::Current; 2]);
        assert_eq!(sections(&failed, true), [Section::Finished; 2]);
        // Another family is its own.
        let two = [ended("r1", None, long_ago), ended("r2", None, now - 1_000)];
        assert_eq!(sections(&two, true), [Section::Finished, Section::Current]);
    }

    #[test]
    fn times_read_short_and_line_up_right_aligned() {
        assert_eq!(elapsed_label(12_400), "12 s");
        assert_eq!(elapsed_label(4 * 60_000 + 59_000), "4 m");
        assert_eq!(elapsed_label(59 * 60_000), "59 m");
        assert_eq!(elapsed_label(3_600_000 + 5 * 60_000), "1 h 05 m");
        assert_eq!(elapsed_label(9 * 3_600_000 + 59 * 60_000), "9 h 59 m");
        assert_eq!(elapsed_label(-5), "0 s");
        assert_eq!(tokens_label(820), "820");
        assert_eq!(tokens_label(8_240), "8.2k");
        assert_eq!(tokens_label(9_990), "9.9k");
        assert_eq!(tokens_label(88_000), "88k");
        assert_eq!(tokens_label(1_020_000), "1.02M");
        assert_eq!(tokens_label(1_000_000), "1M");
        assert_eq!(tokens_label(1_500_000), "1.5M");
    }

    #[test]
    fn the_last_line_is_the_reports_once_finished() {
        let mut done = worker("r1", WorkerState::Finished, Some(0), Some(1));
        done.last = Some("read src/a.rs".into());
        done.report = Some("\nFixed the race in setup.\nMore.".into());
        assert_eq!(
            last_line(&done).as_deref(),
            Some("Fixed the race in setup.")
        );
        let mut running = worker("r2", WorkerState::Running, Some(0), None);
        assert_eq!(last_line(&running), None);
        running.last = Some("$ cargo test".into());
        assert_eq!(last_line(&running).as_deref(), Some("$ cargo test"));
    }

    /// Show the first line of the full error for a failed worker. Arko
    /// shortens `last` in the summary.
    #[test]
    fn the_last_line_of_a_failed_worker_is_its_error() {
        let mut failed = worker("r1", WorkerState::Failed, Some(0), Some(1));
        failed.last = Some("the model failed after 3 tr".into());
        assert_eq!(
            last_line(&failed).as_deref(),
            Some("the model failed after 3 tr")
        );
        failed.error = Some("\nthe model failed after 3 tries\nThe last was a 429.".into());
        assert_eq!(
            last_line(&failed).as_deref(),
            Some("the model failed after 3 tries")
        );
        assert_eq!(
            end_reason(&failed),
            Some("the model failed after 3 tries\nThe last was a 429.")
        );
        // An error left over from a run that went on isn't shown.
        failed.state = WorkerState::Running;
        assert_eq!(end_reason(&failed), None);
    }

    /// Keep the full reason when an error like an expired login stops a
    /// worker. Show the stop on one line.
    #[test]
    fn a_stopped_worker_keeps_its_whole_reason() {
        let mut stopped = worker("r1", WorkerState::Stopped, Some(0), Some(1));
        stopped.last = Some("stopped (Claude Code could not authenticate.\nRun claude".into());
        stopped.error = Some(
            "Claude Code could not authenticate.\nRun claude auth login, then send r1 a message."
                .into(),
        );
        assert_eq!(
            last_line(&stopped).as_deref(),
            Some("stopped (Claude Code could not authenticate.")
        );
        assert_eq!(
            end_reason(&stopped),
            Some(
                "Claude Code could not authenticate.\nRun claude auth login, then send r1 a message."
            )
        );
    }
}
