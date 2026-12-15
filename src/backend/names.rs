//! Reads and updates the session naming methods in Settings. Studio and the
//! terminal app share the list of ways to ask a model for a name and the
//! order to try them. Arko stores the list in its folder.

use std::path::Path;

use gpui_kit::App;

pub use arko::session_names::Way;

/// The current naming settings for new sessions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionNames {
    /// Enabled methods in the order Arko tries them. An empty list means
    /// Arko uses the first words of the first message.
    pub ways: Vec<Way>,
    /// Any unmet requirements for each method.
    pub missing: Vec<(Way, Option<String>)>,
}

impl SessionNames {
    /// Reads the naming settings from Arko's folder `root` and checks each
    /// method's requirements. Call this off the UI thread because it runs
    /// `claude`.
    pub fn read(root: &Path) -> Self {
        Self {
            ways: arko::session_names::load(root),
            missing: arko::session_names::missing(root),
        }
    }

    /// Returns Arko's explanation of any unmet requirements for `way`.
    pub fn lacks(&self, way: Way) -> Option<&str> {
        self.missing
            .iter()
            .find(|(missing, _)| *missing == way)
            .and_then(|(_, reason)| reason.as_deref())
    }
}

/// Saves `ways` through the backend off the UI thread. The new write
/// replaces any queued write and runs after any write in progress.
/// [`super::save_state`]`::<Vec<Way>>` reports the save status.
pub fn write_names(ways: Vec<Way>, cx: &mut App) {
    super::write_latest(
        ways,
        |backend, ways| backend.set_session_names(&ways),
        |_| {},
        cx,
    );
}
