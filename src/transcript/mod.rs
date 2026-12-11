//! The transcript: a session's feed as the reader sees it, in the main
//! column (the main agent's) and in the workers panel (a worker's).
//!
//! A [`TranscriptView`] subscribes to the session's [`Feed`] itself. The
//! updates are drained off the UI thread into an inbox and applied once per
//! frame, when the view draws ([`inbox`]). The rows live in a virtualized
//! list that follows the latest row while the reader is at the bottom and
//! keeps the reader's place otherwise ([`list`]). An
//! assistant's text is one Markdown document per entry, shown as one row per
//! top-level block, so a long answer only lays out the blocks on screen and
//! a finished block is never parsed again.
//!
//! Mount it with [`TranscriptView::cached`], so that what happens around it
//! (a keystroke in the composer) doesn't draw it again.

mod code_run;
#[cfg(test)]
mod code_run_tests;
#[cfg(test)]
mod feed_design_tests;
mod find;
mod fold;
#[cfg(test)]
pub(crate) mod frame_tests;
mod height;
#[cfg(test)]
mod height_tests;
mod inbox;
mod list;
mod menu;
mod model;
mod nav;
mod row;
#[cfg(test)]
mod work_lines_tests;
pub(crate) use row::SHIMMER_FPS;
#[cfg(test)]
mod scrollbar_tests;
#[cfg(all(test, target_os = "linux"))]
mod shift_tests;
#[cfg(all(test, target_os = "linux"))]
mod stream_scroll_tests;
#[cfg(test)]
mod tests;
mod tool;
#[cfg(test)]
mod unfold_tests;
mod wrap;
#[cfg(test)]
mod wrap_tests;

#[cfg(test)]
#[path = "find_theme_tests.rs"]
mod find_theme_tests;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use arko::remote::{CallStatus, Feed, Kind};
use gpui_kit::base::image_cache::LruImageCache;
use gpui_kit::base::{SelectableText, TextSelection, TextSelectionHandle};
use gpui_kit::component::diff_view::DiffViewState;
use gpui_kit::component::image_viewer::ImageViewerItem;
use gpui_kit::component::input;
use gpui_kit::component::text::{TextBlockContent, TextBlockId, TextViewState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::*;

use crate::prefs;

pub use find::FindStatus;
pub use model::AgentFilter;
use model::{Changes, Count, Layout, Model, QuietRow, Row, RowKey, Waiting};
pub use nav::{FocusTranscript, Leave, SelectNext, SelectPrevious, ToggleRow};

/// The key context of the transcript, for its key bindings.
pub const CONTEXT: &str = "Transcript";

gpui_kit::actions!(
    transcript,
    [
        /// Scrolls the transcript up by most of a screen.
        ScrollPageUp,
        /// Scrolls the transcript down by most of a screen.
        ScrollPageDown,
        /// Scrolls to the start of the conversation.
        ScrollToStart,
        /// Scrolls to the latest row and follows the rows from there.
        ScrollToLatest,
    ]
);

/// Whether every Markdown text shows as its source, which View › Show
/// Markdown Source sets, in every window until the app closes. Each entry
/// can still be turned the other way from its menu.
#[derive(Default)]
pub(crate) struct ShowSource(bool);

impl Global for ShowSource {}

/// Whether the session shows Markdown text as its source.
pub fn show_source(cx: &App) -> bool {
    cx.try_global::<ShowSource>().is_some_and(|show| show.0)
}

/// Turns the session's source view on or off, for every transcript. Each
/// shows every entry that way, whatever its reader chose before.
pub fn set_show_source(show: bool, cx: &mut App) {
    cx.set_global(ShowSource(show));
}

/// Sets up what the transcripts share, before the first window.
pub fn init(cx: &mut App) {
    cx.set_global(ShowSource(false));
    menu::init(cx);
}

/// How much of a screen Page Up and Page Down scroll: a few lines stay in
/// sight.
const PAGE: f32 = 0.9;

/// How long the hover actions stay after the pointer left their entry.
const HOVER_GRACE: Duration = Duration::from_millis(150);

/// How long a second click may take to make a double-click, at most, on
/// the platforms the app runs on.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

/// Code blocks show this many lines until the reader asks for all of them.
pub const CODE_LINES: usize = 40;

/// How much decoded image data a transcript keeps (thumbnails, Markdown's
/// embedded images).
const IMAGE_BUDGET: usize = 64 * 1024 * 1024;

/// How many bytes of encoded images, read from the session's store, a
/// transcript keeps ready for the image cache: those drawn last.
const IMAGE_COPIES: usize = 32 * 1024 * 1024;

/// How many block rows keep their views, those drawn last: some screens'
/// worth, so that scrolling back a little finds them ready.
const BLOCK_VIEWS: usize = 200;

/// How many views are made between two looks for views to let go.
const RELEASE_EVERY: usize = 50;

/// The latest entries made ready to show when a transcript starts over (a
/// session opens, another conversation): the reader sees the end of it at
/// once, and the older entries are made ready a few at a time.
const FIRST_ENTRIES: usize = 200;
/// Older entries made ready per frame after the first: each is a Markdown
/// parse at most, so a frame stays well under 16 ms.
const ENTRIES_PER_FRAME: usize = 100;

/// How long, in milliseconds, the agent's text stops coming before
/// "Working…" shows under it: the model may be writing a call, which shows
/// only once it's whole.
const STALL_MS: i64 = 2000;

/// What the transcript asks of the views around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptEvent {
    /// The reader opened a worker's card: show that worker in the workers
    /// panel.
    OpenWorker(SharedString),
    /// Edit the user's message, by its item.
    Edit(u64),
    /// Send the user's last message again for a new reply.
    Regenerate,
    /// Branch: a new session with the conversation before the user's
    /// message, by its item.
    Branch(u64),
    /// Where the find is now: the find bar shows it.
    FindStatus(FindStatus),
    /// Esc on the rows: the keyboard goes back to the composer.
    Leave,
    /// Open the answer panel on the open questions of the card `item` (its
    /// line was clicked).
    OpenQuestions(u64),
    /// Move the running call `item` to the background.
    MoveToBackground(u64),
    /// Stop the background job, by its ID.
    StopJob(SharedString),
}

/// The transcript's copy of the preferences it follows.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Settings {
    view: prefs::TranscriptView,
    render_markdown: bool,
    stream_fade: bool,
    expand_thinking: bool,
    /// The fonts, their sizes and the zoom, which every row's height
    /// depends on.
    fonts: u64,
}

impl Settings {
    fn of(prefs: &prefs::Prefs) -> Self {
        Self {
            view: prefs.view,
            render_markdown: prefs.appearance.render_markdown,
            stream_fade: prefs.appearance.stream_fade,
            expand_thinking: prefs.appearance.expand_thinking,
            fonts: {
                use std::hash::{Hash as _, Hasher as _};
                let appearance = &prefs.appearance;
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                appearance.ui_font.family.hash(&mut hasher);
                appearance.ui_font.size().to_bits().hash(&mut hasher);
                appearance.code_font.family.hash(&mut hasher);
                appearance.code_font.size().to_bits().hash(&mut hasher);
                appearance.zoom().to_bits().hash(&mut hasher);
                hasher.finish()
            },
        }
    }
}

/// An entry's text as Markdown: the document, and a view of each of its
/// top-level blocks, which the rows show.
struct Doc {
    state: Entity<TextViewState>,
    /// Exactly the text pushed to the document, which its blocks' source
    /// ranges index.
    text: String,
    blocks: Vec<Block>,
    /// Changes when blocks are dropped (the text was replaced), so their
    /// rows are replaced too.
    generation: u32,
    _observe: Subscription,
}

struct Block {
    id: TextBlockId,
    /// The view of the block, made when its row is drawn: a long session
    /// opens without a view per block of its history, and the views of
    /// rows not drawn for long go ([`BLOCK_VIEWS`]).
    view: Option<Entity<TextViewState>>,
    /// The frame its row was last drawn in.
    drawn: usize,
    content: TextBlockContent,
    range: Option<Range<usize>>,
    /// The lines of its longest code block (one in a list item or a quote
    /// counts), for "Show all N lines".
    code_lines: usize,
    /// What its row's height is estimated from, its characters or lines
    /// shown rendered and the characters of each line of its source shown
    /// as source.
    facts: height::BlockFacts,
    lines: Vec<u32>,
}

/// What estimating the height of the block of `text` at `range` takes.
fn block_facts(
    text: &str,
    range: &Option<Range<usize>>,
    content: &TextBlockContent,
) -> (height::BlockFacts, Vec<u32>) {
    let source = range
        .clone()
        .and_then(|range| text.get(range))
        .unwrap_or_default()
        .trim_end();
    (
        height::BlockFacts::of(content, source),
        height::hard_lines(source),
    )
}

/// The lines of the longest code block of the block of `text` at `range`.
fn code_lines(text: &str, range: &Option<Range<usize>>, content: &TextBlockContent) -> usize {
    let Some(source) = range.clone().and_then(|range| text.get(range)) else {
        return 0;
    };
    match content {
        TextBlockContent::CodeBlock(_) => row::code_lines(source),
        _ => row::longest_code(source),
    }
}

/// What the reader chose for an entry not made ready yet: what its
/// [`EntryUi`] takes when it is.
#[derive(Debug, Clone, Copy, Default)]
struct Chosen {
    expanded: Option<bool>,
    expanded_elsewhere: Option<bool>,
    group_open: Option<bool>,
}

/// What the reader chose for an entry, and what its rows need.
#[derive(Default)]
struct EntryUi {
    doc: Option<Doc>,
    /// A call's details or a thinking's text, opened or closed by the
    /// reader. `None` follows the defaults.
    expanded: Option<bool>,
    /// A thought's open state in the views of the other kind, Full or the
    /// rest, which keep theirs apart.
    expanded_elsewhere: Option<bool>,
    /// The Quiet row this call starts, opened or closed by the reader,
    /// apart from the call's own details.
    group_open: Option<bool>,
    /// The reader turned the entry's source view the other way from the
    /// session's ("View source", "View formatted"), so the text shows as
    /// its Markdown source when the session's view doesn't, and the other
    /// way round.
    flipped: bool,
    /// Code blocks shown whole, by block index.
    uncapped: HashSet<usize>,
    /// The texts of a call's details the reader unfolded in place.
    unfolded: HashSet<find::Place>,
    /// An edit's diff, made when its details first open.
    diff: Option<Entity<DiffViewState>>,
    /// A user's message, as its row draws it.
    text: Option<SharedString>,
    /// The characters of each line of a message's, a notice's or an
    /// output's text, which its row's height is estimated from.
    lines: Vec<u32>,
    /// Whether its text's rows are a thinking's, in small text, and whether
    /// a line ("Question", "From …") goes over its first block, for their
    /// heights' estimates.
    small: bool,
    labeled: bool,
    /// How many images its item shows.
    images: usize,
    /// The plain runs of its text in the window's selection, by where they
    /// are in the entry, made when their rows are drawn.
    runs: HashMap<find::Place, Run>,
}

/// A run of an entry's plain text, with the handle that keeps it in the
/// window's selection while its row isn't drawn.
struct Run {
    handle: TextSelectionHandle,
    /// The frame its row was last drawn in.
    drawn: usize,
    /// The text it was drawn with, which a selection that covers it copies
    /// while it isn't drawn.
    text: SharedString,
    /// For a text drawn broken ([`wrap::Plan`]), what a copy of it takes,
    /// and what keeps that current.
    copy: Option<(Rc<RefCell<wrap::Copied>>, Subscription)>,
}

/// The plan a text of an entry was last drawn with, and what it was made
/// for.
struct Planned {
    source: SharedString,
    width: f32,
    numbers: usize,
    plan: Rc<wrap::Plan>,
    /// The frame it was last used in.
    used: usize,
}

/// The most plans kept, the least lately used let go first.
const PLANS: usize = 48;

/// Whether the rows of `item`'s text are small, and whether its first
/// block has a line over it in the transcript `filter` ([`EntryUi::small`],
/// [`EntryUi::labeled`]).
fn text_look(item: &arko::remote::Item, filter: &AgentFilter) -> (bool, bool) {
    let labeled = item.kind == Kind::Question || row::message_label(filter, item).is_some();
    (item.kind == Kind::Thinking, labeled)
}

/// Whether the rows of an entry of `kind` show its text as plain text,
/// whose lines its height is estimated from ([`EntryUi::lines`]).
fn plain_text(kind: Kind) -> bool {
    matches!(kind, Kind::User | Kind::Notice | Kind::Output)
}

/// Returns the current time in Unix milliseconds.
pub type Clock = Rc<dyn Fn() -> i64>;

/// Reads an image's bytes and format by its ID in the session's store.
type ImageLookup = Rc<dyn Fn(u64) -> Option<(Arc<[u8]>, ImageFormat)>>;

/// Images read from the session's store, ready for the image cache: those
/// drawn last, up to [`IMAGE_COPIES`] bytes. The image cache takes a GPUI
/// `Image`, which owns its bytes, so an image is copied out of the store
/// as it is drawn, and the copy goes when other images take its place or
/// when the store lets the image go.
#[derive(Default)]
struct ImageCopies {
    /// The least recently drawn first.
    images: Vec<(u64, Arc<Image>)>,
    bytes: usize,
}

