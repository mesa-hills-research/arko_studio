//! Find scrolls to the line containing the current match once the text has
//! been laid out.

use std::{cell::Cell, rc::Rc};

use gpui_kit::base::SelectableText;
use gpui_kit::*;

use super::Key;

/// The next match to reveal. The request lasts until layout locates the line
/// and the text scrolls the transcript to it.
#[derive(Default)]
pub(super) struct Reveal {
    requested: Cell<Option<Key>>,
    /// Where the current match's line was last painted.
    #[cfg(test)]
    pub line: Cell<Option<Bounds<Pixels>>>,
}

impl Reveal {
    pub fn set(&self, key: Option<Key>) {
        self.requested.set(key);
    }
}

/// A text element that locates the line containing a given byte after
/// layout.
pub(super) trait Lines: Element {
    /// Returns caret-width bounds for the line containing byte `offset`
    /// after layout.
    fn line(&self, offset: usize) -> Option<Bounds<Pixels>>;
}

/// Returns the bounds of the line in `layout` containing byte `offset`.
fn line_in(layout: &TextLayout, offset: usize) -> Option<Bounds<Pixels>> {
    let position = layout.position_for_index(offset)?;
    Some(Bounds::new(position, size(px(1.), layout.line_height())))
}

impl Lines for StyledText {
    fn line(&self, offset: usize) -> Option<Bounds<Pixels>> {
        line_in(self.layout(), offset)
    }
}

impl Lines for SelectableText {
    fn line(&self, offset: usize) -> Option<Bounds<Pixels>> {
        line_in(self.layout(), offset)
    }
}

/// Offsets include line breaks in the displayed text.
impl Lines for super::super::wrap::SoftText {
    fn line(&self, offset: usize) -> Option<Bounds<Pixels>> {
        super::super::wrap::SoftText::line(self, offset)
    }
}

/// The `text` containing match `key` at byte `offset` in the transcript's
/// `list`.
pub(super) struct FoundText<T> {
    text: T,
    key: Key,
    offset: usize,
    reveal: Rc<Reveal>,
    list: ListState,
}

impl<T: Lines> FoundText<T> {
    pub fn new(text: T, key: Key, offset: usize, reveal: Rc<Reveal>, list: ListState) -> Self {
        Self {
            text,
            key,
            offset,
            reveal,
            list,
        }
    }
}

impl<T: Lines> IntoElement for FoundText<T> {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl<T: Lines> Element for FoundText<T> {
    type RequestLayoutState = T::RequestLayoutState;
    type PrepaintState = T::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.text.id()
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.text.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.text.prepaint(id, inspector, bounds, state, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .paint(id, inspector, bounds, state, prepaint, window, cx);
        let landing = self.reveal.requested.get() == Some(self.key);
        if !landing && !cfg!(test) {
            return;
        }
        let line = self.text.line(self.offset);
        #[cfg(test)]
        self.reveal.line.set(line);
        // The line position accounts for tags, images, and padding above it
        // in the row as well as wrapping and zoom. Scroll once after the
        // list finishes this frame and releases its state. Unlike a reveal
        // during layout, scrolling stops the list from following the latest
        // row. Later frames must not scroll to this match again.
        if landing && let Some(line) = line {
            let (reveal, key, list) = (self.reveal.clone(), self.key, self.list.clone());
            window.defer(cx, move |window, _| {
                if reveal.requested.get() != Some(key) {
                    return;
                }
                reveal.set(None);
                let viewport = list.viewport_bounds();
                let distance = if line.top() < viewport.top() {
                    line.top() - viewport.top()
                } else if line.bottom() > viewport.bottom() {
                    line.bottom() - viewport.bottom()
                } else {
                    px(0.)
                };
                if distance != px(0.) {
                    list.scroll_by(distance);
                    window.refresh();
                }
            });
        }
    }
}
