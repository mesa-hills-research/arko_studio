//! The transcript shows a session's feed in the main column for the main
//! agent and in the workers panel for a worker.
//!
//! Each [`TranscriptView`] subscribes directly to the session's [`Feed`]. A
//! background task drains updates into an inbox. The view applies them once
//! per frame when it draws ([`inbox`]). The virtualized list follows new
//! rows while the reader is at the bottom and otherwise keeps the reader's
//! place ([`list`]).
//!
//! Each assistant entry has one Markdown document with a row per top-level
//! block. Even for a long answer, only the blocks on screen need layout.
//! Finished blocks don't need parsing again.
//!
//! Mount the view with [`TranscriptView::cached`] to avoid redrawing it for
//! unrelated changes such as a keystroke in the composer.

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

/// The key context for transcript shortcuts.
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

/// The View › Show Markdown Source setting. It applies to all windows until
/// the app closes. Readers can still switch individual entries through their
/// menus.
#[derive(Default)]
pub(crate) struct ShowSource(bool);

impl Global for ShowSource {}

/// Returns whether the app displays Markdown source by default.
pub fn show_source(cx: &App) -> bool {
    cx.try_global::<ShowSource>().is_some_and(|show| show.0)
}

/// Turns source view on or off for all transcripts in every window. The new
/// setting overrides earlier choices for individual entries.
pub fn set_show_source(show: bool, cx: &mut App) {
    cx.set_global(ShowSource(show));
}

/// Initializes shared transcript settings and menus before the first window
/// opens.
pub fn init(cx: &mut App) {
    cx.set_global(ShowSource(false));
    menu::init(cx);
}

/// The fraction of a screen scrolled by Page Up and Page Down. A few lines
/// remain visible.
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

/// The maximum bytes of encoded image data kept ready for the image cache.
/// The transcript retains the most recently drawn images from the session
/// store.
const IMAGE_COPIES: usize = 32 * 1024 * 1024;

/// The number of recently drawn block views to keep. A few screens' worth
/// lets the reader scroll back a short way without rebuilding them.
const BLOCK_VIEWS: usize = 200;

/// How many views are made between two looks for views to let go.
const RELEASE_EVERY: usize = 50;

/// The number of recent entries prepared when a session opens or the
/// conversation changes. The reader sees the end immediately. Earlier
/// entries load a few at a time.
const FIRST_ENTRIES: usize = 200;
/// The number of older entries prepared per frame after the first. Each
/// takes at most one Markdown parse to keep the frame well under 16 ms.
const ENTRIES_PER_FRAME: usize = 100;

/// The delay in milliseconds before "Working…" appears below stalled text.
/// The model may be writing a call that won't appear until it's complete.
const STALL_MS: i64 = 2000;

/// Requests from the transcript to surrounding views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptEvent {
    /// A request to show a worker in the workers panel after the reader
    /// opens its card.
    OpenWorker(SharedString),
    /// Edit the user's message, by its item.
    Edit(u64),
    /// Send the user's last message again for a new reply.
    Regenerate,
    /// A request to branch into a new session with the conversation up to
    /// but excluding the specified user message.
    Branch(u64),
    /// The current search status for the Find bar.
    FindStatus(FindStatus),
    /// A request to return focus to the composer after Esc on a row.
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
    /// The fonts, sizes, and zoom used to calculate all row heights.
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

/// The Markdown document for an entry and a row view for each top-level
/// block.
struct Doc {
    state: Entity<TextViewState>,
    /// The exact text passed to the document. Block source ranges index this
    /// text.
    text: String,
    blocks: Vec<Block>,
    /// Changes when blocks are dropped (the text was replaced), so their
    /// rows are replaced too.
    generation: u32,
    _observe: Subscription,
}

