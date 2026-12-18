//! Studio draws its own segmented control because GPUI Kit's tabs can't
//! provide the required roles and keys. These styles match the kit's
//! private segmented tab rules. Use the kit's helpers if they become
//! public.

use gpui_kit::component::{
    ActiveTheme as _, ControlStyle, StyledExt as _, Theme, concentric_radius, contrast_ratio,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// The least contrast of the chosen segment's fill with the track, on a dark
/// theme. On a light theme the fill is the window background.
const SEGMENT_FILL_MIN_CONTRAST: f32 = 1.15;
/// The least contrast of the chosen segment's outline with its fill and with
/// the track, on a dark theme.
const SEGMENT_OUTLINE_MIN_CONTRAST: f32 = 1.4;
/// Minimum outline contrast on light themes. Only the outline
/// distinguishes the selected segment.
const SEGMENT_OUTLINE_LIGHT_MIN_CONTRAST: f32 = 2.;
/// The least contrast of the track's outline with the window, on a light
/// theme.
const TRACK_OUTLINE_LIGHT_MIN_CONTRAST: f32 = 1.4;
/// Minimum track outline contrast on dark themes. A faint line is harder
/// to see against a dark window.
const TRACK_OUTLINE_DARK_MIN_CONTRAST: f32 = 1.6;
/// The most contrast of the track's outline with the window.
const TRACK_OUTLINE_MAX_CONTRAST: f32 = 2.;

/// Returns the opaque track color. Uses the window background unless the
/// theme sets `tab_bar.segmented.background`.
fn track(theme: &Theme) -> Hsla {
    theme.background.blend(theme.tab_bar_segmented)
}

/// Returns the selected segment's fill and outline.
///
/// On light themes the window background gives the darkest label. The
/// outline marks the selection. It uses the foreground color at 30%
/// opacity or more if needed for 2:1 contrast against both fill and
/// track.
///
/// On dark themes the fill uses `secondary`. If the contrast with the
/// track is too low, the fill uses the foreground color starting at 10%
/// opacity and increases it as needed. The outline starts at 25%
/// foreground opacity and increases as needed for 1.4:1 contrast against
/// both fill and track.
fn selection(theme: &Theme) -> (Hsla, Hsla) {
    let track = track(theme);
    let dark = theme.is_dark();
    let fill = if dark {
        let fill = track.blend(theme.secondary);
        if contrast_ratio(fill, track) < SEGMENT_FILL_MIN_CONTRAST {
            let mut alpha: f32 = 0.1;
            let tint = |alpha: f32| track.blend(theme.foreground.opacity(alpha));
            while alpha < 1. && contrast_ratio(tint(alpha), track) < SEGMENT_FILL_MIN_CONTRAST {
                alpha = (alpha + 0.01).min(1.);
            }
            tint(alpha)
        } else {
            fill
        }
    } else {
        theme.background
    };
    let least = if dark {
        SEGMENT_OUTLINE_MIN_CONTRAST
    } else {
        SEGMENT_OUTLINE_LIGHT_MIN_CONTRAST
    };
    let mut alpha: f32 = if dark { 0.25 } else { 0.3 };
    let faint = |alpha: f32| {
        let line = fill.blend(theme.foreground.opacity(alpha));
        contrast_ratio(line, fill).min(contrast_ratio(line, track)) < least
    };
    while alpha < 1. && faint(alpha) {
        alpha = (alpha + 0.05).min(1.);
    }
    (fill, theme.foreground.opacity(alpha))
}

/// The least contrast of the track's outline with the window.
fn track_outline_least(theme: &Theme) -> f32 {
    if theme.is_dark() {
        TRACK_OUTLINE_DARK_MIN_CONTRAST
    } else {
        TRACK_OUTLINE_LIGHT_MIN_CONTRAST
    }
}

/// The track's 1 px outline, in the theme's border color. A strong border is
/// faded toward the window, so no theme frames the control heavily. A faint
/// one gives way to the foreground at the least opacity that shows clearly,
/// 1.4:1 from the window on a light theme and 1.6:1 on a dark one.
fn track_outline(theme: &Theme) -> Hsla {
    let track = track(theme);
    let least = track_outline_least(theme);
    let edge = |color: Hsla| contrast_ratio(track.blend(color), theme.background);
    if edge(theme.border) < least {
        let mut alpha: f32 = 0.15;
        while alpha < 1. && edge(theme.foreground.opacity(alpha)) < least {
            alpha = (alpha + 0.01).min(1.);
        }
        return theme.foreground.opacity(alpha);
    }
    let mut alpha: f32 = 1.;
    while alpha > 0. && edge(theme.border.opacity(alpha)) > TRACK_OUTLINE_MAX_CONTRAST {
        alpha = (alpha - 0.05).max(0.);
    }
    theme.border.opacity(alpha)
}

/// The gap on all sides between the track's outer edge and each segment.
/// Matches the kit's default segmented tabs.
pub(crate) const SEGMENT_INSET: Pixels = px(4.);

/// Styles the outlined track around the segments. It is 32 px tall like
/// the kit's default segmented tabs.
pub(crate) fn track_style<E: Styled + FluentBuilder>(track: E, cx: &App) -> E {
    let theme = cx.theme();
    if theme.control_style() == ControlStyle::Connected {
        return track.gap_0().rounded(theme.radius_lg);
    }
    // The padding and the 1 px border make up the inset.
    track
        .p(SEGMENT_INSET - px(1.))
        .gap(px(2.))
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(track_outline(theme))
        .bg(theme.tokens.tab_bar_segmented)
        .when_some(theme.control_depth(), |track, depth| depth.well(track))
}

/// Fills and outlines a `chosen` segment. A disabled selection keeps the
/// fill and has a fainter outline. Other segments use muted text that
/// brightens on hover unless `disabled`.
pub(crate) fn segment_style<E: Styled + StatefulInteractiveElement + FluentBuilder>(
    segment: E,
    end: bool,
    chosen: bool,
    disabled: bool,
    cx: &App,
) -> E {
    let theme = cx.theme();
    let (fill, outline) = selection(theme);
    let foreground = theme.foreground;
    segment
        .h(px(24.))
        .px_3()
        // Exactly concentric with the track's corners, so it takes no minimum.
        .rounded(concentric_radius(theme.radius_lg, SEGMENT_INSET))
        .border_1()
        .border_color(theme.transparent)
        .text_sm()
        .text_color(if disabled {
            theme.muted_foreground.opacity(0.65)
        } else if chosen {
            foreground
        } else {
            theme.muted_foreground
        })
        .when(chosen, |this| {
            this.font_medium().bg(fill).border_color(if disabled {
                outline.opacity(0.5)
            } else {
                outline
            })
        })
        .when(theme.control_style() == ControlStyle::Connected, |this| {
            this.h(px(24.) + SEGMENT_INSET * 2.)
                .px_4()
                .rounded_none()
                .when(end, |this| this.rounded_r(theme.radius_lg).border_l(px(0.)))
                .when(!end, |this| this.rounded_l(theme.radius_lg))
                .border_color(theme.input)
                .bg(if chosen {
                    theme.tokens.button_active
                } else {
                    theme.tokens.button
                })
        })
        .when_some(
            theme.control_depth().filter(|_| !disabled),
            |this, depth| {
                this.when(
                    chosen && theme.control_style() != ControlStyle::Connected,
                    |this| depth.raised(this.bg(theme.tokens.button)),
                )
                .active(|style| depth.pressed(style.bg(theme.tokens.button_active)))
            },
        )
        // Every segment keeps a hover style, an empty one when chosen or
        // disabled, because GPUI keeps an element's hover state current only
        // while it has one. A segment chosen under the pointer would otherwise
        // keep the hover color once the other was chosen.
        .hover(move |style| {
            if chosen || disabled {
                style
            } else if theme.control_style() == ControlStyle::Connected {
                style.bg(theme.tokens.button_hover).text_color(foreground)
            } else {
                style.text_color(foreground)
            }
        })
}

/// Sizes a segment label to its medium-weight width. The chosen label
/// uses medium weight. A hidden copy in that weight reserves the same
/// width for each label so changing the selection doesn't move other
/// segments.
pub(crate) fn segment_label(label: impl Into<SharedString>) -> Div {
    let label = label.into();
    v_flex()
        .items_center()
        .child(label.clone())
        .child(div().h_0().overflow_hidden().font_medium().child(label))
}

#[cfg(test)]
mod tests {
    use super::{
        SEGMENT_FILL_MIN_CONTRAST, SEGMENT_OUTLINE_LIGHT_MIN_CONTRAST,
        SEGMENT_OUTLINE_MIN_CONTRAST, TRACK_OUTLINE_DARK_MIN_CONTRAST,
        TRACK_OUTLINE_LIGHT_MIN_CONTRAST, TRACK_OUTLINE_MAX_CONTRAST, contrast_ratio, selection,
        track, track_outline,
    };
    use gpui_kit::component::Theme;
    use std::rc::Rc;

    /// Check contrast in every bundled theme. Keep the track outline
    /// visible but light and make the selected outline stand out. The
    /// fill should also stand out on dark themes. Both labels must remain
    /// legible.
    #[test]
    fn segments_keep_their_contrast_in_every_bundled_theme() {
        let configs = crate::appearance::parse_bundled();
        assert!(configs.len() >= 71, "{} themes read", configs.len());
        let mut failures = Vec::new();
        for config in configs {
            let name = config.name.clone();
            let mut theme = Theme::default();
            theme.apply_config(&Rc::new(config));
            let track = track(&theme);
            let (fill, outline) = selection(&theme);
            let edge = track.blend(track_outline(&theme));
            let line = fill.blend(outline);
            let dark = theme.is_dark();
            let outline_least = if dark {
                SEGMENT_OUTLINE_MIN_CONTRAST
            } else {
                SEGMENT_OUTLINE_LIGHT_MIN_CONTRAST
            };
            let checks = [
                (
                    "track outline",
                    contrast_ratio(edge, theme.background),
                    if dark {
                        TRACK_OUTLINE_DARK_MIN_CONTRAST
                    } else {
                        TRACK_OUTLINE_LIGHT_MIN_CONTRAST
                    },
                    TRACK_OUTLINE_MAX_CONTRAST,
                ),
                (
                    "fill",
                    // In a light theme the outline separates the fill from the
                    // matching window color.
                    if dark {
                        contrast_ratio(fill, track)
                    } else {
                        contrast_ratio(fill, theme.background)
                    },
                    if dark { SEGMENT_FILL_MIN_CONTRAST } else { 1. },
                    if dark { 21. } else { 1. },
                ),
                (
                    "outline on fill",
                    contrast_ratio(line, fill),
                    outline_least,
                    21.,
                ),
                (
                    "outline on track",
                    contrast_ratio(line, track),
                    outline_least,
                    21.,
                ),
                (
                    "chosen label",
                    contrast_ratio(fill.blend(theme.foreground), fill),
                    4.5,
                    21.,
                ),
                (
                    "other labels",
                    contrast_ratio(track.blend(theme.muted_foreground), track),
                    4.5,
                    21.,
                ),
            ];
            for (what, ratio, least, most) in checks {
                if !(least..=most).contains(&ratio) {
                    failures.push(format!("{name}: {what} {ratio:.2}"));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