impl ImageCopies {
    /// The image `id`, while `lookup` (the store) keeps it.
    fn get(&mut self, id: u64, lookup: &ImageLookup) -> Option<Arc<Image>> {
        let kept = self.images.iter().position(|(of, _)| *of == id);
        let Some((bytes, format)) = lookup(id) else {
            if let Some(ix) = kept {
                self.remove(ix);
            }
            return None;
        };
        if let Some(ix) = kept {
            let entry = self.images.remove(ix);
            let image = entry.1.clone();
            self.images.push(entry);
            return Some(image);
        }
        let image = Arc::new(Image::from_bytes(format, bytes.to_vec()));
        self.bytes += image.bytes.len();
        self.images.push((id, image.clone()));
        while self.bytes > IMAGE_COPIES && self.images.len() > 1 {
            self.remove(0);
        }
        Some(image)
    }

    fn remove(&mut self, ix: usize) {
        let (_, image) = self.images.remove(ix);
        self.bytes -= image.bytes.len();
    }

    fn clear(&mut self) {
        self.images.clear();
        self.bytes = 0;
    }
}

/// Where each door to a call's long text was last painted, by entry and
/// part: the render that drew it, and its bounds in the window.
type Doors = Rc<RefCell<HashMap<(u64, find::Place), (usize, Bounds<Pixels>)>>>;

/// A session's transcript (the main agent's, or a worker's).
pub struct TranscriptView {
    model: Model,
    inbox: inbox::Inbox,
    ui: HashMap<u64, EntryUi>,
    /// What the reader chose for entries that aren't made ready yet, by
    /// their items.
    chosen: HashMap<u64, Chosen>,
    rows: Vec<Row>,
    /// What each Quiet row says and holds, by its first call, as the rows
    /// were made.
    quiet: HashMap<u64, QuietRow>,
    /// The Quiet row each call is in, by its first call.
    quiet_of: HashMap<u64, u64>,
    /// The Quiet rows whose words or calls changed since the find last read
    /// them, by their first calls.
    quiet_changed: Vec<u64>,
    /// What each turn's count (Messages) counts, by its first call.
    counts: HashMap<u64, Count>,
    /// The entries Messages shows as Quiet does, under counts the reader
    /// opened.
    seen_quiet: HashSet<u64>,
    /// The calls of Quiet rows of one call that the reader opened, and the
    /// thoughts the reader opened on lines of their own, which keep their
    /// form as calls come.
    sealed: HashSet<u64>,
    /// The turns' counts the reader opened (Messages), by their first
    /// calls.
    counts_open: HashSet<u64>,
    list: list::RowList,
    focus_handle: FocusHandle,
    settings: Settings,
    /// What workers start with unless told otherwise, which a worker's card
    /// names only when the worker runs another.
    usual: crate::workers::Usual,
    /// The window the transcript is in.
    window: WindowId,
    /// A finger touched the transcript, and the touch isn't over yet as far
    /// as the transcript heard.
    touching: bool,
    /// Whether the session shows every Markdown text as its source
    /// ([`ShowSource`]), which a reader's choice for one entry turns the
    /// other way ([`EntryUi::flipped`]).
    show_source: bool,
    /// The calls running that can move to the background, by item, as the
    /// session's status says.
    movable: HashSet<u64>,
    /// The entry whose hover actions show.
    hovered: Option<u64>,
    /// The row under the pointer, of an entry with hover actions: the last
    /// one the pointer came over, as a row scrolled away from under the
    /// pointer never says that the pointer left it.
    hovered_row: Option<RowKey>,
    /// Hides the hover actions a moment after the pointer left their entry.
    hover_grace: Option<Task<()>>,
    /// The close of each open thought a click was on, by thought. A second
    /// click on it, making a double-click, takes its close away.
    closing: HashMap<u64, Task<()>>,
    /// What the last frame that followed the end showed, from which the
    /// marker counts what came since.
    baseline: Option<Baseline>,
    /// The block a view switch kept on the top row, for the next switch, so
    /// views changed and changed back come back to it.
    view_anchor: Option<ViewAnchor>,
    /// The row whose height a fold the reader toggled changed, which the
    /// marker's baseline takes again.
    rebase: Option<RowKey>,
    /// Whether the marker drawn is for an end off the screen, which the
    /// frame checks once the list is laid out.
    marker_drawn: bool,
    /// How many of the rows come before "Working…" and the notes waiting at
    /// the end: the rows that arrive go in at its end.
    core_rows: usize,
    /// The oldest entry ready to show, while older ones wait to be made
    /// ready ([`FIRST_ENTRIES`]).
    loaded_from: Option<u64>,
    clock: Clock,
    /// Draws again every second while a call or a worker runs, and as the
    /// minutes of a background job's time turn.
    ticker: Option<Task<()>>,
    /// How long the ticker waits between draws.
    tick_every: Duration,
    /// The agent's entry "Working…" follows, while the agent waits on the
    /// model ([`Self::working_after`]).
    working: Option<u64>,
    /// Whether the rows show "Working…" (not where a thinking's row says
    /// it's busy).
    shows_working: bool,
    /// When the agent's text last came or grew, by [`Self::clock`].
    text_at: i64,
    /// Looks again whether the agent waits once its text stops coming.
    stall: Option<Task<()>>,
    image_cache: Entity<LruImageCache>,
    /// Where the images the items show are read: the session's store.
    images: Option<ImageLookup>,
    /// The images read from the store last, ready for the image cache.
    image_copies: Rc<RefCell<ImageCopies>>,
    /// The find going on (Mod+F).
    find: Option<find::Find>,
    /// The row the keyboard is on.
    cursor: Option<RowKey>,
    renders: usize,
    /// Block views made since the last look for views to let go.
    views_made: usize,
    /// Handles of plain runs made since the last look for handles to let
    /// go.
    runs_made: usize,
    /// The document all of its text is in for the window's selection (its
    /// entity's ID), so that a selection across messages holds while they
    /// scroll out of sight and back.
    document: u64,
    /// The index of the row being drawn, which places its text in
    /// [`Self::document`].
    drawing_row: Cell<usize>,
    /// The texts of the plain runs of the row being drawn, by entry and
    /// part, for their handles.
    drawn_runs: RefCell<Vec<(u64, find::Place, SharedString)>>,
    /// The sizes the rows' heights are estimated with, for the theme and
    /// fonts of the last frame.
    metrics: Option<height::Metrics>,
    /// The list's width, as laid out in this frame before its rows.
    list_width: Rc<Cell<f32>>,
    /// The code font's characters' widths, which monospaced text breaks
    /// by, and the plans of the texts drawn broken, by entry and part.
    widths: RefCell<Option<wrap::Widths>>,
    plans: RefCell<HashMap<(u64, find::Place), Planned>>,
    /// The first line of each thought measured, and its width as drawn.
    thought_widths: RefCell<HashMap<u64, (String, f32)>>,
    /// Where each code block's "Show all" was last painted, its top in the
    /// window, by entry and block, which a follower's view keeps no higher
    /// than the top edge as it opens.
    code_controls: Rc<RefCell<HashMap<(u64, usize), Pixels>>>,
    /// Where each door to a call's long text was last painted, its bounds
    /// in the window, by entry and part, with the render that drew it. A
    /// door keeps its place as it opens and closes.
    doors: Doors,
    /// The colours of calls' long texts, worked out off the window's thread,
    /// by entry and part.
    coloured: RefCell<HashMap<(u64, find::Place), row::Coloured>>,
    /// The thoughts open by default that the rows show as their line,
    /// since it holds all of each.
    thought_lines: HashSet<u64>,
    /// The list's width and the fonts the rows were made for, where they
    /// were known.
    rows_for: Option<(f32, height::Key)>,
    measuring: Option<(height::Key, Task<()>)>,
    /// Blocks whose text grew since the last frame, by entry and index. The
    /// list counts their new height before it draws them again.
    grown: Vec<(u64, usize)>,
    /// The entries whose text grows as it streams in, until it stops.
    streaming: HashSet<u64>,
    /// Whether the list's scrollbar counts estimated heights for the rows
    /// it hasn't drawn (always, but for measurements).
    estimates: bool,
    /// The rows of each frame drawn, in order.
    #[cfg(test)]
    frames: Vec<usize>,
    /// How many times the rows were made.
    #[cfg(test)]
    rows_made: usize,
    _prefs: Subscription,
    _show_source: Subscription,
    _theme: Subscription,
}

impl EventEmitter<TranscriptEvent> for TranscriptView {}