struct Block {
    id: TextBlockId,
    /// The block view. Creating it on first draw avoids building a view for
    /// every block when opening a long session. Unused views eventually
    /// expire ([`BLOCK_VIEWS`]).
    view: Option<Entity<TextViewState>>,
    /// The frame its row was last drawn in.
    drawn: usize,
    content: TextBlockContent,
    range: Option<Range<usize>>,
    /// The lines of its longest code block (one in a list item or a quote
    /// counts), for "Show all N lines".
    code_lines: usize,
    /// Character or line counts for estimating row height in rendered mode
    /// and the character count of each source line for source mode.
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

/// The reader's choices for an entry still in preparation. Its [`EntryUi`]
/// adopts them once ready.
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
    /// Whether the reader expanded a call's details or a thought. `None`
    /// uses the default.
    expanded: Option<bool>,
    /// The thought's expansion state in the other view mode. Full keeps its
    /// own state separate from the other views.
    expanded_elsewhere: Option<bool>,
    /// Whether the reader expanded the Quiet row starting with this call.
    /// The call's own details expand separately.
    group_open: Option<bool>,
    /// Whether the reader chose the opposite of the session's Markdown
    /// setting for this entry. "View source" overrides formatted text and
    /// "View formatted" overrides source view.
    flipped: bool,
    /// Code blocks shown whole, by block index.
    uncapped: HashSet<usize>,
    /// The texts of a call's details the reader unfolded in place.
    unfolded: HashSet<find::Place>,
    /// An edit's diff, made when its details first open.
    diff: Option<Entity<DiffViewState>>,
    /// A user's message, as its row draws it.
    text: Option<SharedString>,
    /// Character counts per line for estimating the height of a message,
    /// notice, or output row.
    lines: Vec<u32>,
    /// Flags for height estimates. Thoughts use small text. A label such as
    /// "Question" or "From …" adds a line above the first block.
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
    /// The last displayed text. A selection covering it copies this text
    /// even when the row is off screen.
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

/// Returns whether entries of `kind` use plain text rows with heights
/// estimated from their lines ([`EntryUi::lines`]).
fn plain_text(kind: Kind) -> bool {
    matches!(kind, Kind::User | Kind::Notice | Kind::Output)
}

/// Returns the current time in Unix milliseconds.
pub type Clock = Rc<dyn Fn() -> i64>;

/// Reads an image's bytes and format by its ID in the session's store.
type ImageLookup = Rc<dyn Fn(u64) -> Option<(Arc<[u8]>, ImageFormat)>>;

/// The most recently drawn images from the session store, up to
/// [`IMAGE_COPIES`] bytes. The image cache expects a GPUI `Image` that owns
/// its bytes. Drawing an image copies it out of the store. The copy expires
/// when other images displace it or the store releases the image.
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

/// The last render and window bounds of each control for expanding long call
/// text, keyed by entry and part.
type Doors = Rc<RefCell<HashMap<(u64, find::Place), (usize, Bounds<Pixels>)>>>;

/// The transcript for the main agent or a worker in one session.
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
    /// Single-call Quiet rows and standalone thoughts opened by the reader.
    /// They keep their form as new calls arrive.
    sealed: HashSet<u64>,
    /// The turns' counts the reader opened (Messages), by their first
    /// calls.
    counts_open: HashSet<u64>,
    list: list::RowList,
    focus_handle: FocusHandle,
    settings: Settings,
    /// The default worker settings. A worker card shows only values that
    /// differ from these defaults.
    usual: crate::workers::Usual,
    /// The window the transcript is in.
    window: WindowId,
    /// A finger touched the transcript, and the touch isn't over yet as far
    /// as the transcript heard.
    touching: bool,
    /// The default Markdown source view for the session ([`ShowSource`]).
    /// Readers can override it for individual entries
    /// ([`EntryUi::flipped`]).
    show_source: bool,
    /// The calls running that can move to the background, by item, as the
    /// session's status says.
    movable: HashSet<u64>,
    /// The entry whose hover actions show.
    hovered: Option<u64>,
    /// The last row with hover actions that the pointer entered. A row that
    /// scrolls out from under the pointer doesn't receive a pointer leave
    /// event.
    hovered_row: Option<RowKey>,
    /// Hides the hover actions a moment after the pointer left their entry.
    hover_grace: Option<Task<()>>,
    /// The close of each open thought a click was on, by thought. A second
    /// click on it, making a double-click, takes its close away.
    closing: HashMap<u64, Task<()>>,
    /// What the last frame that followed the end showed, from which the
    /// marker counts what came since.
    baseline: Option<Baseline>,
    /// The block kept at the top during a view switch. Switching back
    /// restores the same block.
    view_anchor: Option<ViewAnchor>,
    /// The row whose height changed when the reader toggled a fold. The
    /// marker updates its baseline for that row.
    rebase: Option<RowKey>,
    /// Whether the marker indicates an off-screen end. Each frame checks
    /// this after list layout.
    marker_drawn: bool,
    /// The number of rows before "Working…" and pending notes. New rows are
    /// inserted at this index.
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
    /// The session store for images displayed in transcript items.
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
    /// Entity ID of the shared selection document for all transcript text.
    /// Selections across messages survive scrolling out of view and back.
    document: u64,
    /// The index of the row being drawn. It determines the text's position
    /// in [`Self::document`].
    drawing_row: Cell<usize>,
    /// Text for the plain run handles in the current row by entry and part.
    drawn_runs: RefCell<Vec<(u64, find::Place, SharedString)>>,
    /// Metrics from the previous frame's theme and fonts for estimating row
    /// heights.
    metrics: Option<height::Metrics>,
    /// The list's width, as laid out in this frame before its rows.
    list_width: Rc<Cell<f32>>,
    /// Code font character widths for wrapping monospaced text and the wrap
    /// plans for each entry and part.
    widths: RefCell<Option<wrap::Widths>>,
    plans: RefCell<HashMap<(u64, find::Place), Planned>>,
    /// The first line of each thought measured, and its width as drawn.
    thought_widths: RefCell<HashMap<u64, (String, f32)>>,
    /// The last window position of the top of each "Show all" control by
    /// entry and code block. While following, the control stays at or below
    /// the top edge as the block opens.
    code_controls: Rc<RefCell<HashMap<(u64, usize), Pixels>>>,
    /// The last render and window bounds of each expand control by entry and
    /// part. A control keeps its position when it opens or closes.
    doors: Doors,
    /// Highlighting for long call text by entry and part. The colours are
    /// computed off the window thread.
    coloured: RefCell<HashMap<(u64, find::Place), row::Coloured>>,
    /// The thoughts open by default that the rows show as their line,
    /// since it holds all of each.
    thought_lines: HashSet<u64>,
    /// The list width and fonts used to build the rows, if known.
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
    /// Creates a transcript for the session behind `feed`. The `filter`
    /// selects the agent to display.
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
                // Off-screen rows keep their heights until drawn. A font
                // change invalidates those heights.
                if settings.fonts != this.settings.fonts {
                    this.list.remeasure();
                }
                let full = |view| view == prefs::TranscriptView::Full;
                if full(settings.view) != full(this.settings.view) {
                    this.swap_thoughts_open();
                }
                let switched = settings.view != this.settings.view;
                this.settings = settings;
                // Switching views keeps the top row's block in place.
                // Further switches keep that block while the lines stay
                // where the last switch left them (rule 9). A cap on
                // following preserves both the block and the cap until the
                // reader moves, even across a view where the end is visible.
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

