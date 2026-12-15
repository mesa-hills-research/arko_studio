//! Each entry in the command table defines a name, group, action, and key
//! chords. The key bindings, command palette, and keyboard shortcuts sheet
//! all use this table to stay in sync. Menus dispatch the same actions. A
//! test checks that every menu action appears in the table.

use std::rc::Rc;

use gpui_kit::*;

use crate::composer::EditLastMessage;
use crate::menus::*;
use crate::settings_page::CloseSettings;
use crate::sidebar::{
    CancelRename, ClearFilter, Collapse, Expand, FocusList, OpenSelected, SelectFirst, SelectLast,
    SelectNext, SelectPrevious,
};
use crate::sidebar::{FILTER_CONTEXT, LIST_CONTEXT, RENAME_CONTEXT};
use crate::{approvals, notifications_panel, workers_panel};

/// The sections of the shortcuts sheet and the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    General,
    Sessions,
    Composer,
    Approvals,
    Transcript,
    Workers,
    Notifications,
    View,
}

impl Group {
    pub const ALL: [Group; 8] = [
        Group::General,
        Group::Sessions,
        Group::Composer,
        Group::Approvals,
        Group::Transcript,
        Group::Workers,
        Group::Notifications,
        Group::View,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::General => "General",
            Group::Sessions => "Sessions",
            Group::Composer => "Message box",
            Group::Approvals => "Approvals",
            Group::Transcript => "Transcript",
            Group::Workers => "Workers",
            Group::Notifications => "Notifications",
            Group::View => "View",
        }
    }
}

/// Makes a key binding of a chord and a key context for a command's action.
type Bind = Rc<dyn Fn(&str, Option<&str>) -> KeyBinding>;

/// One command.
pub struct Command {
    pub name: &'static str,
    pub group: Group,
    pub action: Box<dyn Action>,
    /// Key chords in GPUI notation. `secondary` means Cmd on macOS and
    /// Ctrl elsewhere.
    pub keys: Vec<&'static str>,
    /// The context in which the chords work. `None` applies to the whole
    /// window.
    pub context: Option<&'static str>,
    /// Whether to list the command in the palette. Keys used only to
    /// navigate a list are omitted.
    pub in_palette: bool,
    bind: Bind,
}

impl Command {
    fn new<A: Action + Clone>(group: Group, name: &'static str, action: A) -> Self {
        let bound = action.clone();
        Self {
            name,
            group,
            action: Box::new(action),
            keys: Vec::new(),
            context: None,
            in_palette: true,
            bind: Rc::new(move |key, context| KeyBinding::new(key, bound.clone(), context)),
        }
    }

