//! The spinner marks work in progress in replies, the sidebar, and the
//! workers panel. The indicators for replies, sessions, and workers use
//! the kit's spoke spinner and turn in sync. The animation eases in and
//! out once per turn.

use std::time::Duration;

use gpui_kit::component::spinner::Spinner;
use gpui_kit::ease_in_out;

/// How long one turn takes.
pub const TURN: Duration = Duration::from_millis(1200);

/// Returns a spinner for work in progress. The caller sets its size and
/// color.
pub fn spinner() -> Spinner {
    Spinner::new().ease(ease_in_out).duration(TURN)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The eight spokes look alike, so a step over 22.5 degrees per frame
    /// looks like backward motion. Keep even the fastest step below that
    /// limit at 30 frames per second, the likely lower bound for a
    /// display or throttled window. Slower easing or a longer turn
    /// passes. Faster motion fails.
    #[test]
    fn the_fastest_step_of_a_turn_does_not_look_backwards() {
        let frames = (TURN.as_secs_f32() * 30.).round() as usize;
        let angle = |frame: usize| ease_in_out(frame as f32 / frames as f32) * 360.;
        let widest = (1..=frames)
            .map(|frame| angle(frame) - angle(frame - 1))
            .fold(0., f32::max);
        assert!(widest < 22.5, "{widest} degrees in one frame at 30 fps");
    }
}