    /// Returns a cached view to mount in the window. It redraws only when
    /// its own content changes, not whenever the surrounding view redraws.
    pub fn cached(this: &Entity<Self>) -> AnyElement {
        this.clone()
            .cached(StyleRefinement::default().size_full())
            .into_any_element()
    }

    pub fn filter(&self) -> &AgentFilter {
        self.model.filter()
    }

    /// Holds the view at `at` on a left button press or long press.
    /// `selects` indicates whether the press selects text by itself.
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

    /// Returns whether a fold opened while following keeps the view above
    /// the end.
    #[doc(hidden)]
    pub fn is_capped(&self) -> bool {
        self.list.cap().is_some()
    }

    /// Returns whether the transcript follows the latest row.
    pub fn is_following(&self, _: &App) -> bool {
        self.list.is_following()
    }

    /// Resumes following with the end at the bottom edge. Handles Esc when
    /// nothing else does.
    pub fn follow_here(&mut self, cx: &mut Context<Self>) {
        self.list.follow_here();
        cx.notify();
    }

    /// Returns the row count for tests and diagnostics.
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Returns the number of times the view has drawn for tests and
    /// measurements.
    pub fn render_count(&self) -> usize {
        self.renders
    }

    /// Returns the ID of the latest editable user message. Alt+↑ in an empty
    /// composer edits that message.
    pub fn last_message(&self) -> Option<u64> {
        self.model.last_message()
    }

    /// Returns the main agent's items in order for export. Omits messages
    /// sent only to keep the prompt cache warm and the replies to those
    /// messages.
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