impl Focusable for TranscriptView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TranscriptView {
    /// The transcript of `feed`'s session, as `filter` says whose.
    pub fn new(
        feed: &Feed,
        filter: AgentFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        warm_up_languages(cx);
        menu::register(cx.weak_entity(), cx);
        let inbox = inbox::Inbox::subscribe(feed, cx);
        let settings = Settings::of(prefs::get(cx));
        let observe_prefs = cx.observe_global::<prefs::PrefsStore>(|this, cx| {
            let settings = Settings::of(prefs::get(cx));
            if settings != this.settings {
                let rows_change = settings.view != this.settings.view
                    || settings.render_markdown != this.settings.render_markdown
                    || settings.expand_thinking != this.settings.expand_thinking;
                // Rows off screen keep their heights until they're drawn,
                // which a font's change makes wrong.
                if settings.fonts != this.settings.fonts {
                    this.list.remeasure();
                }
                let full = |view| view == prefs::TranscriptView::Full;
                if full(settings.view) != full(this.settings.view) {
                    this.swap_thoughts_open();
                }
                let switched = settings.view != this.settings.view;
                this.settings = settings;
                // Another view keeps the block the reader left on the top row,
                // the same block across switches while the lines stay where
                // the last switch put them (rule 9).
                // (A follower whose view a fold caps keeps their block, as a
                // reader does, and the cap with it, also through a view where
                // the end shows, until they move.)
                let mut following = this.list.followed();
                let mut cap = this.list.cap();
                if switched {
                    this.check_view_anchor();
                    if let Some(kept) = this.view_anchor.and_then(|anchor| anchor.cap)
                        && this.list.is_following()
                    {
                        cap = cap.or(Some(kept));
                        following = false;
                    }
                    if following {
                        this.view_anchor = None;
                    } else if let Some(anchor) = &mut this.view_anchor {
                        anchor.left = None;
                    } else {
                        this.view_anchor = this.top_row().map(|(key, offset)| ViewAnchor {
                            key,
                            offset,
                            left: None,
                            cap,
                        });
                    }
                }
                if rows_change {
                    this.refresh_rows(cx);
                    // A find covers what the rows show now.
                    this.find_changed_all(cx);
                }
                if switched {
                    if following {
                        // Following, the new view follows at its end.
                        this.list.scroll_to_end();
                    } else {
                        let mut placed = None;
                        if let Some(anchor) = this.view_anchor
                            && let Some((ix, offset)) = this.place_of(anchor.key, anchor.offset)
                        {
                            this.list.scroll_to(ix, offset);
                            placed = Some(this.rows[ix].key);
                        }
                        // Where the end would then stand above the bottom edge
                        // with lines hidden above, it comes to the bottom edge.
                        this.list.close_blank();
                        // A follower's block stays capped by the fold that
                        // took the end off the screen, while it's open.
                        if let Some(cap) = cap {
                            this.list.set_cap(this.cap_on_row(cap, placed));
                        }
                    }
                }
                cx.notify();
            }
        });
        // The matches painted on the views of Markdown take the new
        // theme's colors.
        let observe_theme =
            cx.observe_global::<gpui_kit::component::Theme>(|this, cx| this.recolor_matches(cx));
        let observe_show_source = cx.observe_global::<ShowSource>(|this, cx| {
            let show = show_source(cx);
            if show != this.show_source {
                this.show_source_changed(show, cx);
            }
        });
        // A press whose release can't come, as the window loses the focus,
        // ends its hold.
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.release(window, cx);
            }
        })
        .detach();
        let this = Self {
            model: Model::new(filter),
            inbox,
            ui: HashMap::new(),
            chosen: HashMap::new(),
            rows: Vec::new(),
            quiet: HashMap::new(),
            quiet_of: HashMap::new(),
            quiet_changed: Vec::new(),
            counts: HashMap::new(),
            seen_quiet: HashSet::new(),
            sealed: HashSet::new(),
            counts_open: HashSet::new(),
            list: list::RowList::new(),
            // A Tab stop, so the keyboard reaches the transcript to scroll it.
            focus_handle: cx.focus_handle().tab_stop(true),
            settings,
            usual: crate::workers::Usual::default(),
            window: window.window_handle().window_id(),
            touching: false,
            show_source: show_source(cx),
            movable: HashSet::new(),
            hovered: None,
            hovered_row: None,
            hover_grace: None,
            closing: HashMap::new(),
            baseline: None,
            view_anchor: None,
            rebase: None,
            marker_drawn: false,
            core_rows: 0,
            loaded_from: None,
            clock: Rc::new(|| chrono::Utc::now().timestamp_millis()),
            ticker: None,
            tick_every: Duration::ZERO,
            working: None,
            shows_working: false,
            text_at: 0,
            stall: None,
            image_cache: LruImageCache::new(IMAGE_BUDGET, cx),
            images: None,
            image_copies: Rc::default(),
            find: None,
            cursor: None,
            renders: 0,
            views_made: 0,
            runs_made: 0,
            document: cx.entity_id().as_u64(),
            drawing_row: Cell::new(0),
            drawn_runs: RefCell::default(),
            metrics: None,
            list_width: Rc::default(),
            widths: RefCell::default(),
            plans: RefCell::default(),
            thought_widths: RefCell::default(),
            code_controls: Rc::default(),
            doors: Rc::default(),
            coloured: RefCell::default(),
            thought_lines: HashSet::new(),
            rows_for: None,
            measuring: None,
            grown: Vec::new(),
            streaming: HashSet::new(),
            estimates: true,
            #[cfg(test)]
            frames: Vec::new(),
            #[cfg(test)]
            rows_made: 0,
            _prefs: observe_prefs,
            _show_source: observe_show_source,
            _theme: observe_theme,
        };
        // The history so far comes with the next frame.
        this
    }

    /// The view to put in the window: cached, so that it draws again only
    /// when something in it changed, not whenever the view around it does.
    pub fn cached(this: &Entity<Self>) -> AnyElement {
        this.clone()
            .cached(StyleRefinement::default().size_full())
            .into_any_element()
    }

    pub fn filter(&self) -> &AgentFilter {
        self.model.filter()
    }

    /// A press at `at` holds the view, the left button's or a long press,
    /// one that `selects` by itself or not.
    fn press(
        &mut self,
        at: Point<Pixels>,
        selects: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.list.press(at, selects, Self::selection(window, cx));
    }

    /// The press that held the view ends. One that made a selection reads,
    /// so the selection stays where it is, and after any other a follower
    /// catches up with the end.
    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.list.held() {
            return;
        }
        if self.list.release(&Self::selection(window, cx)) {
            cx.notify();
        }
    }

    /// The text selected in the window, if any is.
    fn selection(window: &mut Window, cx: &mut App) -> String {
        if TextSelection::has_selection(window, cx) {
            TextSelection::selected_text(window, cx)
        } else {
            String::new()
        }
    }

    /// Scrolls to the latest row and follows the rows from there.
    pub fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.list.scroll_to_end();
        cx.notify();
    }

    /// Whether a fold the follower opened holds the view above the end.
    #[doc(hidden)]
    pub fn is_capped(&self) -> bool {
        self.list.cap().is_some()
    }

    /// Whether the transcript follows the latest row.
    pub fn is_following(&self, _: &App) -> bool {
        self.list.is_following()
    }

    /// Esc where nothing else takes it. The reader follows, with the end on
    /// the bottom edge.
    pub fn follow_here(&mut self, cx: &mut Context<Self>) {
        self.list.follow_here();
        cx.notify();
    }

    /// The number of rows (for tests and diagnostics).
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// How many times the view has drawn (for tests and measurements).
    pub fn render_count(&self) -> usize {
        self.renders
    }

    /// The user's latest message that can be edited (Alt+↑ in the empty
    /// composer edits it).
    pub fn last_message(&self) -> Option<u64> {
        self.model.last_message()
    }

    /// The conversation as an export takes it: the main agent's items in
    /// order, without the messages that only kept the prompt cache warm and
    /// their answers.
    pub fn export_items(&self) -> Vec<arko::remote::Item> {
        let entries = self.model.entries();
        let refreshed: Vec<Option<u64>> = entries
            .iter()
            .filter(|entry| model::is_refresh(&entry.item))
            .map(|entry| entry.item.turn)
            .collect();
        entries
            .iter()
            .map(|entry| &entry.item)
            .filter(|item| item.is_main())
            .filter(|item| !(item.turn.is_some() && refreshed.contains(&item.turn)))
            .cloned()
            .collect()
    }

    /// The texts of the user's messages the view shows, in order.
    #[cfg(test)]
    pub fn shown_user_messages(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|row| match row.key {
                RowKey::User(id) => self.model.entry(id).map(|entry| entry.item.text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Whether the conversation's first messages are missing: the
    /// transcript keeps the latest part of a long conversation, and a
    /// session opened again reads back its latest messages.
    pub fn starts_partway(&self) -> bool {
        self.model.starts_partway()
    }

    /// The reply Regenerate replaces: the main agent's latest, after the
    /// user's last message.
    pub fn last_reply(&self) -> Option<u64> {
        self.model.last_reply()
    }

    /// The entry Regenerate shows on: the latest reply, or the last line
    /// of a turn that ended without one.
    pub fn regenerate_entry(&self) -> Option<u64> {
        self.last_reply()
            .filter(|reply| self.offers_regenerate(RowKey::Actions(*reply)))
            .or_else(|| self.regenerate_end().map(RowKey::entry))
    }

    /// The text and the images of the user's message `id`.
    pub fn message(&self, id: u64) -> Option<(String, Vec<arko::images::ImageRef>)> {
        let item = &self.model.entry(id)?.item;
        Some((item.text.clone(), item.images.clone()))
    }

    /// How many messages after the user's message `id` an edit of it
    /// removes: the user's, and a reply per turn.
    pub fn messages_after(&self, id: u64) -> usize {
        self.model.messages_after(id)
    }

    /// Why the conversation can't be edited, sent again or branched now, if
    /// it can't.
    pub fn busy_reason(&self) -> Option<&'static str> {
        self.model.busy_reason()
    }

    /// Whether the user's message `id` can be edited (or branched from).
    pub fn is_editable(&self, id: u64) -> bool {
        self.model
            .entry(id)
            .is_some_and(|entry| Model::is_changeable(&entry.item))
            && matches!(self.model.filter(), AgentFilter::Main)
    }

    /// Opens or closes the Quiet row that starts with the call `item`.
    #[doc(hidden)]
    pub fn set_row_open(&mut self, item: u64, open: bool, cx: &mut Context<Self>) {
        if self.group_open(item) != open {
            self.toggle_group(item, cx);
        }
    }

    /// Opens or closes the count (Messages) of the turn whose first call is
    /// `item`.
    #[doc(hidden)]
    pub fn set_count_open(&mut self, item: u64, open: bool, cx: &mut Context<Self>) {
        if self.counts_open.contains(&item) != open {
            self.toggle_count(item, cx);
        }
    }

    /// Opens or closes the details of the feed item `item`: a call's
    /// parameters and output, a thought's text. (Find opens the row it
    /// lands on.)
    pub fn set_expanded(&mut self, item: u64, open: bool, cx: &mut Context<Self>) {
        // An entry not made ready yet opens or closes as it is.
        if !self.ui.contains_key(&item) {
            self.chosen.entry(item).or_default().expanded = Some(open);
            return;
        }
        if self.shown_open(item) != open {
            self.toggle(item, cx);
        }
    }

    /// The running calls that can move to the background, by item, as the
    /// session's status says: their rows offer Move to background.
    pub fn set_movable(&mut self, movable: &[u64], cx: &mut Context<Self>) {
        if movable.len() == self.movable.len()
            && movable.iter().all(|item| self.movable.contains(item))
        {
            return;
        }
        self.movable = movable.iter().copied().collect();
        cx.notify();
    }

    /// Sets what workers start with unless told otherwise, from the session's
    /// models: a worker's card names its model and effort only when they
    /// differ.
    pub fn set_usual(&mut self, usual: &crate::workers::Usual, cx: &mut Context<Self>) {
        if self.usual != *usual {
            self.usual = usual.clone();
            cx.notify();
        }
    }

    /// Shows the images the items show (the user's attachments, what tools
    /// returned) from `images`, the session's store.
    pub fn set_images(&mut self, images: arko::images::Images, cx: &mut Context<Self>) {
        self.images = Some(Rc::new(move |id| {
            let image = images.get(id)?;
            Some((
                image.bytes.clone(),
                ImageFormat::from_mime_type(&image.mime)?,
            ))
        }));
        self.image_copies.borrow_mut().clear();
        cx.notify();
    }

    /// Reads images by ID from `lookup` instead of a session's store: for
    /// tests and screenshots.
    #[doc(hidden)]
    pub fn set_image_lookup(
        &mut self,
        lookup: impl Fn(u64) -> Option<(Arc<[u8]>, String)> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.images = Some(Rc::new(move |id| {
            let (bytes, mime) = lookup(id)?;
            Some((bytes, ImageFormat::from_mime_type(&mime)?))
        }));
        self.image_copies.borrow_mut().clear();
        cx.notify();
    }

    fn measure_heights(&mut self, window: &Window, cx: &mut Context<Self>) {
        let key = height::Key::current(window, cx);
        if self
            .metrics
            .as_ref()
            .is_some_and(|metrics| metrics.matches(&key))
            || self
                .measuring
                .as_ref()
                .is_some_and(|(loading, _)| *loading == key)
        {
            return;
        }
        self.metrics = None;
        // The thoughts' lines are laid out again in the new fonts.
        self.thought_widths.get_mut().clear();
        let measured = height::Metrics::measure(key.clone(), window, cx);
        let task = cx.spawn(async move |this, cx| {
            let metrics = measured.await;
            this.update(cx, |this, cx| {
                this.metrics = Some(metrics);
                this.measuring = None;
                // Another text size wraps the rows again, and a follower's end
                // comes to the bottom edge.
                if this.list.followed() {
                    this.list.scroll_to_end();
                }
                cx.notify();
            })
            .ok();
        });
        self.measuring = Some((key, task));
    }

    /// The list's width and the fonts, once both are known. Whether a
    /// thought's line holds all of it depends on them.
    fn laid_out_for(&self) -> Option<(f32, height::Key)> {
        let width = self.list_width.get();
        self.metrics
            .as_ref()
            .filter(|_| width > 0.)
            .map(|metrics| (width, metrics.key().clone()))
    }

    /// Counts rows the list hasn't drawn at the heights it last measured or
    /// at none (`false`) rather than at estimated heights, for measurements
    /// of what the estimates bring.
    #[doc(hidden)]
    pub fn set_height_estimates(&mut self, on: bool, cx: &mut Context<Self>) {
        self.estimates = on;
        cx.notify();
    }

    /// Opens every call's details and unfolds their long texts in place, as
    /// a reader's clicks would, for measurements and screenshots.
    #[doc(hidden)]
    pub fn unfold_every_call(&mut self, cx: &mut Context<Self>) {
        let calls: Vec<u64> = self
            .rows
            .iter()
            .filter_map(|row| match row.key {
                RowKey::Call(id) => Some(id),
                _ => None,
            })
            .collect();
        for id in calls {
            self.set_expanded(id, true, cx);
            for place in [
                find::Place::Parameters,
                find::Place::Code,
                find::Place::Output,
            ] {
                self.unfold(id, place, true, cx);
            }
        }
    }

    /// Reads the time from `clock` instead of the system's: for tests and
    /// screenshots, whose elapsed times must not change.
    #[doc(hidden)]
    pub fn set_clock(&mut self, clock: impl Fn() -> i64 + 'static, cx: &mut Context<Self>) {
        self.clock = Rc::new(clock);
        cx.notify();
    }

    /// Updates came from the feed: the transcript draws again to apply them
    /// with its next frame. Updates that change nothing here go without a
    /// frame. The main transcript gets every worker's text as it streams, and
    /// drawing it again for each would draw the session view around it too.
    fn updates_came(&mut self, cx: &mut Context<Self>) {
        let model = &self.model;
        let unused = self.inbox.drop_unused(|pending| {
            pending.snapshot.is_none()
                && pending
                    .activity
                    .as_ref()
                    .is_none_or(|activity| model.has_activity(activity))
                && pending.updates.iter().all(|update| model.ignores(update))
        });
        if !unused {
            cx.notify();
        }
    }

    /// Applies what came from the feed since the last frame, and returns
    /// whether anything changed. It asks for no frame: the frame that draws
    /// applies them first, and asking would draw the transcript again in the
    /// next frame for nothing.
    pub fn apply_pending(&mut self, cx: &mut Context<Self>) -> bool {
        let pending = self.inbox.take();
        if pending.snapshot.is_none() && pending.updates.is_empty() && pending.activity.is_none() {
            return false;
        }
        let mut changes = Changes::default();
        if let Some(snapshot) = pending.snapshot {
            self.model.load(snapshot, &mut changes);
        }
        for update in pending.updates {
            self.model.apply(update, &mut changes);
        }
        if let Some(activity) = pending.activity {
            self.model.set_activity(activity, &mut changes);
        }
        let changed = changes.any();
        self.follow(changes, cx);
        changed
    }

    /// Brings the drawn side up to `changes` of the model.
    fn follow(&mut self, changes: Changes, cx: &mut Context<Self>) {
        if !changes.any() {
            return;
        }
        // (Only the agent's text: a note or a worker's news isn't output
        // that shows it's busy.)
        let text = changes.added.iter().chain(&changes.text).any(|id| {
            self.model
                .entry(*id)
                .is_some_and(|entry| matches!(entry.item.kind, Kind::Text | Kind::Message))
        });
        if changes.reset || text {
            self.text_at = (self.clock)();
        }
        if changes.reset {
            self.start_over();
            let ids: Vec<u64> = self.model.entries().iter().map(|e| e.item.id).collect();
            let start = ids.len().saturating_sub(FIRST_ENTRIES);
            for id in &ids[start..] {
                self.add_ui(*id, cx);
            }
            // A note the agent hasn't read waits at the end, whichever entry
            // it came after, so it is ready with them.
            for id in &ids[..start] {
                if self
                    .model
                    .entry(*id)
                    .is_some_and(|entry| entry.item.pending)
                {
                    self.add_ui(*id, cx);
                }
            }
            self.loaded_from = ids.get(start).copied().filter(|_| start > 0);
        } else {
            for id in &changes.removed {
                self.ui.remove(id);
                // An entry that went (a note the agent read comes again
                // with a new id) takes the pointer's and the keyboard's
                // place on it along.
                if self.hovered == Some(*id) {
                    self.hovered = None;
                }
                if self.cursor.is_some_and(|key| key.entry() == *id) {
                    self.cursor = None;
                }
            }
            for id in &changes.added {
                self.add_ui(*id, cx);
            }
            for id in changes.text.iter().chain(&changes.changed) {
                self.sync_text(*id, cx);
            }
        }
        // Text that only grows leaves the rows as they are. New blocks come
        // with its document's parse, and a thought's line and a row's words
        // draw from the entries, so a long session doesn't make its rows
        // again for each frame of streamed text.
        let rows_change = changes.reset
            || !changes.added.is_empty()
            || !changes.changed.is_empty()
            || !changes.removed.is_empty()
            || changes.workers
            || changes.jobs
            || changes.activity
            || self.working_after(cx) != self.working;
        if rows_change {
            self.refresh_rows(cx);
        }
        if !changes.reset {
            for id in changes.text.iter().chain(&changes.changed) {
                self.remeasure_entry(*id);
            }
        }
        self.finish_streams(cx);
        self.tick_while_running(cx);
        if changes.reset {
            self.find_changed_all(cx);
        } else {
            let quiet = std::mem::take(&mut self.quiet_changed);
            let changed = changes
                .added
                .iter()
                .chain(&changes.text)
                .chain(&changes.changed)
                .copied()
                .chain(quiet);
            self.find_changed(&changes.removed, changed, cx);
        }
    }

    /// Readies the view for the feed's history over again, a snapshot or
    /// another conversation. What the reader chose for the entries still
    /// there stays, also from before the history came (a row opened from
    /// elsewhere as the view opens), and what was made of the old rows goes.
    /// The caller makes the entries ready again.
    fn start_over(&mut self) {
        let Self {
            model,
            inbox: _,
            ui,
            chosen,
            rows,
            quiet,
            quiet_of,
            quiet_changed,
            counts,
            seen_quiet,
            sealed,
            counts_open,
            list,
            focus_handle: _,
            settings: _,
            usual: _,
            window: _,
            touching: _,
            show_source: _,
            movable: _,
            hovered,
            hovered_row,
            hover_grace: _,
            closing,
            baseline,
            view_anchor,
            rebase,
            marker_drawn: _,
            core_rows,
            loaded_from: _,
            clock: _,
            ticker: _,
            tick_every: _,
            working: _,
            shows_working: _,
            text_at: _,
            stall: _,
            image_cache: _,
            images: _,
            image_copies: _,
            find: _,
            cursor,
            renders: _,
            views_made: _,
            runs_made: _,
            document: _,
            drawing_row: _,
            drawn_runs: _,
            metrics: _,
            list_width: _,
            widths: _,
            plans,
            thought_widths,
            code_controls,
            doors,
            coloured,
            thought_lines,
            rows_for: _,
            measuring: _,
            grown: _,
            streaming: _,
            estimates: _,
            #[cfg(test)]
                frames: _,
            #[cfg(test)]
                rows_made: _,
            _prefs: _,
            _show_source: _,
            _theme: _,
        } = self;
        for (id, ui) in ui.drain() {
            let EntryUi {
                expanded,
                expanded_elsewhere,
                group_open,
                ..
            } = ui;
            if expanded.is_some() || expanded_elsewhere.is_some() || group_open.is_some() {
                chosen.insert(
                    id,
                    Chosen {
                        expanded,
                        expanded_elsewhere,
                        group_open,
                    },
                );
            }
        }
        let kept = |id: &u64| model.entry(*id).is_some();
        chosen.retain(|id, _| kept(id));
        sealed.retain(kept);
        counts_open.retain(kept);
        thought_widths.get_mut().retain(|id, _| kept(id));
        code_controls.borrow_mut().clear();
        doors.borrow_mut().clear();
        coloured.get_mut().clear();
        plans.get_mut().clear();
        rows.clear();
        list.reset(0);
        quiet.clear();
        quiet_of.clear();
        quiet_changed.clear();
        counts.clear();
        seen_quiet.clear();
        *hovered = None;
        *hovered_row = None;
        *cursor = None;
        closing.clear();
        thought_lines.clear();
        *baseline = None;
        *view_anchor = None;
        *rebase = None;
        *core_rows = 0;
    }

    /// Marks finished the texts that stopped streaming in, so a table row
    /// they cut off shows.
    fn finish_streams(&mut self, cx: &mut Context<Self>) {
        let model = &self.model;
        let stopped: Vec<u64> = self
            .streaming
            .iter()
            .copied()
            .filter(|id| {
                model
                    .position(*id)
                    .ok()
                    .is_none_or(|ix| !model.is_streaming(ix))
            })
            .collect();
        for id in stopped {
            self.streaming.remove(&id);
            if let Some(doc) = self.ui.get(&id).and_then(|ui| ui.doc.as_ref()) {
                doc.state.update(cx, |state, cx| state.finish(cx));
            }
        }
    }

    /// Makes the next older entries ready to show, if some wait. Returns
    /// whether more wait still.
    fn load_older(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(from) = self.loaded_from else {
            return false;
        };
        let end = self.model.position(from).unwrap_or_else(|ix| ix);
        let start = end.saturating_sub(ENTRIES_PER_FRAME);
        let entries = self.model.entries();
        let ids: Vec<u64> = entries[start..end].iter().map(|e| e.item.id).collect();
        self.loaded_from = entries.get(start).map(|e| e.item.id).filter(|_| start > 0);
        for id in ids {
            if !self.ui.contains_key(&id) {
                self.add_ui(id, cx);
            }
        }
        self.refresh_rows(cx);
        self.loaded_from.is_some()
    }

    /// Makes what an entry's rows need: a Markdown document for text.
    fn add_ui(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.model.entry(id) else {
            return;
        };
        let has_doc = matches!(
            entry.item.kind,
            Kind::Text | Kind::Reply | Kind::Message | Kind::Question | Kind::Thinking
        );
        let text = entry.item.text.clone();
        let chosen = self.chosen.remove(&id).unwrap_or_default();
        let mut ui = EntryUi {
            expanded: chosen.expanded,
            expanded_elsewhere: chosen.expanded_elsewhere,
            group_open: chosen.group_open,
            text: (entry.item.kind == Kind::User).then(|| entry.item.text.clone().into()),
            lines: if plain_text(entry.item.kind) {
                height::hard_lines(&entry.item.text)
            } else {
                Vec::new()
            },
            ..EntryUi::default()
        };
        (ui.small, ui.labeled) = text_look(&entry.item, self.model.filter());
        ui.images = entry.item.images.len();
        if ui.expanded == Some(true) {
            ui.diff = row::shown_diff(entry).map(|diff| cx.new(|cx| DiffViewState::new(diff, cx)));
        }
        if has_doc {
            ui.doc = Some(self.new_doc(id, text, cx));
        }
        self.ui.insert(id, ui);
        if has_doc {
            self.sync_blocks(id, cx);
        }
    }

    fn new_doc(&mut self, id: u64, text: String, cx: &mut Context<Self>) -> Doc {
        let state = cx.new(|cx| TextViewState::markdown(&text, cx));
        let observe = cx.observe(&state, move |this, _, cx| {
            if this.sync_blocks(id, cx) {
                this.refresh_rows(cx);
                cx.notify();
            } else {
                this.remeasure_grown();
            }
            // A parse brings the text a find searches as it renders.
            this.find_changed(&[], [id], cx);
        });
        Doc {
            state,
            text,
            blocks: Vec::new(),
            generation: 0,
            _observe: observe,
        }
    }

    /// Brings an entry's document up to its item's text.
    fn sync_text(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.model.entry(id) else {
            return;
        };
        let text = &entry.item.text;
        let needs_doc = matches!(
            entry.item.kind,
            Kind::Text | Kind::Reply | Kind::Message | Kind::Question | Kind::Thinking
        );
        let Some(ui) = self.ui.get_mut(&id) else {
            return;
        };
        if entry.item.kind == Kind::User && ui.text.as_deref() != Some(text.as_str()) {
            ui.text = Some(text.clone().into());
        }
        if plain_text(entry.item.kind) {
            ui.lines = height::hard_lines(text);
        }
        (ui.small, ui.labeled) = text_look(&entry.item, self.model.filter());
        ui.images = entry.item.images.len();
        let Some(doc) = ui.doc.as_mut() else {
            if needs_doc {
                let text = text.clone();
                let doc = self.new_doc(id, text, cx);
                if let Some(ui) = self.ui.get_mut(&id) {
                    ui.doc = Some(doc);
                }
                self.sync_blocks(id, cx);
            }
            return;
        };
        if *text == doc.text {
            return;
        }
        if let Some(delta) = text.strip_prefix(doc.text.as_str()) {
            let delta = delta.to_string();
            doc.text.push_str(&delta);
            doc.state.update(cx, |state, cx| state.push_str(&delta, cx));
            self.streaming.insert(id);
        } else if text.trim() == doc.text.trim() {
            // The feed ends a streamed reply with its text trimmed: the
            // document keeps its blocks (and the reader's selection).
        } else {
            doc.text = text.clone();
            let text = text.clone();
            doc.state.update(cx, |state, cx| state.set_text(&text, cx));
        }
    }

    /// Brings an entry's block views up to its document's latest parse.
    /// Returns whether its rows changed.
    fn sync_blocks(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.ui.get_mut(&id).and_then(|ui| ui.doc.as_mut()) else {
            return false;
        };
        let blocks = doc.state.read(cx).blocks();
        let kept = doc
            .blocks
            .iter()
            .zip(&blocks)
            .take_while(|(row, block)| row.id == block.id())
            .count();
        let dropped = doc.blocks.len() > kept;
        if dropped {
            doc.blocks.truncate(kept);
            doc.generation += 1;
        }
        // The last block grows while text streams in.
        let mut grown = Vec::new();
        for (ix, (row, block)) in doc
            .blocks
            .iter_mut()
            .zip(&blocks)
            .enumerate()
            .skip(kept.saturating_sub(1))
        {
            let range = block.source_range();
            if row.range == range && row.content == *block.content() {
                continue;
            }
            row.range = range;
            row.content = block.content().clone();
            row.code_lines = code_lines(&doc.text, &row.range, &row.content);
            (row.facts, row.lines) = block_facts(&doc.text, &row.range, &row.content);
            grown.push(ix);
        }
        let added = blocks.len() > kept;
        let text = &doc.text;
        doc.blocks.extend(blocks[kept..].iter().map(|block| {
            let range = block.source_range();
            let content = block.content().clone();
            let (facts, lines) = block_facts(text, &range, &content);
            Block {
                id: block.id(),
                view: None,
                drawn: 0,
                code_lines: code_lines(text, &range, &content),
                facts,
                lines,
                content,
                range,
            }
        }));
        self.grown
            .extend(grown.into_iter().map(|block| (id, block)));
        dropped || added
    }

    /// Has the list count the new height of the blocks whose text grew,
    /// off screen too, rather than the height it measured before. (On
    /// screen, it measures them again as it draws them.)
    fn remeasure_grown(&mut self) {
        for (id, block) in std::mem::take(&mut self.grown) {
            let row = self.rows.iter().rposition(|row| {
                matches!(row.key, RowKey::Block { id: row_id, block: row_block, .. }
                    if row_id == id && row_block == block)
            });
            if let Some(ix) = row {
                self.list.remeasure_row(ix);
            }
        }
    }

    /// Has the list count the new height of the rows of the entry `id`, a
    /// call whose output came or a message whose text changed. (A text's
    /// blocks are counted as they're parsed, by [`Self::remeasure_grown`].)
    fn remeasure_entry(&mut self, id: u64) {
        let has_doc = self.ui.get(&id).is_none_or(|ui| ui.doc.is_some());
        if has_doc {
            return;
        }
        for ix in 0..self.rows.len() {
            let key = self.rows[ix].key;
            if key.entry() == id && !matches!(key, RowKey::Block { .. }) {
                self.list.remeasure_row(ix);
            }
        }
    }

    /// The view of block `block` of the entry `id`'s text, made now if its
    /// row is drawn for the first time.
    fn block_view(
        &mut self,
        id: u64,
        block: usize,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TextViewState>> {
        let frame = self.renders;
        let doc = self.ui.get_mut(&id)?.doc.as_mut()?;
        let state = doc.state.clone();
        let row = doc.blocks.get_mut(block)?;
        row.drawn = frame;
        if let Some(view) = &row.view {
            return Some(view.clone());
        }
        self.views_made += 1;
        let view = cx.new(|cx| TextViewState::block_range(&state, block..block + 1, cx));
        row.view = Some(view.clone());
        // Drawn for the first time while a find goes on: its matches show.
        self.highlight_block(id, block, &view, cx);
        Some(view)
    }

    /// Makes the handles of the plain runs the row `key` draws, the first
    /// time it is drawn, and notes that they are drawn this frame.
    fn run_handles(&mut self, row: Row, cx: &mut Context<Self>) {
        let key = row.key;
        use find::Place;
        let mut places = [None, None, None];
        match key {
            RowKey::User(_) | RowKey::Notice(_) | RowKey::Output(_) => {
                places[0] = Some(Place::Text);
            }
            RowKey::Block {
                block,
                source: true,
                ..
            } => places[0] = Some(Place::Source(block)),
            // A call's details, while they show.
            RowKey::Call(_) if self.row_expanded(row) == Some(true) => {
                places = [
                    Some(Place::Parameters),
                    Some(Place::Code),
                    Some(Place::Output),
                ];
            }
            RowKey::Group(first)
                if self.row_expanded(row) == Some(true)
                    && self.quiet.get(&first).is_some_and(|row| !row.merged) =>
            {
                places = [
                    Some(Place::Parameters),
                    Some(Place::Code),
                    Some(Place::Output),
                ];
            }
            RowKey::Question(_) => {}
            _ => return,
        }
        let frame = self.renders;
        // A card of questions has a run for each question's text and what
        // became of it, and one for each answer given in the answer panel.
        let questions: Vec<Place> = match key {
            RowKey::Question(id) => self
                .model
                .entry(id)
                .and_then(|entry| entry.item.questions.as_ref())
                .into_iter()
                .flatten()
                .enumerate()
                .flat_map(|(n, question)| {
                    let answered = crate::questions::answer(&question.state).is_some();
                    let outcome = crate::questions::record_outcome(&question.state).is_some();
                    [
                        Some(Place::Question(n, find::QuestionPart::Words)),
                        outcome.then_some(Place::Question(n, find::QuestionPart::Outcome)),
                        answered.then_some(Place::Answer(n)),
                    ]
                })
                .flatten()
                .collect(),
            _ => Vec::new(),
        };
        let Some(ui) = self.ui.get_mut(&key.entry()) else {
            return;
        };
        // (The texts of an output's row and of a call's details are drawn
        // broken where their lines are long.)
        let broken = |place: Place| match place {
            Place::Text => matches!(key, RowKey::Output(_)),
            _ => matches!(key, RowKey::Call(_) | RowKey::Group(_)),
        };
        let places = places.into_iter().flatten().chain(questions);
        for place in places {
            let run = ui.runs.entry(place).or_insert_with(|| {
                self.runs_made += 1;
                let handle = TextSelectionHandle::new("", cx);
                let copy = broken(place).then(|| wrap::copy_source(&handle, cx));
                Run {
                    handle,
                    drawn: frame,
                    text: SharedString::default(),
                    copy,
                }
            });
            run.drawn = frame;
        }
    }

    /// Gives the handles of the plain runs a row drew the texts they drew,
    /// which a selection that covers a run copies while it isn't drawn.
    fn keep_run_texts(&mut self, texts: Vec<(u64, find::Place, SharedString)>, cx: &mut App) {
        for (entry, place, text) in texts {
            let Some(run) = self
                .ui
                .get_mut(&entry)
                .and_then(|ui| ui.runs.get_mut(&place))
            else {
                continue;
            };
            if run.text != text {
                run.handle.set_fallback_copy_text(text.as_ref(), cx);
                run.text = text;
            }
        }
    }

    /// The handle of the run `place` of the entry `id`, once its row has
    /// been drawn.
    fn run_handle(&self, id: u64, place: find::Place) -> Option<TextSelectionHandle> {
        let run = self.ui.get(&id)?.runs.get(&place)?;
        Some(run.handle.clone())
    }

    /// Lets go of the handles of the plain runs drawn longest ago, past
    /// [`BLOCK_VIEWS`], and of the texts they hold, unless the selection
    /// covers them. A row drawn again gets new ones.
    fn release_runs(&mut self, cx: &App) {
        self.runs_made = 0;
        let mut frames: Vec<usize> = self
            .ui
            .values()
            .flat_map(|ui| ui.runs.values())
            .map(|run| run.drawn)
            .collect();
        if frames.len() <= BLOCK_VIEWS {
            return;
        }
        frames.sort_unstable();
        let kept_from = frames[frames.len() - BLOCK_VIEWS].min(self.renders.saturating_sub(1));
        for ui in self.ui.values_mut() {
            ui.runs.retain(|_, run| {
                run.drawn >= kept_from
                    || run.handle.snapshot(cx).is_some()
                    || run.handle.has_local_selection(cx)
            });
        }
    }

    /// Lets go of the views of the blocks drawn longest ago, past
    /// [`BLOCK_VIEWS`], and of the layouts they hold. A row drawn again
    /// gets a new view, made from its document's parse.
    fn release_block_views(&mut self) {
        self.views_made = 0;
        let blocks = || {
            self.ui
                .values()
                .filter_map(|ui| ui.doc.as_ref())
                .flat_map(|doc| &doc.blocks)
                .filter(|block| block.view.is_some())
        };
        let mut frames: Vec<usize> = blocks().map(|block| block.drawn).collect();
        if frames.len() <= BLOCK_VIEWS {
            return;
        }
        frames.sort_unstable();
        // Those of the last frames stay, whatever their number.
        let kept_from = frames[frames.len() - BLOCK_VIEWS].min(self.renders.saturating_sub(1));
        for (id, ui) in &mut self.ui {
            let Some(doc) = ui.doc.as_mut() else {
                continue;
            };
            for (ix, block) in doc.blocks.iter_mut().enumerate() {
                if block.drawn < kept_from && block.view.take().is_some() {
                    // What a find kept of the view goes with it.
                    if let Some(find) = self.find.as_mut() {
                        find.view_released(*id, ix);
                    }
                }
            }
        }
    }

    /// Rebuilds the rows from the model, and tells the list what changed.
    /// Rows in both keep their place and measured height, so the reader's
    /// row stays where it is. Where it went (folded into a group, shown as
    /// source), the row that took its entry's place does.
    fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            self.rows_made += 1;
        }
        self.working = self.working_after(cx);
        let render_markdown = self.settings.render_markdown;
        let show_source = self.show_source;
        let ui = &self.ui;
        let blocks = |id: u64| {
            ui.get(&id)
                .and_then(|ui| ui.doc.as_ref())
                .map_or((0, 0), |doc| (doc.blocks.len(), doc.generation))
        };
        let expanded = |id: u64| ui.get(&id).and_then(|ui| ui.expanded);
        let group_open = |id: u64| ui.get(&id).and_then(|ui| ui.group_open);
        let sealed = |id: u64| self.sealed.contains(&id);
        let count_open = |id: u64| self.counts_open.contains(&id);
        let text_system = OnceCell::new();
        let thought_fits = |id: u64| self.thought_fits(id, &text_system, cx);
        let source =
            |id: u64| !render_markdown || (ui.get(&id).is_some_and(|ui| ui.flipped) != show_source);
        let laid = model::rows(
            &self.model,
            &Layout {
                view: self.settings.view,
                expand_thinking: self.settings.expand_thinking,
                blocks: &blocks,
                expanded: &expanded,
                group_open: &group_open,
                sealed: &sealed,
                count_open: &count_open,
                source: &source,
                thought_fits: &thought_fits,
                first: self.loaded_from,
                working: self.working,
            },
        );
        // The rows whose words or calls changed, which the find reads again.
        let old = std::mem::replace(&mut self.quiet, laid.quiet);
        self.quiet_changed.extend(
            self.quiet
                .iter()
                .filter(|(first, row)| old.get(first) != Some(row))
                .map(|(first, _)| *first)
                .chain(
                    old.keys()
                        .filter(|first| !self.quiet.contains_key(first))
                        .copied(),
                ),
        );
        self.quiet_of = self
            .quiet
            .iter()
            .flat_map(|(first, row)| row.members.iter().map(|member| (*member, *first)))
            .collect();
        self.counts = laid.counts;
        self.seen_quiet = laid.seen_quiet;
        self.thought_lines = laid.thought_lines;
        self.rows_for = self.laid_out_for();
        let rows = laid.rows;
        // The reader's place, unless they follow the end.
        let anchor = (!self.list.is_following())
            .then(|| {
                let top = self.list.top();
                self.rows
                    .get(top.item_ix)
                    .map(|row| (row.key, top.offset_in_item))
            })
            .flatten();
        self.shows_working = model::shows_working(&rows);
        let old = std::mem::take(&mut self.rows);
        let (changes, kept) = model::row_changes(&old, &rows);
        for (range, count) in changes.iter().rev() {
            self.list.splice(range.clone(), *count);
        }
        // Rows kept whose space above changed.
        for &(old_ix, new_ix) in &kept {
            if old[old_ix].gap != rows[new_ix].gap {
                self.list.remeasure_row(new_ix);
            }
        }
        // "Working…" and the notes waiting at the end aren't output, which
        // the marker counts.
        let working = |row: &Row| matches!(row.key, RowKey::Working(_));
        let aside = |row: &Row| {
            working(row)
                || matches!(row.key, RowKey::User(id)
                    if self.model.entry(id).is_some_and(|entry| entry.item.pending))
        };
        let core_rows = rows
            .iter()
            .rposition(|row| !aside(row))
            .map_or(0, |ix| ix + 1);
        self.core_rows = core_rows;
        self.rows = rows;
        // A row gone from under the pointer never says that the pointer
        // left it.
        if let Some(key) = self.hovered_row
            && !self.rows.iter().any(|row| row.key == key)
        {
            self.hovered_row = None;
        }
        if let Some((key, offset)) = anchor
            && let Some((ix, offset)) = self.place_of(key, offset)
        {
            self.list.scroll_to(ix, offset);
        }
        self.remeasure_grown();
    }

    /// The row on the top row of the screen as the last frame drew it, and
    /// how far into it the top edge is.
    fn top_row(&self) -> Option<(RowKey, Pixels)> {
        let top = self.list.top();
        self.rows
            .get(top.item_ix)
            .map(|row| (row.key, top.offset_in_item))
    }

    /// Ends the block a view switch kept where the reader scrolled since, or
    /// the lines moved from where the switch put them, as they do while the
    /// view follows. The place a switch put them is the first one drawn
    /// with no moves left to make.
    fn check_view_anchor(&mut self) {
        if self.list.take_reader_moved() {
            self.view_anchor = None;
        }
        if self.list.moves_waiting() {
            return;
        }
        let top = self.top_row();
        if let Some(anchor) = &mut self.view_anchor {
            match anchor.left {
                None => anchor.left = top,
                Some(left) if Some(left) != top && anchor.cap.is_none() => self.view_anchor = None,
                Some(_) => {}
            }
        }
    }

    /// Where the row `key` is now, `offset` into it. That is the row
    /// itself, the same block of its text shown another way, the first row
    /// of its entry, or else the row that stands for its entry now (a Quiet
    /// row of calls), from its top.
    fn place_of(&self, key: RowKey, offset: Pixels) -> Option<(usize, Pixels)> {
        if let Some(ix) = self.rows.iter().position(|row| row.key == key) {
            return Some((ix, offset));
        }
        if let RowKey::Block { id, block, .. } = key
            && let Some(ix) = self.rows.iter().position(|row| {
                matches!(row.key, RowKey::Block { id: row_id, block: row_block, .. }
                    if row_id == id && row_block == block)
            })
        {
            return Some((ix, offset));
        }
        // Rows of the same entry in its place, the text of a thought that
        // opened, or the line of one that closed: its first.
        let entry = key.entry();
        if let Some(ix) = self.rows.iter().position(|row| row.key.entry() == entry) {
            return Some((ix, offset));
        }
        let ix = self
            .rows
            .iter()
            .rposition(|row| row.key.entry() <= entry)
            .unwrap_or(0);
        (!self.rows.is_empty()).then_some((ix, px(0.)))
    }

    /// The agent's entry "Working…" follows, while it shows: the agent shown
    /// waits on the model, and no other row says it's busy. Text that
    /// stopped coming [`STALL_MS`] ago counts as waiting, and while text
    /// comes, a timer looks again when it would have stopped that long.
    /// While a call of the agent runs, the rows say whether a line at the
    /// end stands for it ([`model::rows`]).
    fn working_after(&mut self, cx: &mut Context<Self>) -> Option<u64> {
        let after = match self.model.waiting() {
            Waiting::No | Waiting::Call(_) => return None,
            Waiting::Yes(after) => return Some(after),
            Waiting::AfterText(after) => after,
        };
        let quiet = (self.clock)() - self.text_at;
        if quiet >= STALL_MS {
            return Some(after);
        }
        if self.stall.is_none() {
            let wait = Duration::from_millis((STALL_MS - quiet).max(1) as u64);
            self.stall = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    this.stall = None;
                    if this.working_after(cx) != this.working {
                        this.refresh_rows(cx);
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
        None
    }

    /// Draws again as the running times the rows show change.
    fn tick_while_running(&mut self, cx: &mut Context<Self>) {
        let Some(every) = self.next_tick() else {
            self.ticker = None;
            return;
        };
        // A ticker that draws as often already goes on.
        if self.ticker.is_some() && every >= self.tick_every {
            return;
        }
        self.tick_every = every;
        self.ticker = Some(cx.spawn(async move |this, cx| {
            let mut every = every;
            loop {
                cx.background_executor().timer(every).await;
                let next = this
                    .update(cx, |this, cx| {
                        let next = this.next_tick();
                        match next {
                            Some(next) => {
                                this.tick_every = next;
                                cx.notify();
                            }
                            None => this.ticker = None,
                        }
                        next
                    })
                    .ok()
                    .flatten();
                match next {
                    Some(next) => every = next,
                    None => break,
                }
            }
        }));
    }

    /// How long until the rows' times change: a second while a call or a
    /// worker runs, else until the minute of a background job's time turns
    /// or a monitor's "ends in" changes, or `None` when nothing runs.
    fn next_tick(&self) -> Option<Duration> {
        let second = Duration::from_secs(1);
        let workers = self
            .model
            .workers()
            .iter()
            .any(|worker| worker.state.is_active());
        if workers {
            return Some(second);
        }
        let now = (self.clock)();
        let mut next: Option<Duration> = None;
        for entry in self.model.entries() {
            let item = &entry.item;
            if item.status == Some(CallStatus::Running) {
                return Some(second);
            }
            // A call whose row says how long its background job has run:
            // in seconds for its first minute, then in minutes.
            let Some(job) = item.job.as_deref().and_then(|job| self.model.job(job)) else {
                continue;
            };
            if !job.state.is_running() {
                continue;
            }
            let turn = if job.kind == arko::remote::JobKind::Monitor {
                // A monitor's row says when it ends, in minutes.
                let Some(turn) = job
                    .expires_at
                    .and_then(|at| row::monitoring_changes_in(at - now))
                else {
                    continue;
                };
                turn
            } else {
                let ran = (now - job.started_at).max(0);
                if ran < 60_000 {
                    return Some(second);
                }
                Duration::from_millis((60_000 - ran % 60_000) as u64 + 50)
            };
            next = Some(next.map_or(turn, |next| next.min(turn)));
        }
        next
    }

    // ----- what the reader does -----

    /// Rebuilds the rows after the reader opened or closed something, or
    /// their find did, or a thought shows another way in a new width. The
    /// rows that go in show what was there, so they don't count as new.
    fn refresh_rows_after_opening(&mut self, cx: &mut Context<Self>) {
        self.refresh_rows(cx);
    }

    /// The view changed from Full or to it: each thought takes the open
    /// state the reader left it in there. Full keeps its own, as the
    /// terminal and the web page do, so a thought opened in Quiet stays
    /// open there, sealed on its line, whatever Full showed meanwhile.
    fn swap_thoughts_open(&mut self) {
        let model = &self.model;
        let thought = |id: &u64| {
            model
                .entry(*id)
                .is_some_and(|entry| entry.item.kind == Kind::Thinking)
        };
        for (id, ui) in self.ui.iter_mut() {
            if thought(id) {
                std::mem::swap(&mut ui.expanded, &mut ui.expanded_elsewhere);
            }
        }
        for (id, chosen) in self.chosen.iter_mut() {
            if thought(id) {
                std::mem::swap(&mut chosen.expanded, &mut chosen.expanded_elsewhere);
            }
        }
    }

    /// Makes the diff a call's details show, the first time they open.
    fn ensure_diff(&mut self, id: u64, cx: &mut Context<Self>) {
        let diff = self
            .ui
            .get(&id)
            .is_none_or(|ui| ui.diff.is_none())
            .then(|| self.model.entry(id).and_then(row::shown_diff))
            .flatten()
            .map(|diff| cx.new(|cx| DiffViewState::new(diff, cx)));
        if diff.is_some() {
            self.ui.entry(id).or_default().diff = diff;
        }
    }

    /// Keeps the line of the row `key`, whose fold `fold` the reader opened
    /// (`open`) or closed, on its device pixel row, though the space above it
    /// changed from `gap`. The row is where [`Self::place_of`] finds the key
    /// in the rows made again. What is above moves by as much, and the
    /// marker's count takes the row's new height as no news. A fold that a
    /// follower opens keeps the end in view instead, its line no higher than
    /// the top edge, where it caps the view ([`list::RowList::keep_opened`]),
    /// and closing the fold that capped the view goes to the end.
    fn keep_in_place(&mut self, key: RowKey, gap: model::Gap, fold: list::Fold, open: bool) {
        let Some((ix, _)) = self.place_of(key, px(0.)) else {
            return;
        };
        let row = self.rows[ix];
        let rem = self.metrics.as_ref().map_or(16., |m| m.rem);
        let grew = (row::gap_rems(row.gap) - row::gap_rems(gap)) * rem;
        self.kept(ix, px(-grew), fold, open, px(0.));
        self.rebase = Some(row.key);
    }

    /// Keeps row `ix` `by` below where the last frame drew it, as
    /// [`Self::keep_in_place`] says, for its fold `fold` opened (`open`) or
    /// closed, whose control is `line` into the row.
    fn kept(&mut self, ix: usize, by: Pixels, fold: list::Fold, open: bool, line: Pixels) {
        if open {
            self.list.keep_opened(ix, by, fold, line);
            return;
        }
        self.list.keep_top(ix, by);
        // (A fold closed leaves no blank below the end while rows are hidden
        // above. Every line comes down by the blank it would leave.)
        self.list.close_blank();
        if self.list.cap().is_some_and(|cap| cap.fold() == fold) {
            self.list.scroll_to_end();
        }
    }

    /// Whether the entry `id` shows open, a call's details or a thought
    /// whole, as the rows were made ([`model::shows_whole`]).
    fn shown_open(&self, id: u64) -> bool {
        let chosen = self.ui.get(&id).and_then(|ui| ui.expanded);
        let thought = self
            .model
            .entry(id)
            .is_some_and(|entry| entry.item.kind == Kind::Thinking);
        if thought {
            model::shows_whole(
                chosen,
                self.thinking_open_by_default(),
                self.thought_lines.contains(&id),
            )
        } else {
            chosen.unwrap_or(false)
        }
    }

    /// Opens or closes an entry's disclosure, a call's details or a
    /// thought, the other way from how it shows. The line stays where it is
    /// on screen.
    fn toggle(&mut self, id: u64, cx: &mut Context<Self>) {
        self.ensure_diff(id, cx);
        let row = self.rows.iter().position(|row| {
            matches!(row.key, RowKey::Call(entry) | RowKey::Thinking(entry)
                | RowKey::Block { id: entry, .. } if entry == id)
        });
        let before = row.map(|ix| self.rows[ix]);
        let opening = !self.shown_open(id);
        self.ui.entry(id).or_default().expanded = Some(opening);
        // A thought the reader opened on a line of its own stays there as
        // calls come (Quiet).
        let thought = self
            .model
            .entry(id)
            .is_some_and(|entry| entry.item.kind == Kind::Thinking);
        if opening
            && thought
            && before.is_some_and(|row| row.rail == model::Rail::No)
            && self.settings.view != prefs::TranscriptView::Full
        {
            self.sealed.insert(id);
        }
        if let Some(ix) = row {
            self.list.remeasure_row(ix);
        }
        self.refresh_rows_after_opening(cx);
        if let Some(before) = before {
            self.keep_in_place(before.key, before.gap, list::Fold::Entry(id), opening);
        }
        cx.notify();
    }

    /// Whether the Quiet row that starts with the call `first` is open, as
    /// the reader chose.
    fn group_open(&self, first: u64) -> bool {
        self.ui.get(&first).and_then(|ui| ui.group_open) == Some(true)
    }

    /// Closes the open thought `id` once a click on it proves single, the
    /// double-click interval later, so a double-click selects a word in it
    /// and leaves it open.
    fn close_soon(&mut self, id: u64, cx: &mut Context<Self>) {
        let close = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DOUBLE_CLICK).await;
            this.update(cx, |this, cx| {
                this.closing.remove(&id);
                if this.shown_open(id) {
                    this.toggle(id, cx);
                }
            })
            .ok();
        });
        self.closing.insert(id, close);
    }

    /// Opens or closes a Quiet row. Its line stays where it is on screen,
    /// and a row of one call that the reader opened keeps its form as calls
    /// come.
    fn toggle_group(&mut self, first: u64, cx: &mut Context<Self>) {
        let open = self.group_open(first);
        let row = self
            .rows
            .iter()
            .position(|row| row.key == RowKey::Group(first));
        let before = row.map(|ix| self.rows[ix].gap);
        let single = self.quiet.get(&first).is_some_and(|row| !row.merged);
        if single {
            self.ensure_diff(first, cx);
            if !open {
                self.sealed.insert(first);
            }
        }
        self.ui.entry(first).or_default().group_open = Some(!open);
        if let Some(ix) = row {
            self.list.remeasure_row(ix);
        }
        self.refresh_rows_after_opening(cx);
        if let Some(gap) = before {
            self.keep_in_place(RowKey::Group(first), gap, list::Fold::Group(first), !open);
        }
        cx.notify();
    }

    /// Opens or closes a turn's count (Messages). Open, the turn's work
    /// shows under it as Quiet shows it.
    fn toggle_count(&mut self, first: u64, cx: &mut Context<Self>) {
        let row = self
            .rows
            .iter()
            .position(|row| row.key == RowKey::Count(first));
        let before = row.map(|ix| self.rows[ix].gap);
        let open = !self.counts_open.remove(&first);
        if open {
            self.counts_open.insert(first);
        }
        self.refresh_rows_after_opening(cx);
        if let Some(gap) = before {
            self.keep_in_place(RowKey::Count(first), gap, list::Fold::Count(first), open);
        }
        // The find covers what the count shows, or no longer does.
        self.quiet_changed.clear();
        self.find_changed_all(cx);
        cx.notify();
    }

    /// Whether the entry's text shows as its Markdown source because the
    /// reader asked for it, for the entry or for the session. With Markdown
    /// off the text shows as written, which is not the source view.
    fn shows_source(&self, id: u64) -> bool {
        self.settings.render_markdown
            && (self.ui.get(&id).is_some_and(|ui| ui.flipped) != self.show_source)
    }

    /// The session's view of Markdown text changed: every entry shows the
    /// way the session says, whatever the reader chose for it before.
    fn show_source_changed(&mut self, show: bool, cx: &mut Context<Self>) {
        self.show_source = show;
        for ui in self.ui.values_mut() {
            ui.flipped = false;
        }
        self.refresh_rows(cx);
        // A find covers what the rows show now.
        self.find_changed_all(cx);
        cx.notify();
    }

    fn toggle_source(&mut self, id: u64, cx: &mut Context<Self>) {
        let ui = self.ui.entry(id).or_default();
        ui.flipped = !ui.flipped;
        self.refresh_rows(cx);
        if let Some(ix) = self.row_of(id) {
            self.list.keep_top(ix, px(0.));
        }
        self.find_changed(&[], [id], cx);
        cx.notify();
    }

    /// Unfolds the text of `place` of the call `id` in place (`open`), or
    /// folds it to its first lines. Its door keeps its place, as the line
    /// that folds it again, so the rest comes in or goes above it and the
    /// text's end shows with the control that folds it. Every line above
    /// moves by as much, unless the transcript's start would come below the
    /// top edge. A door off the screen keeps nothing, and the row keeps its
    /// top.
    fn unfold(&mut self, id: u64, place: find::Place, open: bool, cx: &mut Context<Self>) {
        let ix = self.row_of_details(id);
        let viewport = self.list.viewport_bounds();
        let shows = self
            .doors
            .borrow()
            .get(&(id, place))
            .is_some_and(|&(frame, door)| {
                frame == self.renders
                    && door.bottom() > viewport.top()
                    && door.top() < viewport.bottom()
            });
        let height = |this: &Self, cx: &App| {
            let (Some(ix), Some(metrics)) = (ix, this.metrics.as_ref()) else {
                return 0.;
            };
            this.row_height(this.rows[ix], this.list_width.get(), metrics, cx)
        };
        let before = height(self, cx);
        let ui = self.ui.entry(id).or_default();
        let changed = if open {
            ui.unfolded.insert(place)
        } else {
            ui.unfolded.remove(&place)
        };
        if !changed {
            return;
        }
        // (The colours of all of it go with it.)
        if !open {
            self.coloured.get_mut().remove(&(id, place));
        }
        let Some(ix) = ix else {
            cx.notify();
            return;
        };
        let grew = height(self, cx) - before;
        // (The next row keeps its top where the last frame drew it, and with
        // it everything below the door. Where it wasn't drawn, the row's top
        // goes up by what the row is estimated to grow by. The list's bounds
        // for a row leave out the space above the first one.)
        let rem = self.metrics.as_ref().map_or(16., |m| m.rem);
        let next = self
            .list
            .handle()
            .bounds_for_item(ix + 1)
            .is_some_and(|bounds| bounds.top() + px(rem * list::PADDING) < viewport.bottom());
        self.list.remeasure_row(ix);
        match () {
            _ if !shows => self.list.keep_top(ix, px(0.)),
            _ if next => self.list.keep_top(ix + 1, px(0.)),
            _ => self.list.keep_top(ix, px(-grew)),
        }
        cx.notify();
    }

    /// The row that shows the call `id`'s details: its own, or its Quiet
    /// row's.
    fn row_of_details(&self, id: u64) -> Option<usize> {
        let first = self.quiet_of.get(&id).copied();
        self.rows.iter().position(|row| match row.key {
            RowKey::Call(call) => call == id,
            RowKey::Group(group) => Some(group) == first || group == id,
            _ => false,
        })
    }

    /// Shows the code block `block` of the entry `id` whole, or its first
    /// lines only. Its row keeps its top where it is, and a follower's view
    /// keeps the end in view, the line of "Show all" no higher than the top
    /// edge.
    fn toggle_code(&mut self, id: u64, block: usize, cx: &mut Context<Self>) {
        let ui = self.ui.entry(id).or_default();
        let open = !ui.uncapped.remove(&block);
        if open {
            ui.uncapped.insert(block);
        }
        if let Some(ix) = self.rows.iter().position(|row| {
            matches!(row.key, RowKey::Block { id: row_id, block: row_block, .. }
                if row_id == id && row_block == block)
        }) {
            // (Where its control was, into its row as last drawn. The list's
            // bounds for a row leave out the space above the first one.)
            let rem = self.metrics.as_ref().map_or(16., |m| m.rem);
            let line = self
                .code_controls
                .borrow()
                .get(&(id, block))
                .zip(self.list.handle().bounds_for_item(ix))
                .map_or(px(0.), |(control, row)| {
                    (*control - row.top() - px(rem * list::PADDING)).max(px(0.))
                });
            self.list.remeasure_row(ix);
            self.kept(ix, px(0.), list::Fold::Code(id, block), open, line);
        }
        cx.notify();
    }

    /// The pointer came over the row `key` (of an entry with hover
    /// actions), or left it. The actions show for the entry under the
    /// pointer, and stay a moment after it leaves, so that crossing to
    /// them never hides them.
    fn row_hovered(&mut self, key: RowKey, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered_row = Some(key);
        } else if self.hovered_row == Some(key) {
            self.hovered_row = None;
        } else {
            // The pointer is already over the next row.
            return;
        }
        match self.hovered_row.map(RowKey::entry) {
            Some(entry) => {
                self.hover_grace = None;
                if self.hovered != Some(entry) {
                    self.hovered = Some(entry);
                    cx.notify();
                }
            }
            None => {
                self.hover_grace = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(HOVER_GRACE).await;
                    this.update(cx, |this, cx| {
                        if this.hovered_row.is_none() && this.hovered.take().is_some() {
                            cx.notify();
                        }
                    })
                    .ok();
                }));
            }
        }
    }

    fn open_worker(&mut self, worker: SharedString, cx: &mut Context<Self>) {
        cx.emit(TranscriptEvent::OpenWorker(worker));
    }

    /// Asks to edit, send again or branch (a hover action).
    fn change(&mut self, event: TranscriptEvent, cx: &mut Context<Self>) {
        cx.emit(event);
    }

    /// The row an entry's first row is at.
    fn row_of(&self, id: u64) -> Option<usize> {
        self.rows.iter().position(|row| row.key.entry() == id)
    }

    /// Copies what is selected in the transcript (Mod+C).
    fn copy(&mut self, _: &input::Copy, window: &mut Window, cx: &mut Context<Self>) {
        let text = TextSelection::selected_text(window, cx);
        if text.trim().is_empty() {
            cx.propagate();
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// The text of an entry as its author wrote it, the Markdown source.
    fn source_text(&self, id: u64) -> Option<String> {
        Some(self.model.entry(id)?.item.text.trim().to_string())
    }

    /// The image `id` of the session's store, ready to draw, while the
    /// store keeps it.
    fn image(&self, id: u64) -> Option<Arc<Image>> {
        let lookup = self.images.as_ref()?;
        self.image_copies.borrow_mut().get(id, lookup)
    }

    /// Opens the image viewer on the image `image` of the entry `entry`,
    /// with every image of the conversation to browse, in order. Each is
    /// read from the store as the viewer shows it.
    fn open_image(&mut self, entry: u64, image: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lookup) = self.images.clone() else {
            return;
        };
        let mut items = Vec::new();
        let mut selected = 0;
        for shown in self.model.entries() {
            for image_ref in &shown.item.images {
                if lookup(image_ref.id).is_none() {
                    continue;
                }
                if shown.item.id == entry && image_ref.id == image {
                    selected = items.len();
                }
                let caption = image_caption(&image_ref.label, image_ref.bytes);
                let (id, copies, lookup, cache) = (
                    image_ref.id,
                    self.image_copies.clone(),
                    lookup.clone(),
                    self.image_cache.clone(),
                );
                #[expect(
                    clippy::arc_with_non_send_sync,
                    reason = "GPUI's image sources are Arcs, and GPUI calls them on the UI thread only"
                )]
                let source = ImageSource::Custom(Arc::new(move |window, cx| {
                    let Some(image) = copies.borrow_mut().get(id, &lookup) else {
                        // The store let it go since the viewer opened.
                        return Some(Err(ImageCacheError::Asset("Image not kept".into())));
                    };
                    match LruImageCache::source(&cache, image, None) {
                        ImageSource::Custom(load) => load(window, cx),
                        _ => None,
                    }
                }));
                items.push(ImageViewerItem::new(source).with_caption(caption));
            }
        }
        if !items.is_empty() {
            window.open_image_viewer(items, selected, cx);
        }
    }
}