    fn keys(mut self, keys: &[&'static str]) -> Self {
        self.keys.extend_from_slice(keys);
        self
    }

    fn context(mut self, context: &'static str) -> Self {
        self.context = Some(context);
        self
    }

    /// Leaves it out of the command palette.
    fn not_in_palette(mut self) -> Self {
        self.in_palette = false;
        self
    }

    /// Builds key bindings for this command. For shifted symbols, the
    /// binding for the keystroke the platform sends goes between two
    /// copies of the written chord (see [`delivered_form`]). GPUI Kit
    /// shows the last binding on keycaps and menus. The macOS menu bar
    /// shows the first. Both display the written form, for example
    /// `Ctrl+Shift+\`.
    pub fn key_bindings(&self) -> Vec<KeyBinding> {
        self.keys
            .iter()
            .flat_map(|key| {
                let written = (*key).to_string();
                match delivered_form(key) {
                    Some(delivered) => vec![written.clone(), delivered, written],
                    None => vec![written],
                }
            })
            .map(|key| (self.bind)(&key, self.context))
            .collect()
    }

    /// Returns the command's chords as keystrokes for keycaps.
    pub fn keystrokes(&self) -> Vec<Keystroke> {
        self.keys
            .iter()
            .filter_map(|key| Keystroke::parse(key).ok())
            .collect()
    }
}

/// The key context of the whole window (the kit's root). Every other
/// context is deeper, so its bindings of the same keys come first.
const WINDOW_CONTEXT: &str = "Root";

/// The keys that carry two symbols on a US keyboard, with the one Shift makes.
const SHIFTED_SYMBOLS: [(&str, &str); 21] = [
    ("`", "~"),
    ("1", "!"),
    ("2", "@"),
    ("3", "#"),
    ("4", "$"),
    ("5", "%"),
    ("6", "^"),
    ("7", "&"),
    ("8", "*"),
    ("9", "("),
    ("0", ")"),
    ("-", "_"),
    ("=", "+"),
    ("[", "{"),
    ("]", "}"),
    ("\\", "|"),
    (";", ":"),
    ("'", "\""),
    (",", "<"),
    (".", ">"),
    ("/", "?"),
];

/// Returns the keystroke platforms send for Shift plus a key in
/// [`SHIFTED_SYMBOLS`]. Other chords return `None`. Platforms report the
/// symbol without Shift. For example, `Ctrl+Shift+\` arrives as `ctrl-|`,
/// so `ctrl-shift-\` alone won't match.
pub fn delivered_form(chord: &str) -> Option<String> {
    let mut stroke = Keystroke::parse(chord).ok()?;
    if !stroke.modifiers.shift {
        return None;
    }
    let (_, symbol) = SHIFTED_SYMBOLS.iter().find(|(key, _)| *key == stroke.key)?;
    stroke.modifiers.shift = false;
    stroke.key = (*symbol).to_string();
    Some(stroke.unparse())
}

/// Lists the app's commands on this platform in the order shown on the
/// shortcuts sheet.
pub fn commands() -> Vec<Command> {
    use Group::*;
    let mac = cfg!(target_os = "macos");
    let quit = if cfg!(target_os = "windows") {
        "Exit"
    } else {
        "Quit"
    };
    let mut commands = vec![
        Command::new(General, "Command palette…", CommandPalette)
            .keys(&["secondary-k", "secondary-shift-p"])
            .not_in_palette(),
        Command::new(General, "Keyboard shortcuts", KeyboardShortcuts).keys(&["secondary-/"]),
        Command::new(General, "Settings…", OpenSettings).keys(&["secondary-,"]),
        Command::new(General, "Models & accounts…", OpenAccounts),
        Command::new(General, "Close settings", CloseSettings)
            .keys(&["escape"])
            .context(crate::settings_page::CONTEXT)
            .not_in_palette(),
        Command::new(General, "New window", NewWindow).keys(&["secondary-shift-n"]),
        Command::new(General, "Find…", Find).keys(&["secondary-f"]),
        // F3 opens Find even when the composer's Emacs or Vim keymap uses
        // Ctrl+F.
        Command::new(General, "Find next", FindNext).keys(if mac {
            &["cmd-g", "f3"]
        } else {
            &["f3"]
        }),
        Command::new(General, "Find previous", FindPrevious).keys(if mac {
            &["cmd-shift-g", "shift-f3"]
        } else {
            &["shift-f3"]
        }),
        Command::new(General, "Close window", CloseWindow).keys(if mac { &["cmd-w"] } else { &[] }),
        Command::new(General, "Minimize", Minimize).keys(if mac { &["cmd-m"] } else { &[] }),
        Command::new(General, if mac { "Zoom" } else { "Maximize" }, Zoom),
        Command::new(General, "Open Arko’s folder", OpenDataFolder),
        Command::new(General, "Open logs folder", OpenLogsFolder),
        Command::new(General, "About Arko Studio", About),
        Command::new(General, quit, Quit).keys(&["secondary-q"]),
        Command::new(Sessions, "New session", NewSession).keys(&["secondary-n"]),
        Command::new(Sessions, "Go to session…", FocusSessionFilter).keys(&["secondary-p"]),
        Command::new(Sessions, "Session info…", SessionInfo),
        Command::new(Sessions, "Rename session…", RenameSession),
        Command::new(Sessions, "Rename session…", RenameSession)
            .keys(&["f2"])
            .context(LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "Branch from here", BranchSession),
        Command::new(Sessions, "Hand over now", HandOverNow),
        Command::new(Sessions, "Refresh cache", RefreshCache),
        Command::new(Sessions, "Share web page", ShareWebPage),
        Command::new(Sessions, "Stop sharing web page", StopSharingWebPage),
        Command::new(Sessions, "Export as Markdown…", ExportMarkdown),
        Command::new(Sessions, "Close session", CloseSession),
        Command::new(Sessions, "Delete session…", DeleteSession),
        Command::new(Sessions, "Delete session…", DeleteSession)
            .keys(&["delete", "backspace"])
            .context(LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "Previous in the list", SelectPrevious)
            .keys(&["up"])
            .context(LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "Next in the list", SelectNext)
            .keys(&["down"])
            .context(LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "First in the list", SelectFirst)
            .keys(&["home"])
            .context(LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "Last in the list", SelectLast)
            .keys(&["end"])
            .context(LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "Close group or conversations", Collapse)
            .keys(&["left"])
            .context(LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "Open group or conversations", Expand)
            .keys(&["right"])
            .context(LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "Open session", OpenSelected)
            .keys(&["enter"])
            .context(LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "From the filter to the list", FocusList)
            .keys(&["down"])
            .context(FILTER_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "Clear the filter", ClearFilter)
            .keys(&["escape"])
            .context(FILTER_CONTEXT)
            .not_in_palette(),
        Command::new(Sessions, "Cancel renaming", CancelRename)
            .keys(&["escape"])
            .context(RENAME_CONTEXT)
            .not_in_palette(),
        // All Linux and Windows keymaps leave this shortcut free. On macOS
        // the default keymap moves to the start of the line, so the
        // composer handles it when empty.
        Command::new(Composer, "Edit the last message", EditLastMessage)
            .keys(&["alt-up"])
            .context(crate::composer::CONTEXT)
            .not_in_palette(),
        // Option+Q on macOS. Free in every keymap, and in the terminal.
        Command::new(
            Composer,
            "Answer questions",
            crate::questions::AnswerQuestions,
        )
        .keys(&["alt-q"]),
        Command::new(Composer, "Answer in chat", crate::questions::AnswerInChat)
            .keys(&["escape"])
            .context(crate::questions::PANEL_CONTEXT)
            .not_in_palette(),
        Command::new(Composer, "Expand the message box", ExpandComposer)
            .keys(&["secondary-shift-e"]),
        Command::new(Composer, "Stop", StopTurn).keys(&["secondary-."]),
        // Esc stops a turn from the composer too (it handles that key itself).
        Command::new(Composer, "Move to background", MoveToBackground).keys(&["ctrl-b"]),
        // They work while the message box has the keyboard, since its words
        // go with the answer. No keymap of the box takes them.
        Command::new(Approvals, "Approve selected", approvals::ApproveSelected)
            .keys(&["secondary-shift-a"]),
        Command::new(Approvals, "Reject all", approvals::RejectAll).keys(&["secondary-shift-r"]),
        // Option+A on macOS, beside Alt+Q.
        Command::new(Approvals, "Focus approvals", approvals::FocusApprovals).keys(&["alt-a"]),
        Command::new(Approvals, "Approve selected", approvals::Confirm)
            .keys(&["enter"])
            .context(approvals::CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Previous request", approvals::SelectPrevious)
            .keys(&["up"])
            .context(approvals::CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Next request", approvals::SelectNext)
            .keys(&["down"])
            .context(approvals::CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Select or deselect", approvals::ToggleSelected)
            .keys(&["space"])
            .context(approvals::CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Select all or none", approvals::SelectAll)
            .keys(&["a"])
            .context(approvals::CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Open details", approvals::OpenDetails)
            .keys(&["right"])
            .context(approvals::CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Include message", approvals::ToggleMessage)
            .keys(&["m"])
            .context(approvals::CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Close details", approvals::CloseDetails)
            .keys(&["escape"])
            .context(approvals::CONTEXT)
            .not_in_palette(),
        // A box of text in the details, once Tab reaches it.
        Command::new(Approvals, "Scroll up", approvals::ScrollUp)
            .keys(&["up"])
            .context(approvals::BOX_CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Scroll down", approvals::ScrollDown)
            .keys(&["down"])
            .context(approvals::BOX_CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Scroll up a page", approvals::ScrollPageUp)
            .keys(&["pageup"])
            .context(approvals::BOX_CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Scroll down a page", approvals::ScrollPageDown)
            .keys(&["pagedown"])
            .context(approvals::BOX_CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Scroll to the start", approvals::ScrollToStart)
            .keys(&["home"])
            .context(approvals::BOX_CONTEXT)
            .not_in_palette(),
        Command::new(Approvals, "Scroll to the end", approvals::ScrollToEnd)
            .keys(&["end"])
            .context(approvals::BOX_CONTEXT)
            .not_in_palette(),
        Command::new(Transcript, "Full transcript", ViewFull),
        Command::new(Transcript, "Quiet transcript", ViewQuiet),
        Command::new(Transcript, "Messages only", ViewMessages),
        Command::new(Transcript, "Show Markdown source", ToggleMarkdownSource),
        Command::new(Transcript, "Next transcript view", CycleView).keys(&["secondary-shift-o"]),
        Command::new(Transcript, "Copy", gpui_kit::component::input::Copy)
            .keys(&["secondary-c"])
            .context(crate::transcript::CONTEXT)
            .not_in_palette(),
        Command::new(
            Transcript,
            "Scroll up a page",
            crate::transcript::ScrollPageUp,
        )
        .keys(&["pageup"])
        .context(crate::transcript::CONTEXT)
        .not_in_palette(),
        Command::new(
            Transcript,
            "Scroll down a page",
            crate::transcript::ScrollPageDown,
        )
        .keys(&["pagedown"])
        .context(crate::transcript::CONTEXT)
        .not_in_palette(),
        Command::new(
            Transcript,
            "Scroll to the start",
            crate::transcript::ScrollToStart,
        )
        .keys(&["home", "secondary-home"])
        .context(crate::transcript::CONTEXT)
        .not_in_palette(),
        Command::new(
            Transcript,
            "Jump to latest",
            crate::transcript::ScrollToLatest,
        )
        .keys(&["end", "secondary-end"])
        .context(crate::transcript::CONTEXT)
        .not_in_palette(),
        Command::new(
            Transcript,
            "Focus transcript",
            crate::transcript::FocusTranscript,
        )
        .keys(&["f6"]),
        Command::new(
            Transcript,
            "Previous row",
            crate::transcript::SelectPrevious,
        )
        .keys(&["up"])
        .context(crate::transcript::CONTEXT)
        .not_in_palette(),
        Command::new(Transcript, "Next row", crate::transcript::SelectNext)
            .keys(&["down"])
            .context(crate::transcript::CONTEXT)
            .not_in_palette(),
        Command::new(
            Transcript,
            "Open or close row",
            crate::transcript::ToggleRow,
        )
        .keys(&["enter"])
        .context(crate::transcript::CONTEXT)
        .not_in_palette(),
        Command::new(
            Transcript,
            "Back to the message box",
            crate::transcript::Leave,
        )
        .keys(&["escape"])
        .context(crate::transcript::CONTEXT)
        .not_in_palette(),
        // The workers panel's list, and a worker's view in it.
        Command::new(Workers, "Previous worker", workers_panel::SelectPrevious)
            .keys(&["up"])
            .context(workers_panel::LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Workers, "Next worker", workers_panel::SelectNext)
            .keys(&["down"])
            .context(workers_panel::LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Workers, "First worker", workers_panel::SelectFirst)
            .keys(&["home"])
            .context(workers_panel::LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Workers, "Last worker", workers_panel::SelectLast)
            .keys(&["end"])
            .context(workers_panel::LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Workers, "Next worker, then on", workers_panel::TabNext)
            .keys(&["tab"])
            .context(workers_panel::LIST_CONTEXT)
            .not_in_palette(),
        Command::new(
            Workers,
            "Previous worker, then back",
            workers_panel::TabPrevious,
        )
        .keys(&["shift-tab"])
        .context(workers_panel::LIST_CONTEXT)
        .not_in_palette(),
        Command::new(Workers, "Open worker", workers_panel::OpenSelected)
            .keys(&["enter"])
            .context(workers_panel::LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Workers, "Back to the message box", workers_panel::Back)
            .keys(&["escape"])
            .context(workers_panel::LIST_CONTEXT)
            .not_in_palette(),
        Command::new(Workers, "All workers", workers_panel::Back)
            .keys(&["escape"])
            .context(workers_panel::WORKER_CONTEXT)
            .not_in_palette(),
        // Text fields keep these keys for indentation. The Vim keymap also
        // uses Ctrl+[ for Esc.
        Command::new(Workers, "Back", workers_panel::GoBack)
            .keys(&["secondary-["])
            .context(WINDOW_CONTEXT)
            .not_in_palette(),
        Command::new(Workers, "Forward", workers_panel::GoForward)
            .keys(&["secondary-]"])
            .context(WINDOW_CONTEXT)
            .not_in_palette(),
        // The notifications panel's list, and what works on all of them.
        Command::new(Notifications, "Toggle notifications", ToggleNotifications)
            .keys(&["secondary-shift-m"]),
        Command::new(
            Notifications,
            "Mark all notifications read",
            MarkNotificationsRead,
        ),
        Command::new(Notifications, "Clear notifications", ClearNotifications),
        Command::new(
            Notifications,
            "Previous notification",
            notifications_panel::SelectPrevious,
        )
        .keys(&["up"])
        .context(notifications_panel::LIST_CONTEXT)
        .not_in_palette(),
        Command::new(
            Notifications,
            "Next notification",
            notifications_panel::SelectNext,
        )
        .keys(&["down"])
        .context(notifications_panel::LIST_CONTEXT)
        .not_in_palette(),
        Command::new(
            Notifications,
            "First notification",
            notifications_panel::SelectFirst,
        )
        .keys(&["home"])
        .context(notifications_panel::LIST_CONTEXT)
        .not_in_palette(),
        Command::new(
            Notifications,
            "Last notification",
            notifications_panel::SelectLast,
        )
        .keys(&["end"])
        .context(notifications_panel::LIST_CONTEXT)
        .not_in_palette(),
        Command::new(
            Notifications,
            "Open notification",
            notifications_panel::OpenSelected,
        )
        .keys(&["enter"])
        .context(notifications_panel::LIST_CONTEXT)
        .not_in_palette(),
        Command::new(
            Notifications,
            "Back to the message box",
            notifications_panel::Back,
        )
        .keys(&["escape"])
        .context(notifications_panel::LIST_CONTEXT)
        .not_in_palette(),
        Command::new(View, "Toggle sidebar", ToggleSidebar).keys(&["secondary-\\"]),
        Command::new(View, "Toggle workers panel", ToggleWorkersPanel)
            .keys(&["secondary-shift-\\"]),
        Command::new(View, "Zoom in", ZoomIn).keys(&["secondary-=", "secondary-+"]),
        Command::new(View, "Zoom out", ZoomOut).keys(&["secondary--"]),
        Command::new(View, "Actual size", ResetZoom).keys(&["secondary-0"]),
    ];
    if mac {
        commands.extend([
            Command::new(General, "Hide Arko Studio", Hide).keys(&["cmd-h"]),
            Command::new(General, "Hide others", HideOthers).keys(&["alt-cmd-h"]),
            Command::new(General, "Show all", ShowAll),
        ]);
    }
    commands
}

/// Returns key bindings for every chord in the command table.
pub fn key_bindings() -> Vec<KeyBinding> {
    commands().iter().flat_map(Command::key_bindings).collect()
}

#[cfg(test)]
mod tests {
    use super::{Group, SHIFTED_SYMBOLS, commands, delivered_form};
    use crate::menus::{MenuStateKey, menus};
    use gpui_kit::{Keystroke, MenuItem};

    #[test]
    fn a_chord_with_shift_on_a_symbol_key_is_delivered_as_the_symbol() {
        let secondary = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        let cases = [
            ("secondary-shift-\\", format!("{secondary}-|")),
            ("secondary-shift-=", format!("{secondary}-+")),
            ("secondary-shift--", format!("{secondary}-_")),
            ("secondary-shift-/", format!("{secondary}-?")),
            ("secondary-shift-1", format!("{secondary}-!")),
            ("alt-shift-[", "alt-{".to_string()),
            ("shift-,", "<".to_string()),
        ];
        for (chord, delivered) in cases {
            assert_eq!(delivered_form(chord), Some(delivered), "{chord}");
        }
        // Letters and named keys keep Shift. Shortcuts without Shift
        // arrive as written.
        for chord in [
            "secondary-shift-p",
            "shift-tab",
            "shift-f3",
            "secondary-shift-enter",
            "secondary-\\",
            "secondary-+",
            "secondary-=",
            "secondary--",
        ] {
            assert_eq!(delivered_form(chord), None, "{chord}");
        }
        assert_eq!(delivered_form("shift"), None);
    }

    #[test]
    fn every_shifted_symbol_of_the_table_is_a_single_key_that_parses() {
        for (key, symbol) in SHIFTED_SYMBOLS {
            let stroke = Keystroke::parse(&format!("shift-{key}")).unwrap();
            assert_eq!(stroke.key, key);
            assert!(stroke.modifiers.shift);
            let delivered = delivered_form(&format!("ctrl-shift-{key}")).unwrap();
            let stroke = Keystroke::parse(&delivered).unwrap();
            assert_eq!(stroke.key, symbol);
            assert!(!stroke.modifiers.shift && stroke.modifiers.control);
        }
    }

    /// Bind each shortcut that uses Shift on a symbol key both as written
    /// and as the platform delivers it. The menu and palette display the
    /// first and last bindings, so put the written form at both ends.
    #[test]
    fn a_shifted_symbol_chord_is_bound_as_delivered_and_as_it_reads() {
        let mut checked = 0;
        for command in commands() {
            let strokes: Vec<Keystroke> = command
                .key_bindings()
                .iter()
                .map(|binding| binding.keystrokes()[0].inner().clone())
                .collect();
            let mut expected = Vec::new();
            for chord in &command.keys {
                let written = Keystroke::parse(chord).unwrap();
                if let Some(delivered) = delivered_form(chord) {
                    expected.push(written.clone());
                    expected.push(Keystroke::parse(&delivered).unwrap());
                    checked += 1;
                }
                expected.push(written);
            }
            assert_eq!(strokes, expected, "{}", command.name);
        }
        assert!(checked > 0);
    }

    /// No two commands take the same chord in the same key context, so a
    /// chord does one thing wherever the keyboard is.
    #[test]
    fn no_chord_means_two_things_in_one_context() {
        let mut seen: Vec<(String, Option<&str>, &str)> = Vec::new();
        for command in commands() {
            for chord in &command.keys {
                let stroke = Keystroke::parse(chord).unwrap().unparse();
                if let Some((_, _, other)) = seen
                    .iter()
                    .find(|(seen, context, _)| *seen == stroke && *context == command.context)
                {
                    // The same command listed twice (a menu's and a
                    // list's, say) is one command.
                    assert_eq!(*other, command.name, "{chord} in {:?}", command.context);
                }
                seen.push((stroke, command.context, command.name));
            }
        }
    }

    #[test]
    fn every_menu_action_is_a_command() {
        let names: Vec<&str> = commands()
            .iter()
            .map(|command| command.action.name())
            .collect();
        for menu in menus(MenuStateKey::default()) {
            for item in &menu.items {
                if let MenuItem::Action {
                    name,
                    action,
                    os_action: None,
                    ..
                } = item
                {
                    assert!(
                        names.contains(&action.name()),
                        "{name} ({}) isn't in the command table",
                        action.name()
                    );
                }
            }
        }
    }

    #[test]
    fn every_chord_parses_and_every_group_has_commands() {
        for command in commands() {
            assert_eq!(
                command.keystrokes().len(),
                command.keys.len(),
                "{}: {:?}",
                command.name,
                command.keys
            );
        }
        for group in Group::ALL {
            assert!(commands().iter().any(|command| command.group == group));
        }
    }
}