    /// Returns the displayed user messages as text in order.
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

    /// Returns whether the first messages are missing. The transcript
    /// retains only the latest part of a long conversation. Reopening a
    /// session loads its most recent messages.
    pub fn starts_partway(&self) -> bool {
        self.model.starts_partway()
    }

    /// Returns the reply that Regenerate replaces. This is the main agent's
    /// latest reply after the last user message.
    pub fn last_reply(&self) -> Option<u64> {
        self.model.last_reply()
    }

    /// Returns the entry that offers Regenerate. This is the latest reply or
    /// the last line of a turn that ended without one.
    pub fn regenerate_entry(&self) -> Option<u64> {
        self.last_reply()
            .filter(|reply| self.offers_regenerate(RowKey::Actions(*reply)))
            .or_else(|| self.regenerate_end().map(RowKey::entry))
    }

    /// Returns the text and images of user message `id`.
    pub fn message(&self, id: u64) -> Option<(String, Vec<arko::images::ImageRef>)> {
        let item = &self.model.entry(id)?.item;
        Some((item.text.clone(), item.images.clone()))
    }

    /// Counts the messages an edit to user message `id` would remove.
    /// Includes subsequent user messages and one reply per turn.
    pub fn messages_after(&self, id: u64) -> usize {
        self.model.messages_after(id)
    }