/// Prepares the code languages answers use most, off the UI thread, once
/// per app: a code block in a language not ready yet shows plain until it
/// is.
fn warm_up_languages(cx: &mut App) {
    struct Warm;
    impl Global for Warm {}
    if cx.has_global::<Warm>() {
        return;
    }
    cx.set_global(Warm);
    gpui_kit::component::highlighter::LanguageRegistry::singleton().warm_up(
        [
            "rust",
            "python",
            "typescript",
            "javascript",
            "json",
            "bash",
            "toml",
            "yaml",
            "markdown",
            "diff",
        ],
        cx,
    );
}

impl Render for TranscriptView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        // The rows of the last frame, before what came since. Where that frame
        // followed the end, the reader has seen them.
        self.take_baseline();
        self.check_view_anchor();
        self.apply_pending(cx);
        if self.load_older(cx) {
            // The rows of older entries go above the reader: nothing moves.
            window.request_animation_frame();
        }
        #[cfg(test)]
        self.frames.push(self.rows.len());
        if self.views_made >= RELEASE_EVERY {
            self.release_block_views();
        }
        if self.runs_made >= RELEASE_EVERY {
            self.release_runs(cx);
        }
        self.measure_new();
        let marker = self.new_below();
        self.marker_drawn = marker.is_some();
        // Reached by Tab, the transcript shows that it has the focus, with a
        // ring laid over its edge (a border would move the rows). A row the
        // keyboard is on shows its own ring instead.
        let ring = (self.focus_handle.is_focused(window)
            && window.last_input_was_keyboard()
            && self.cursor_index().is_none())
        .then(|| cx.theme().ring);
        // The sizes the heights of rows not drawn yet are estimated with.
        self.measure_heights(window, cx);
        // A thought open by default shows as its line where that holds all
        // of it, which the list's width and the fonts decide. The rows are
        // made again once those are known and when they change.
        if self.thinking_open_by_default()
            && let Some(now) = self.laid_out_for()
            && self.rows_for.as_ref() != Some(&now)
        {
            self.refresh_rows_after_opening(cx);
            // (At another width or text size a follower's end comes to the
            // bottom edge.)
            if self.list.followed() {
                self.list.scroll_to_end();
            }
        }
        self.check_cap();
        // (The list holds the estimates for this frame only.)
        let estimate_view = cx.entity();
        let view = estimate_view.downgrade();
        let rows = list::render(
            "transcript-rows",
            &self.list,
            marker,
            move |ix, window, cx| row::render(&view, ix, window, cx),
            (self.estimates && self.metrics.is_some()).then_some(
                move |ix, width, window: &mut Window, cx: &mut App| {
                    row::estimate(&estimate_view, ix, width, window, cx)
                },
            ),
            window,
            cx,
        );
        let root = div()
            .id("transcript")
            .test_support()
            .role(Role::List)
            .aria_label("Conversation")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle);
        let root = Self::on_row_keys(root, cx);
        image_cache(self.image_cache.clone()).size_full().child(
            root.relative()
                .size_full()
                .on_action(cx.listener(Self::copy))
                .on_action(cx.listener(|this, _: &ScrollPageUp, _, cx| {
                    this.list.scroll_by(-this.list.viewport_height() * PAGE);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &ScrollPageDown, _, cx| {
                    this.list.scroll_by(this.list.viewport_height() * PAGE);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &ScrollToStart, _, cx| {
                    this.list.scroll_to_start();
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &ScrollToLatest, _, cx| {
                    this.scroll_to_end(cx);
                }))
                // A press focuses the transcript, and holds the view until its
                // release, wherever that is.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        if !this.focus_handle.contains_focused(window, cx) {
                            this.focus_handle.focus(window, cx);
                        }
                    }),
                )
                // (Before what the press selects, which the hold compares
                // with what is selected at its release.)
                .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if event.button == MouseButton::Left {
                        let selects = event.click_count > 1 || event.modifiers.shift;
                        this.press(event.position, selects, window, cx);
                    }
                }))
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                    if event.pressed_button == Some(MouseButton::Left) {
                        this.list.drag(event.position);
                    }
                }))
                // (Before the click it ends, which a control in a row may
                // keep to itself, so the hold never outlasts the press.)
                .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    if event.button == MouseButton::Left {
                        this.touching = false;
                        this.release(window, cx);
                    }
                }))
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.release(window, cx)),
                )
                // The list's width, before its rows draw, where they cut
                // their lines. Where the rows depend on it, a new width
                // draws the view again, which makes them again.
                .child({
                    let width = self.list_width.clone();
                    let depends = self.thinking_open_by_default();
                    let view = cx.entity().downgrade();
                    canvas(
                        move |bounds, window, cx| {
                            let new = f32::from(bounds.size.width);
                            if width.replace(new) != new && depends {
                                window.defer(cx, move |_, cx| {
                                    view.update(cx, |_, cx| cx.notify()).ok();
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full()
                })
                .child(rows)
                // Once the list is laid out, a marker drawn for the end where it
                // now shows, or none where it doesn't, draws again.
                .child({
                    let view = cx.entity().downgrade();
                    let list = self.list.handle();
                    let drawn = self.marker_drawn;
                    canvas(
                        move |_, window, cx| {
                            let off = !list.report().end_shows && list.item_count() > 0;
                            if off != drawn {
                                window.defer(cx, move |_, cx| {
                                    view.update(cx, |_, cx| cx.notify()).ok();
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_0()
                })
                // A finger holds the view as the button does, and a long press
                // that selects text reads.
                .child({
                    let view = cx.entity().downgrade();
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, _| touches(view, bounds, window),
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                })
                .children(
                    ring.map(|ring| div().absolute().inset_0().border_1().border_color(ring)),
                ),
        )
    }
}

impl TranscriptView {
    /// Lets go of a cap whose fold no longer shows open, as when it closed
    /// without the reader or left the transcript, so the follower catches up
    /// with the end. In another view the cap holds on the row the follower's
    /// block was put on while its fold is open in its own, and back where the
    /// fold shows it holds on the fold again.
    fn check_cap(&mut self) {
        let Some(cap) = self.list.cap() else {
            return;
        };
        let fold = cap.fold();
        let now = match cap {
            _ if self.fold_shows(fold) => Some(list::Cap::Fold(fold)),
            list::Cap::Block { key, .. }
                if self.fold_open(fold) && self.rows.iter().any(|row| row.key == key) =>
            {
                Some(cap)
            }
            _ => None,
        };
        if now != Some(cap) {
            self.list.set_cap(now);
        }
    }

    /// The cap of a follower's block put on the row `key` of another view:
    /// the fold that capped it where it shows there, else the row while the
    /// fold is open in its own view, else none.
    fn cap_on_row(&self, cap: list::Cap, key: Option<RowKey>) -> Option<list::Cap> {
        let fold = cap.fold();
        if self.fold_shows(fold) {
            return Some(list::Cap::Fold(fold));
        }
        let key = key.filter(|_| self.fold_open(fold))?;
        Some(list::Cap::Block { key, by: fold })
    }

    /// Whether the reader holds the fold `fold` open in its own view, of an
    /// entry the transcript still has. A thought keeps its state in the
    /// views of the other kind (Full or the rest) apart.
    fn fold_open(&self, fold: list::Fold) -> bool {
        let elsewhere = |id: u64| {
            self.ui
                .get(&id)
                .is_some_and(|ui| ui.expanded_elsewhere == Some(true))
                && self.model.entry(id).is_some()
        };
        match fold {
            list::Fold::Entry(id) => self.fold_open_here(fold) || elsewhere(id),
            _ => self.fold_open_here(fold),
        }
    }

    /// Whether the reader holds the fold `fold` open in the view showing,
    /// of an entry the transcript still has.
    fn fold_open_here(&self, fold: list::Fold) -> bool {
        let ui = |id: u64| self.ui.get(&id).filter(|_| self.model.entry(id).is_some());
        match fold {
            list::Fold::Entry(id) => ui(id).is_some_and(|ui| ui.expanded == Some(true)),
            list::Fold::Group(first) => ui(first).is_some_and(|ui| ui.group_open == Some(true)),
            list::Fold::Count(first) => {
                self.counts_open.contains(&first) && self.model.entry(first).is_some()
            }
            list::Fold::Code(id, block) => ui(id).is_some_and(|ui| ui.uncapped.contains(&block)),
        }
    }

    /// Whether the fold `fold` shows open in the rows, with its control. A
    /// call's line or a Quiet row that opened only because it cut its words
    /// opens no more at a width where they fit.
    fn fold_shows(&self, fold: list::Fold) -> bool {
        if !self.fold_open_here(fold) {
            return false;
        }
        self.rows.iter().any(|row| match (fold, row.key) {
            (list::Fold::Entry(id), RowKey::Call(call)) => {
                call == id && self.call_opens(id, row.rail != model::Rail::No)
            }
            (list::Fold::Entry(id), RowKey::Thinking(thought)) => thought == id,
            (list::Fold::Entry(id), RowKey::Block { id: entry, .. }) => {
                entry == id
                    && self
                        .model
                        .entry(id)
                        .is_some_and(|entry| entry.item.kind == Kind::Thinking)
            }
            (list::Fold::Entry(id), RowKey::Group(first)) => {
                self.quiet
                    .get(&first)
                    .is_some_and(|row| row.members.contains(&id))
                    && self.group_open(first)
            }
            (list::Fold::Group(first), RowKey::Group(group)) => {
                group == first && self.group_opens(first)
            }
            (list::Fold::Count(first), RowKey::Count(count)) => count == first,
            (
                list::Fold::Code(id, block),
                RowKey::Block {
                    id: entry,
                    block: at,
                    ..
                },
            ) => entry == id && at == block,
            _ => false,
        })
    }
}

/// Holds the transcript `view` in `bounds` while a finger is down on it,
/// once the touch is a gesture whose end comes: a pan, a long press or a
/// drag an element took. A tap holds as a click does. A long press selects
/// by itself. (A touch the platform cancels before it's any of these says
/// nothing of its end, so it never holds.)
fn touches(view: WeakEntity<TranscriptView>, bounds: Bounds<Pixels>, window: &mut Window) {
    let touching = |view: &WeakEntity<TranscriptView>, on: bool, cx: &mut App| {
        view.update(cx, |this, _| this.touching = on).ok();
    };
    window.on_mouse_event({
        let view = view.clone();
        move |event: &TouchDragEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            match event.phase {
                TouchPhase::Started => {
                    touching(&view, bounds.contains(&event.start_position), cx);
                }
                // (An element took the drag, whose end comes.)
                TouchPhase::Moved => {
                    let at = event.start_position;
                    view.update(cx, |this, cx| {
                        if this.touching && !this.list.held() {
                            this.press(at, false, window, cx);
                        }
                    })
                    .ok();
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    touching(&view, false, cx);
                    view.update(cx, |this, cx| this.release(window, cx)).ok();
                }
            }
        }
    });
    window.on_mouse_event({
        let view = view.clone();
        move |event: &LongPressEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            match event.phase {
                TouchPhase::Started if bounds.contains(&event.start_position) => {
                    let at = event.start_position;
                    view.update(cx, |this, cx| this.press(at, true, window, cx))
                        .ok();
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    touching(&view, false, cx);
                    view.update(cx, |this, cx| this.release(window, cx)).ok();
                }
                _ => {}
            }
        }
    });
    window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        match event.touch_phase {
            // (A pan of the finger that touched the transcript.)
            TouchPhase::Started => {
                let at = event.position;
                view.update(cx, |this, cx| {
                    if this.touching && !this.list.held() {
                        this.press(at, false, window, cx);
                    }
                })
                .ok();
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                view.update(cx, |this, cx| {
                    if this.touching {
                        this.touching = false;
                        this.release(window, cx);
                    }
                })
                .ok();
            }
            TouchPhase::Moved => {}
        }
    });
}

/// The block a view switch kept on the top row (rule 9).
#[derive(Clone, Copy, Debug, PartialEq)]
struct ViewAnchor {
    /// The row on the top row as the reader left it.
    key: RowKey,
    /// How far into the row the top edge was.
    offset: Pixels,
    /// The top row and the place in it where the last switch put the lines,
    /// once drawn. The block holds while they stay there.
    left: Option<(RowKey, Pixels)>,
    /// The cap that held a follower on the block, which holds them there
    /// again in the views where its fold keeps the end off the screen. The
    /// block holds then until the reader moves.
    cap: Option<list::Cap>,
}

/// What the last frame that followed the end showed, which the reader has
/// seen. The marker counts what came since.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Baseline {
    /// The newest entry its rows showed, but for "Working…" and the notes
    /// waiting at the end.
    newest: u64,
    /// Its last row of output, by its key, and that row's height then.
    last: Option<(RowKey, Pixels)>,
}

impl TranscriptView {
    /// Takes the rows of the last frame as what the reader has seen, where
    /// that frame followed the end (or none was drawn yet). A fold the reader
    /// toggled in the last row of the one kept changes its height, which is
    /// no news.
    fn take_baseline(&mut self) {
        let core = self.core_rows.min(self.rows.len());
        let last = core.checked_sub(1).and_then(|ix| {
            self.list
                .height(ix)
                .map(|height| (self.rows[ix].key, height))
        });
        if self.list.followed() || self.baseline.is_none() {
            // (Every entry there was, also those a row stands for, such as
            // the calls of a Quiet row, which show when it opens.)
            let newest = self
                .model
                .entries()
                .iter()
                .map(|entry| entry.item.id)
                .max()
                .unwrap_or(0);
            self.baseline = Some(Baseline { newest, last });
            self.rebase = None;
            return;
        }
        // (Once the row is measured at its new height.)
        if let Some(key) = self.rebase
            && let Some(baseline) = self.baseline.as_mut()
            && let Some(ix) = self.rows.iter().position(|row| row.key == key)
            && let Some(height) = self.list.height(ix)
        {
            match baseline.last {
                Some((last, was)) if last == key => {
                    if height != was {
                        baseline.last = Some((key, height));
                        self.rebase = None;
                    }
                }
                _ => self.rebase = None,
            }
        }
    }

    /// Whether row `ix` came after `baseline`, as a row of a newer entry or a
    /// block of the text its last row was a block of, past that block.
    /// "Working…" is no output.
    fn came_after(&self, ix: usize, baseline: &Baseline) -> bool {
        let key = self.rows[ix].key;
        if matches!(key, RowKey::Working(_)) {
            return false;
        }
        match (key, baseline.last) {
            (
                RowKey::Block { id, block, .. },
                Some((
                    RowKey::Block {
                        id: last,
                        block: was,
                        ..
                    },
                    _,
                )),
            ) if id == last => block > was,
            _ => key.entry() > baseline.newest,
        }
    }

    /// Has the rows that came since the last frame that followed measured in
    /// the next frame, wherever they are, so the marker counts them from
    /// their heights and not from estimates.
    fn measure_new(&self) {
        let Some(baseline) = self.baseline else {
            return;
        };
        if self.list.followed() {
            return;
        }
        if let Some(first) = (0..self.rows.len()).find(|&ix| self.came_after(ix, &baseline)) {
            self.list.measure(first..self.rows.len());
        }
    }

    /// What the marker says while the end is off the screen, the lines of
    /// output below the bottom edge that came since the last frame that
    /// followed, rounded up, from the rows measured as they came.
    fn new_below(&self) -> Option<list::Marker> {
        if self.rows.is_empty() || self.list.end_shows() {
            return None;
        }
        let baseline = self.baseline?;
        let mut came = px(0.);
        for ix in 0..self.rows.len() {
            if self.came_after(ix, &baseline) {
                came += self.list.height(ix).unwrap_or_default();
            }
        }
        if let Some((key, height)) = baseline.last
            && let Some(ix) = self.rows.iter().position(|row| row.key == key)
            && let Some(now) = self.list.height(ix)
        {
            came += (now - height).max(px(0.));
        }
        let line = self.metrics.as_ref().map_or(24., |metrics| metrics.line);
        let new = came.min(self.list.below().max(px(0.)));
        let lines = (f32::from(new) / line).ceil() as usize;
        Some(if lines > 0 {
            list::Marker::New(lines)
        } else {
            list::Marker::End
        })
    }

    /// The lines the marker counts, with none where it shows "end" or
    /// doesn't show (tests).
    #[cfg(test)]
    pub(crate) fn new_lines(&self) -> usize {
        match self.new_below() {
            Some(list::Marker::New(lines)) => lines,
            _ => 0,
        }
    }

    /// The plain text of the part `place` of the entry `entry`, in a row,
    /// in the window's selection with the rest of the transcript's text. It
    /// stays in a selection while its row isn't drawn.
    fn selectable(
        &self,
        id: impl Into<ElementId>,
        entry: u64,
        place: find::Place,
        text: impl Into<SharedString>,
    ) -> SelectableText {
        let text = text.into();
        let run = match self.run_handle(entry, place) {
            Some(handle) => {
                self.drawn_runs
                    .borrow_mut()
                    .push((entry, place, text.clone()));
                SelectableText::with_handle(id, handle, text)
            }
            None => SelectableText::new(id, text),
        };
        run.document_position(self.document, self.selection_position(place))
    }

    /// The text `text` of the part `place` of the entry `entry`, drawn as
    /// `plan` breaks it, with `highlights` (in the drawn text) painted on
    /// it, in the window's selection as [`Self::selectable`] puts it, its
    /// copies taking `text`.
    fn soft_text(
        &self,
        id: impl Into<ElementId>,
        entry: u64,
        place: find::Place,
        text: SharedString,
        plan: Rc<wrap::Plan>,
        highlights: Vec<(Range<usize>, HighlightStyle)>,
    ) -> wrap::SoftText {
        let run = self.ui.get(&entry).and_then(|ui| ui.runs.get(&place));
        let (handle, copied) = match run {
            Some(run) => {
                self.drawn_runs
                    .borrow_mut()
                    .push((entry, place, text.clone()));
                let copied = run.copy.as_ref().map(|(copied, _)| copied.clone());
                (Some(run.handle.clone()), copied)
            }
            None => (None, None),
        };
        let position = (self.document, self.selection_position(place));
        wrap::SoftText::new(id, handle, Some(position), text, plan, highlights, copied)
    }

    /// The code font's widths, measured for the theme's code font.
    fn widths(&self, cx: &App) -> std::cell::RefMut<'_, wrap::Widths> {
        let theme = cx.theme();
        let (family, features, size) = (
            &theme.mono_font_family,
            &theme.mono_font_features,
            theme.mono_font_size,
        );
        let mut widths = self.widths.borrow_mut();
        if !widths
            .as_ref()
            .is_some_and(|widths| widths.are_for(family, features, size))
        {
            *widths = Some(wrap::Widths::new(
                family.clone(),
                features.clone(),
                size,
                cx,
            ));
            self.plans.borrow_mut().clear();
        }
        std::cell::RefMut::map(widths, |widths| widths.as_mut().unwrap())
    }

    /// The plan of the text `text` of the part `place` of the entry
    /// `entry`, broken to `width` pixels, a file's lines numbered `numbers`
    /// wide, or as it is where `width` isn't known yet.
    fn plan(
        &self,
        entry: u64,
        place: find::Place,
        text: &SharedString,
        width: Option<f32>,
        numbers: usize,
        cx: &App,
    ) -> Rc<wrap::Plan> {
        let Some(width) = width else {
            return Rc::new(wrap::Plan::unbroken(text));
        };
        let mut widths = self.widths(cx);
        let mut plans = self.plans.borrow_mut();
        let frame = self.renders;
        if let Some(planned) = plans.get_mut(&(entry, place))
            && planned.width == width
            && planned.numbers == numbers
            && planned.source == *text
        {
            planned.used = frame;
            return planned.plan.clone();
        }
        let plan = Rc::new(wrap::Plan::new(text, width, numbers, &mut |c| {
            widths.of_cluster(c)
        }));
        if plans.len() >= PLANS
            && !plans.contains_key(&(entry, place))
            && let Some(oldest) = plans
                .iter()
                .min_by_key(|(_, planned)| planned.used)
                .map(|(key, _)| *key)
        {
            plans.remove(&oldest);
        }
        plans.insert(
            (entry, place),
            Planned {
                source: text.clone(),
                width,
                numbers,
                plan: plan.clone(),
                used: frame,
            },
        );
        plan
    }

    /// The rows the text `text` of the part `place` of the entry `entry`
    /// draws, broken to `width` ([`Self::plan`]).
    fn soft_rows(
        &self,
        entry: u64,
        place: find::Place,
        text: &str,
        width: f32,
        numbers: usize,
        cx: &App,
    ) -> usize {
        if let Some(planned) = self.plans.borrow().get(&(entry, place))
            && planned.width == width
            && planned.numbers == numbers
            && planned.source == text
        {
            return planned.plan.rows;
        }
        let mut widths = self.widths(cx);
        wrap::rows(text, width, numbers, &mut |c| widths.of_cluster(c))
    }

    /// The rows the monospaced `text` takes as GPUI wraps it in `width`
    /// pixels, in the code font.
    fn mono_rows(&self, text: &str, width: f32, cx: &App) -> usize {
        let mut widths = self.widths(cx);
        height::mono_rows(text, width, &mut |c| widths.of(c))
    }

    /// Where line `n` of what a code run's calls did, in the row being
    /// drawn, is in the transcript's document for the window's selection,
    /// between its code and its output.
    fn line_position(&self, n: usize) -> u64 {
        self.drawing_row.get() as u64 * PARTS + (3 + n as u64).min(PARTS - 3)
    }

    /// Where the part `place` of the row being drawn is in the transcript's
    /// document for the window's selection. Positions rise in reading order,
    /// by row, then by part of a call's details. They come from the rows'
    /// indexes, which stay small, since the kit places an end of the
    /// selection that isn't drawn as many pixels past the drawn text.
    fn selection_position(&self, place: find::Place) -> u64 {
        use find::Place;
        let part = match place {
            Place::Parameters => 1,
            Place::Code => 2,
            // (The lines of the calls, each a part, come between.)
            Place::Calls => 3,
            Place::Output => PARTS - 2,
            // A card's questions, in order (an agent asks a few at a time),
            // each with what became of it, then their answers in the bubble
            // under it.
            Place::Question(n, part) => {
                let outcome = u64::from(part == find::QuestionPart::Outcome);
                (2 * n as u64 + outcome).min(PARTS / 2 - 1)
            }
            Place::Answer(n) => (PARTS / 2 + n as u64).min(PARTS - 1),
            _ => 0,
        };
        self.drawing_row.get() as u64 * PARTS + part
    }
}

/// The parts a row's texts may have in the window's selection, in order.
const PARTS: u64 = 32;

/// "screenshot.png · 240 KB": an image's label and size. A label that
/// already ends with the size says it once. `read_file` and Claude Code's
/// `Read` label an image "path, 240 KB", and round anything under 1 KB up
/// to "1 KB" where this says its bytes.
fn image_caption(label: &str, bytes: usize) -> String {
    let rounded = if bytes < 1_048_576 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.)
    };
    let size = if bytes < 1024 {
        format!("{bytes} B")
    } else {
        rounded.clone()
    };
    // The size starts a word, so "20 KB" doesn't end "120 KB".
    let ends_with = |size: &str| {
        label
            .strip_suffix(size)
            .is_some_and(|before| !before.ends_with(|c: char| c.is_ascii_digit() || c == '.'))
    };
    if label.is_empty() {
        size
    } else if ends_with(&size) || ends_with(&rounded) {
        label.to_string()
    } else {
        format!("{label} · {size}")
    }
}