    /// Explains what currently prevents editing, resending, or branching the
    /// conversation, if anything.
    pub fn busy_reason(&self) -> Option<&'static str> {
        self.model.busy_reason()
    }

    /// Returns whether user message `id` can be edited or used to start a
    /// branch.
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

    /// Opens or closes the call count in Messages for the turn starting with
    /// call `item`.
    #[doc(hidden)]
    pub fn set_count_open(&mut self, item: u64, open: bool, cx: &mut Context<Self>) {
        if self.counts_open.contains(&item) != open {
            self.toggle_count(item, cx);
        }
    }

    /// Opens or closes the details for `item`. A call shows its parameters
    /// and output. A thought shows its text. Find opens the row containing
    /// the match.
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

    /// Sets the IDs of running calls that the session status marks as
    /// eligible to move to the background. Their rows offer Move to
    /// background.
    pub fn set_movable(&mut self, movable: &[u64], cx: &mut Context<Self>) {
        if movable.len() == self.movable.len()
            && movable.iter().all(|item| self.movable.contains(item))
        {
            return;
        }
        self.movable = movable.iter().copied().collect();
        cx.notify();
    }

    /// Sets the default model and effort for new workers from the session's
    /// models. A worker card shows the model and effort only when they
    /// differ from the defaults.
    pub fn set_usual(&mut self, usual: &crate::workers::Usual, cx: &mut Context<Self>) {
        if self.usual != *usual {
            self.usual = usual.clone();
            cx.notify();
        }
    }

    /// Displays user attachments and images returned by tools from the
    /// session's image store `images`.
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

    /// Reads images by ID from `lookup` instead of the session store for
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

    /// Enables or disables height estimates for undrawn rows to measure
    /// their effect. With `false`, the list keeps earlier measurements where
    /// available and supplies no height hint for new rows.
    #[doc(hidden)]
    pub fn set_height_estimates(&mut self, on: bool, cx: &mut Context<Self>) {
        self.estimates = on;
        cx.notify();
    }

    /// Opens every call's details and unfolds long text in place as if the
    /// reader had clicked each control. Used for measurements and
    /// screenshots.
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

    /// Uses `clock` instead of the system clock to keep elapsed times fixed
    /// in tests and screenshots.
    #[doc(hidden)]
    pub fn set_clock(&mut self, clock: impl Fn() -> i64 + 'static, cx: &mut Context<Self>) {
        self.clock = Rc::new(clock);
        cx.notify();
    }

    /// Requests a redraw to apply feed updates in the next frame. Discards
    /// irrelevant updates without requesting a frame. The main transcript
    /// receives streaming text from every worker. Drawing on every update
    /// would also redraw the surrounding session view.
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

    /// Applies feed updates received since the last frame and returns
    /// whether anything changed. The frame drawing the transcript already
    /// applies these updates, so requesting another frame would cause a
    /// redundant redraw.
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
        // Only the agent's own text indicates activity. Notes and worker
        // updates don't count.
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
            // Unread notes wait at the end regardless of which entry they
            // followed, so they need to be ready with the last entries.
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
        // Streaming more text needn't rebuild all rows on every frame.
        // Parsing supplies new blocks. Thought lines and row text come
        // directly from their entries.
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

    /// Resets the view for a new snapshot or conversation. Discards the old
    /// rows but keeps the reader's choices for entries still present. This
    /// includes opening a row before the history arrived. The caller
    /// prepares the entries again.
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

    /// Prepares the rows for an entry. Text entries need a Markdown
    /// document.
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
            // The feed trims the finished reply. Keeping the document's
            // blocks preserves the reader's selection.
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

    /// Updates row heights for entry `id` after new call output or a message
    /// edit. [`Self::remeasure_grown`] handles text blocks as they parse.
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
        // A block drawn for the first time during a search needs its matches
        // highlighted.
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

    /// Stores each plain text run's last displayed text in its handle so a
    /// selection can copy the run even while it's off screen.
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
        // Find searches rows again if their words or calls changed.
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
        // The marker counts output. It excludes "Working…" and pending notes
        // at the end.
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

    /// Finds the current position of row `key`. Keeps `offset` within the
    /// same row, the same block in another format, or the first row of the
    /// same entry. Otherwise uses the top of the row now representing that
    /// entry, such as a Quiet group of calls.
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
        // When a thought opens into blocks or closes to one line, the first
        // row for the entry replaces the original row.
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

    /// Returns the entry after which to show "Working…" when the agent is
    /// waiting on the model and no other row indicates activity. Text that
    /// hasn't grown for [`STALL_MS`] counts as a wait. A timer checks again
    /// when the latest text reaches that age.
    ///
    /// For a running call, [`model::rows`] decides whether the last line
    /// represents it.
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

    /// Returns the delay until a displayed time changes, or `None` if
    /// nothing is running. Calls and workers update every second. Otherwise
    /// the next change is a background job's minute boundary or a monitor's
    /// "ends in" update.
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
            // A call row shows elapsed background time in seconds for the
            // first minute and minutes thereafter.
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

    /// Restores each thought's expansion state when switching to or from
    /// Full. Like the terminal and web page, Full keeps its own state. A
    /// thought opened in Quiet stays open on its own line there regardless
    /// of changes in Full.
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

    /// Keeps the line for `key` on the same device pixel row when the reader
    /// opens (`open`) or closes `fold`. After rebuilding the rows,
    /// [`Self::place_of`] locates the line. Rows above it shift to
    /// compensate for the change from `gap`. The marker doesn't count the
    /// new height as new output.
    ///
    /// While following, opening a fold keeps the end visible until the line
    /// reaches the top edge. The fold then caps the view
    /// ([`list::RowList::keep_opened`]). Closing the fold that set the cap
    /// returns to the end.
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

    /// Positions row `ix` at offset `by` below its previous position as in
    /// [`Self::keep_in_place`] when `fold` opens (`open`) or closes. Its
    /// control is `line` pixels below the top of the row.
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

    /// Returns whether entry `id` showed call details or a full thought when
    /// the rows were built (see [`model::shows_whole`]).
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

    /// Toggles the displayed state of a call's details or a thought without
    /// moving the line on screen.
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

    /// Closes thought `id` after the double-click interval if the click was
    /// single. A double-click selects a word and leaves the thought open.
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

    /// Returns whether the reader selected Markdown source for this entry or
    /// the session. Disabling Markdown displays text as written but doesn't
    /// enable source view.
    fn shows_source(&self, id: u64) -> bool {
        self.settings.render_markdown
            && (self.ui.get(&id).is_some_and(|ui| ui.flipped) != self.show_source)
    }

    /// Applies the session's new Markdown setting to all entries, overriding
    /// earlier choices for individual entries.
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

    /// Expands `place` in call `id` inline when `open` is true or collapses
    /// it to the first lines otherwise. The control stays beside the last
    /// visible line. The text above expands or contracts while the control
    /// stays in place.
    ///
    /// Lines above the text move together unless that would bring the
    /// transcript's start below the top edge. If the control is off screen,
    /// the row keeps its top position instead.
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

    /// Returns the row showing details for call `id`, either its own row or
    /// its Quiet group.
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

    /// Asks to edit, send again, or branch (a hover action).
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

/// Prepares the languages used most often in replies once per app off the UI
/// thread. Code blocks stay plain until the language is ready.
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
            // Older rows appear above the reader without shifting the
            // visible text.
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
        // Thoughts that expand by default stay on one line if they fit. The
        // rows are rebuilt once the list width and fonts are known and
        // whenever they change.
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
                // Capture the selection before the press changes it for
                // comparison at release.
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
                // Capture release before a row control can consume the
                // click. The hold must end with the press.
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
                // Rows use the list width to truncate their lines. A width
                // change triggers a redraw before layout of width-dependent
                // rows so the view can rebuild them.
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
    /// Releases the cap so following can resume if the fold closed
    /// automatically or left the transcript. In a view that hides the fold,
    /// the cap stays on the row containing the same block while the fold
    /// remains open in its original view. It returns to the fold when
    /// visible again.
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

    /// Returns the cap for the block on row `key` after a view change. The
    /// cap follows the original fold if visible. Otherwise it stays on the
    /// row while the fold remains open in its own view and clears when it
    /// closes.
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

/// Holds the transcript `view` for a touch in `bounds` once the gesture is
/// certain to send an end event. This includes a pan, a long press, or a drag
/// accepted by an element. A tap holds like a click. A long press selects on
/// its own. Earlier cancellations send no end event, so they must not start
/// a hold.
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
                // An element took the drag and will receive its end.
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
    /// The cap that held the block in view while following. It applies again
    /// in views where the fold keeps the end off screen. The block stays in
    /// place until the reader moves.
    cap: Option<list::Cap>,
}

/// The output visible in the last frame that followed the end. The marker
/// counts new output since that frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Baseline {
    /// Highest entry ID in the model, including entries hidden in groups and
    /// pending notes.
    newest: u64,
    /// Key and measured height of the last output row. This excludes
    /// "Working…" and pending notes at the end.
    last: Option<(RowKey, Pixels)>,
}

impl TranscriptView {
    /// Uses the last frame's rows as the baseline of what the reader has
    /// seen if the frame followed the end or no frame has drawn yet.
    /// Toggling a fold in the last recorded row changes its height without
    /// adding new output.
    fn take_baseline(&mut self) {
        let core = self.core_rows.min(self.rows.len());
        let last = core.checked_sub(1).and_then(|ix| {
            self.list
                .height(ix)
                .map(|height| (self.rows[ix].key, height))
        });
        if self.list.followed() || self.baseline.is_none() {
            // Include every entry, even those represented by a group row
            // such as calls revealed by opening a Quiet row.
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

    /// Returns whether row `ix` belongs to a newer entry than `baseline` or
    /// a later block of the same text as the last baseline row. "Working…"
    /// doesn't count as output.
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

    /// Requests measurements in the next frame for rows added since the view
    /// last followed the end. The marker uses measured heights rather than
    /// estimates even for rows added off screen.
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

    /// Returns the marker for an off-screen end. It counts lines below the
    /// bottom edge that arrived since the last frame that followed the end.
    /// The count rounds up using the row heights measured as the rows
    /// arrived.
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

    /// Returns the marker's line count or zero if the marker is hidden or
    /// shows "end" (tests).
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

    /// Draws `text` from `place` in `entry` with the breaks from `plan`. The
    /// `highlights` use positions in the displayed text. Selection works as
    /// in [`Self::selectable`] and copies the original `text`.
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

    /// Returns the selection document position for line `n` of the nested
    /// calls in the current row. These lines appear between the script and
    /// its output.
    fn line_position(&self, n: usize) -> u64 {
        self.drawing_row.get() as u64 * PARTS + (3 + n as u64).min(PARTS - 3)
    }

    /// Returns the position of `place` in the transcript document for window
    /// selection. Positions increase in reading order by row and then by
    /// part of a call's details. Row indices keep the values small because
    /// the kit uses them as pixel offsets beyond the drawn text for
    /// off-screen selection endpoints.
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

/// Formats the image label and size ("screenshot.png · 240 KB") without
/// repeating a size already in the label. `read_file` and Claude Code's
/// `Read` use "path, 240 KB". They round sizes below 1 KB up to "1 KB"
/// whereas this caption shows the byte count.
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
