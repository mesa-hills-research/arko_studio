//! Tests dictation in the composer. Most tests use a fake microphone and
//! supply events directly to a fake service, so they need neither a model
//! nor a microphone.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use arko::dictation::models::GRANITE;
use arko::dictation::{
    DictationError, DictationEvent, DictationOptions, DictationUpdate, Preparing, Sink,
};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::speech::{AudioFormat, AudioInput, AudioSink, SpeechError, SpeechStatus};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, EntityInputHandler as _, Subscription,
    TestAppContext,
};

use crate::Startup;
use crate::backend::FakeBackend;
use crate::composer::{Composer, ComposerEvent};
use crate::dictation::{Dictation, HOLD, Opened, Service, Speech};
use crate::live::LiveSession;
use crate::prefs::Keymap;
use crate::tests::{act, open, press_mouse, row_of};
use crate::workspace::Workspace;

/// The sample count and completion status of one dictation in the fake
/// service.
#[derive(Default)]
struct Taken {
    samples: usize,
    finished: bool,
    dropped: bool,
}

struct FakeOpened(Rc<RefCell<Taken>>);

impl Opened for FakeOpened {
    fn push(&self, samples: &[f32], rate: u32) {
        assert_eq!(rate, 48_000);
        self.0.borrow_mut().samples += samples.len();
    }

    fn finish(&mut self) {
        self.0.borrow_mut().finished = true;
    }
}

impl Drop for FakeOpened {
    fn drop(&mut self) {
        self.0.borrow_mut().dropped = true;
    }
}

/// A dictation opened by the fake service.
struct Open {
    download: bool,
    /// Whether the request included a session to favour its vocabulary.
    session: bool,
    sink: Sink,
    taken: Rc<RefCell<Taken>>,
}

/// The fake service's model availability, busy state, and dictation
/// requests.
#[derive(Default)]
struct Fake {
    installed: Cell<bool>,
    cleanup_missing: Cell<bool>,
    busy: Cell<bool>,
    opened: RefCell<Vec<Open>>,
}

struct FakeService(Rc<Fake>);

impl Service for FakeService {
    fn open(
        &self,
        options: DictationOptions,
        sink: Sink,
        session: Option<&crate::live::Link>,
    ) -> Result<Box<dyn Opened>, DictationError> {
        let missing = arko::dictation::Download {
            speech: (!self.0.installed.get()).then_some(&GRANITE),
            cleanup: self.0.cleanup_missing.get().then_some(157_673_903),
        };
        if !options.download && (missing.speech.is_some() || missing.cleanup.is_some()) {
            return Err(DictationError::NeedsDownload(missing));
        }
        if self.0.busy.get() {
            return Err(DictationError::Busy);
        }
        let taken = Rc::new(RefCell::new(Taken::default()));
        self.0.opened.borrow_mut().push(Open {
            download: options.download,
            session: session.is_some(),
            sink,
            taken: taken.clone(),
        });
        Ok(Box::new(FakeOpened(taken)))
    }

    fn downloads_without_asking(&self) -> bool {
        false
    }
}

/// A fake microphone that records while the kit holds its subscription.
#[derive(Clone, Default)]
struct FakeMicrophone {
    sink: Rc<RefCell<Option<AudioSink>>>,
    on: Rc<Cell<bool>>,
}

impl AudioInput for FakeMicrophone {
    fn start(
        &self,
        format: AudioFormat,
        sink: AudioSink,
        _: &mut App,
    ) -> Result<Subscription, SpeechError> {
        assert_eq!((format.sample_rate(), format.channels()), (48_000, 1));
        *self.sink.borrow_mut() = Some(sink);
        self.on.set(true);
        let on = self.on.clone();
        Ok(Subscription::new(move || on.set(false)))
    }
}

struct Test {
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    fake: Rc<Fake>,
    microphone: FakeMicrophone,
}

impl Test {
    /// Opens a new session's composer with a fake microphone and service.
    /// `installed` sets whether the speech model is already available.
    fn start(installed: bool, cx: &mut TestAppContext) -> Self {
        let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
        cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
        let fake = Rc::new(Fake::default());
        fake.installed.set(installed);
        let microphone = FakeMicrophone::default();
        cx.update(|cx| {
            cx.set_global(Speech {
                service: Rc::new(FakeService(fake.clone())),
                input: Some(Rc::new(microphone.clone())),
            })
        });
        let (window, workspace) = open(cx, 1300.);
        Self {
            window,
            workspace,
            fake,
            microphone,
        }
    }

    fn composer(&self, cx: &mut TestAppContext) -> Entity<Composer> {
        cx.read(|cx| {
            self.workspace
                .read(cx)
                .session_view()
                .read(cx)
                .composer()
                .clone()
        })
    }

    fn dictation(&self, cx: &mut TestAppContext) -> Entity<Dictation> {
        let composer = self.composer(cx);
        cx.read(|cx| composer.read(cx).dictation().clone())
    }

    fn textarea(&self, cx: &mut TestAppContext) -> Entity<TextareaState> {
        let composer = self.composer(cx);
        cx.read(|cx| composer.read(cx).textarea().clone())
    }

    fn text(&self, cx: &mut TestAppContext) -> String {
        let composer = self.composer(cx);
        cx.read(|cx| composer.read(cx).text(cx))
    }

    /// Returns the tentative text displayed after the caret.
    fn tentative(&self, cx: &mut TestAppContext) -> String {
        let textarea = self.textarea(cx);
        cx.read(|cx| textarea.read(cx).tentative_text().to_string())
    }

    fn status(&self, cx: &mut TestAppContext) -> SpeechStatus {
        let dictation = self.dictation(cx);
        cx.read(|cx| dictation.read(cx).speech().read(cx).status())
    }

    /// Returns the status text beside the dictation button, if any.
    fn words(&self, cx: &mut TestAppContext) -> Option<String> {
        let dictation = self.dictation(cx);
        let words = cx.read(|cx| dictation.read(cx).words().map(|words| words.to_string()));
        act(cx, self.window, |window, _| {
            assert_eq!(
                window.try_find("dictation-words").is_some(),
                words.is_some()
            );
        });
        words
    }

    fn type_text(&self, text: &str, cx: &mut TestAppContext) {
        act(cx, self.window, |window, cx| window.input(text, cx));
    }

    fn click(&self, cx: &mut TestAppContext) {
        press_mouse(cx, self.window, "dictate", true);
        press_mouse(cx, self.window, "dictate", false);
    }

    /// Delivers `event` to dictation `index` in the fake service.
    fn hear(&self, index: usize, event: DictationEvent, cx: &mut TestAppContext) {
        (self.fake.opened.borrow_mut()[index].sink)(DictationUpdate {
            id: index as u64 + 1,
            event,
        });
        cx.run_until_parked();
    }

    fn taken(&self, index: usize) -> Rc<RefCell<Taken>> {
        self.fake.opened.borrow()[index].taken.clone()
    }

    /// Starts the first recording and simulates loading the model and
    /// beginning to listen.
    fn listening(&self, cx: &mut TestAppContext) {
        self.click(cx);
        assert_eq!(self.status(cx), SpeechStatus::Connecting);
        assert!(self.microphone.on.get());
        self.hear(0, DictationEvent::Preparing(Preparing::Loading), cx);
        assert_eq!(self.words(cx).as_deref(), Some("Loading speech model"));
        self.hear(0, DictationEvent::Listening, cx);
        assert_eq!(self.status(cx), SpeechStatus::Recording);
        assert_eq!(self.words(cx), None);
    }

    /// Confirms the download for dictation 0.
    fn start_download(&self, cx: &mut TestAppContext) {
        self.click(cx);
        act(cx, self.window, |window, cx| {
            window.within("dialog").click("ok", cx)
        });
        assert!(self.fake.opened.borrow()[0].download);
    }

    fn notifications(&self, cx: &mut TestAppContext) -> usize {
        cx.update_window(self.window, |_, window, cx| window.notifications(cx).len())
            .unwrap()
    }

    /// Starts another recording and returns its dictation index.
    fn record(&self, cx: &mut TestAppContext) -> usize {
        self.click(cx);
        let index = self.fake.opened.borrow().len() - 1;
        self.hear(index, DictationEvent::Listening, cx);
        assert_eq!(self.status(cx), SpeechStatus::Recording);
        index
    }

    fn press(&self, key: &str, cx: &mut TestAppContext) {
        act(cx, self.window, |window, cx| window.press(key, cx));
    }

    /// Moves the caret or selects a range without changing the text.
    fn select(&self, range: std::ops::Range<usize>, cx: &mut TestAppContext) {
        let textarea = self.textarea(cx);
        textarea.update(cx, |textarea, cx| textarea.set_selected_range(range, cx));
    }

    /// Simulates an input method composing `text` at the caret.
    fn compose(&self, text: &str, cx: &mut TestAppContext) {
        let textarea = self.textarea(cx);
        act(cx, self.window, |window, cx| {
            textarea.update(cx, |textarea, cx| {
                textarea.replace_and_mark_text_in_range(None, text, None, window, cx)
            })
        });
    }

    fn is_recording(&self, cx: &mut TestAppContext) -> bool {
        let dictation = self.dictation(cx);
        cx.read(|cx| dictation.read(cx).is_recording(cx))
    }

    /// Replaces the entire text as when restoring a draft or editing a
    /// message.
    fn set_text(&self, text: &str, cx: &mut TestAppContext) {
        let composer = self.composer(cx);
        act(cx, self.window, |window, cx| {
            composer.update(cx, |composer, cx| composer.set_text(text, window, cx))
        });
    }

    /// Shows a session that queues input while it starts.
    fn show_session(&self, cx: &mut TestAppContext) -> Entity<LiveSession> {
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        let workspace = self.workspace.clone();
        act(cx, self.window, |window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        });
        session
    }
}

fn text(settled: &str, tentative: &str) -> DictationEvent {
    DictationEvent::Text {
        settled: settled.into(),
        tentative: tentative.into(),
    }
}

/// Checks that one click starts recording and the next stops the microphone.
/// The service receives audio at 48 kHz. While it listens, the composer
/// shows a waveform, displays tentative words after the caret, and inserts
/// confirmed words as they arrive. The last words can arrive after the
/// second click.
#[gpui_kit::test]
fn a_click_records_until_the_next_click(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.listening(cx);
    // Before a session starts, the recognizer has no session vocabulary to
    // favour.
    assert!(!test.fake.opened.borrow()[0].session);
    act(cx, test.window, |window, _| {
        assert_eq!(window.find("dictation-waveform").label(), Some("Listening"));
    });
    let audio = test.microphone.sink.borrow().clone().unwrap();
    cx.update(|cx| audio.push(vec![1_000; 960], cx));
    cx.run_until_parked();
    assert_eq!(test.taken(0).borrow().samples, 960);

    test.hear(0, text("", "Hello wor"), cx);
    assert_eq!(test.text(cx), "");
    assert_eq!(test.tentative(cx), "Hello wor");
    assert_eq!(test.words(cx), None);
    test.hear(0, text("Hello", " world"), cx);
    assert_eq!(test.text(cx), "Hello");
    assert_eq!(test.tentative(cx), " world");

    test.click(cx);
    assert_eq!(test.status(cx), SpeechStatus::Stopping);
    assert!(!test.microphone.on.get());
    assert!(test.taken(0).borrow().finished);
    act(cx, test.window, |window, _| {
        assert!(window.try_find("dictation-waveform").is_none());
    });
    test.hear(0, text(" world.", ""), cx);
    test.hear(0, DictationEvent::Done, cx);
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(test.taken(0).borrow().dropped);
    assert_eq!(test.text(cx), "Hello world.");
    assert_eq!(test.tentative(cx), "");
    // Once dictation ends, Esc leaves the text intact.
    act(cx, test.window, |window, cx| window.press("escape", cx));
    assert_eq!(test.text(cx), "Hello world.");
}

/// Checks that holding the button past the hold threshold records until
/// release. A shorter press acts as a click and keeps recording.
#[gpui_kit::test]
fn a_held_press_records_until_released(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    press_mouse(cx, test.window, "dictate", true);
    assert_eq!(test.status(cx), SpeechStatus::Connecting, "starts on press");
    cx.executor()
        .advance_clock(HOLD + Duration::from_millis(50));
    cx.run_until_parked();
    test.hear(0, DictationEvent::Listening, cx);
    test.hear(0, text("Hold", ""), cx);
    assert_eq!(test.status(cx), SpeechStatus::Recording);
    press_mouse(cx, test.window, "dictate", false);
    assert_eq!(test.status(cx), SpeechStatus::Stopping);
    assert!(test.taken(0).borrow().finished);
    test.hear(0, DictationEvent::Done, cx);
    assert_eq!(test.text(cx), "Hold");

    press_mouse(cx, test.window, "dictate", true);
    cx.executor()
        .advance_clock(HOLD - Duration::from_millis(100));
    press_mouse(cx, test.window, "dictate", false);
    cx.executor().advance_clock(HOLD);
    cx.run_until_parked();
    assert_eq!(test.status(cx), SpeechStatus::Connecting);
    assert!(!test.taken(1).borrow().finished);
}

/// Checks that dictation inserts text at the caret and adds a space after a
/// word. The caret follows the inserted text.
#[gpui_kit::test]
fn words_go_in_at_the_caret(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.type_text("Hello world", cx);
    let textarea = test.textarea(cx);
    textarea.update(cx, |textarea, cx| textarea.set_selected_range(5..5, cx));
    test.listening(cx);
    test.hear(0, text("big", ""), cx);
    assert_eq!(test.text(cx), "Hello big world");
    assert_eq!(cx.read(|cx| textarea.read(cx).cursor()), "Hello big".len());
    test.hear(0, text(" round", ""), cx);
    assert_eq!(test.text(cx), "Hello big round world");
}

/// Checks that a shorter final transcription replaces the entire preview.
/// With medium or full cleanup, the whole utterance stays tentative until it
/// ends. Removing repeated words can shorten it.
#[gpui_kit::test]
fn an_utterance_can_settle_shorter_than_it_showed(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.type_text("Fix the form.", cx);
    test.listening(cx);
    test.hear(0, text("", " So we need to, we need to fix the"), cx);
    assert_eq!(test.text(cx), "Fix the form.");
    assert_eq!(test.tentative(cx), " So we need to, we need to fix the");
    test.hear(0, text(" We need to fix the login page.", ""), cx);
    assert_eq!(
        test.text(cx),
        "Fix the form. We need to fix the login page."
    );
    assert_eq!(test.tentative(cx), "");
}

/// Checks that tentative text follows the caret. Like confirmed text, it
/// gets a leading space after a word but not after another space.
#[gpui_kit::test]
fn the_tentative_words_join_where_the_caret_is(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.type_text("Note ", cx);
    test.select(4..4, cx);
    test.listening(cx);
    test.hear(0, text("", "Hello"), cx);
    assert_eq!(test.tentative(cx), " Hello");
    test.select(5..5, cx);
    cx.run_until_parked();
    assert_eq!(test.tentative(cx), "Hello");
}

/// Checks that tentative words follow text committed by an input method,
/// just as confirmed words do.
#[gpui_kit::test]
fn the_tentative_words_join_a_finished_composition(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.listening(cx);
    test.hear(0, text("", "Hello"), cx);
    assert_eq!(test.tentative(cx), "Hello");
    test.compose("に", cx);
    test.press("enter", cx);
    assert_eq!(test.text(cx), "に");
    assert_eq!(test.tentative(cx), " Hello");
}

/// Checks that Esc immediately stops recording and removes the words it
/// inserted. Moving the caret or selecting text doesn't prevent
/// cancellation, even if the words span several parts of the message.
#[gpui_kit::test]
fn esc_takes_out_the_recordings_words(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.type_text("Note: ", cx);
    test.listening(cx);
    test.hear(0, text("one two", " three"), cx);
    assert_eq!(test.text(cx), "Note: one two");
    test.press("escape", cx);
    assert_eq!(test.text(cx), "Note: ");
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(!test.microphone.on.get());
    assert!(test.taken(0).borrow().dropped);
    assert_eq!(test.words(cx), None);
    assert_eq!(test.tentative(cx), "", "the words to come go too");

    // Move the caret back so the next words precede the earlier ones.
    let index = test.record(cx);
    test.hear(index, text("cat", ""), cx);
    assert_eq!(test.text(cx), "Note: cat");
    test.select(0..0, cx);
    test.hear(index, text(" dog", ""), cx);
    assert_eq!(test.text(cx), " dogNote: cat");
    test.select(1..4, cx);
    test.press("escape", cx);
    assert_eq!(test.text(cx), "Note: ");
}

/// Checks that after any other edit, Esc stops recording but leaves the text
/// for the user to undo. Edits include typing elsewhere, undo, redo, and
/// even replacing dictated words with identical text.
#[gpui_kit::test]
fn an_edit_ends_the_recordings_hold_on_its_words(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    let index = test.record(cx);
    test.hear(index, text("cat", ""), cx);
    test.select(0..3, cx);
    test.type_text("car", cx);
    test.hear(index, text(" sat", ""), cx);
    assert_eq!(test.text(cx), "car sat");
    test.press("escape", cx);
    assert_eq!(test.text(cx), "car sat");
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(test.taken(index).borrow().dropped);

    test.set_text("", cx);
    let index = test.record(cx);
    test.hear(index, text("cat", ""), cx);
    test.select(0..3, cx);
    test.type_text("cat", cx);
    test.press("escape", cx);
    assert_eq!(test.text(cx), "cat");

    test.set_text("Note ", cx);
    let index = test.record(cx);
    test.hear(index, text("cat", ""), cx);
    test.select(0..0, cx);
    test.hear(index, text(" dog", ""), cx);
    test.select(6..6, cx);
    test.type_text("X", cx);
    assert_eq!(test.text(cx), " dogNoXte cat");
    test.press("escape", cx);
    assert_eq!(test.text(cx), " dogNoXte cat");

    test.set_text("Note ", cx);
    let index = test.record(cx);
    test.hear(index, text("cat", ""), cx);
    test.press("secondary-z", cx);
    assert_eq!(test.text(cx), "Note ");
    test.press("escape", cx);
    assert_eq!(test.text(cx), "Note ");

    test.set_text("Note ", cx);
    let index = test.record(cx);
    test.hear(index, text("cat", ""), cx);
    test.press("secondary-z", cx);
    test.press("secondary-shift-z", cx);
    assert_eq!(test.text(cx), "Note cat");
    test.press("escape", cx);
    assert_eq!(test.text(cx), "Note cat");
}

/// Checks that the send key stops a recording without sending anything. The
/// user must press it again after the last words arrive to send the message.
#[gpui_kit::test]
fn the_send_key_stops_a_recording_and_sends_after(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    let composer = test.composer(cx);
    let sent = Rc::new(Cell::new(0));
    let _counting = cx.update(|cx| {
        let sent = sent.clone();
        cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
            if matches!(event, ComposerEvent::Submit(_)) {
                sent.set(sent.get() + 1);
            }
        })
    });
    test.listening(cx);
    test.hear(0, text("Ship it", ""), cx);
    act(cx, test.window, |window, cx| window.press("enter", cx));
    assert_eq!(test.status(cx), SpeechStatus::Stopping);
    // A second press while waiting for the last words still can't send.
    act(cx, test.window, |window, cx| window.press("enter", cx));
    assert_eq!(sent.get(), 0);
    test.hear(0, text(".", ""), cx);
    test.hear(0, DictationEvent::Done, cx);
    assert_eq!((test.text(cx).as_str(), sent.get()), ("Ship it.", 0));
    act(cx, test.window, |window, cx| window.press("enter", cx));
    assert_eq!(sent.get(), 1);
}

/// Checks that switching sessions stops the recording. The original
/// session's draft keeps the text already inserted. Studio discards later
/// words.
#[gpui_kit::test]
fn another_session_ends_the_recording(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.listening(cx);
    test.hear(0, text("Half a thought", ""), cx);
    let row = row_of(&test.workspace, "Split the engine out of main.rs", cx);
    act(cx, test.window, |window, cx| window.click(("row", row), cx));
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(test.taken(0).borrow().dropped);
    assert!(!test.microphone.on.get());
    assert_eq!(test.text(cx), "");
    assert_eq!(
        cx.read(|cx| crate::drafts::get(crate::drafts::NEW_SESSION, cx))
            .map(|draft| draft.text)
            .as_deref(),
        Some("Half a thought")
    );
    test.hear(0, text(" more", ""), cx);
    assert_eq!(test.text(cx), "");
}

/// Checks that replacing the entire message stops recording first. After
/// loading a message for editing or recalling one from input history, Esc
/// leaves the replacement intact.
#[gpui_kit::test]
fn replacing_the_text_ends_the_recording(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.type_text("Draft", cx);
    let index = test.record(cx);
    test.hear(index, text("more", ""), cx);
    test.set_text("Edit me", cx);
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(test.taken(index).borrow().dropped);
    test.hear(index, text(" late", ""), cx);
    test.press("escape", cx);
    assert_eq!(test.text(cx), "Edit me");

    // Up in an empty composer recalls a message from input history.
    cx.update(|cx| crate::history::add("First message", cx));
    test.set_text("", cx);
    let index = test.record(cx);
    test.press("up", cx);
    assert_eq!(test.text(cx), "First message");
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(test.taken(index).borrow().dropped);
}

/// Checks that dictation handles Esc before Vim and the send key before the
/// slash command menu.
#[gpui_kit::test]
fn the_recordings_keys_come_before_the_keymap_and_the_menus(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    cx.update(|cx| crate::prefs::update(cx, |prefs| prefs.input.keymap = Keymap::Vim));
    test.press("escape", cx);
    test.press("i", cx);
    test.type_text("Note: ", cx);
    let index = test.record(cx);
    test.hear(index, text("cat", ""), cx);
    test.press("escape", cx);
    assert_eq!(test.text(cx), "Note: ");
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    // Typing still works because Vim stayed in insert mode.
    test.type_text("x", cx);
    assert_eq!(test.text(cx), "Note: x");

    cx.update(|cx| crate::prefs::update(cx, |prefs| prefs.input.keymap = Keymap::Standard));
    test.set_text("/", cx);
    let composer = test.composer(cx);
    composer.update(cx, |composer, cx| composer.show_menu(cx));
    assert!(cx.read(|cx| composer.read(cx).menu().is_some()));
    let index = test.record(cx);
    test.press("enter", cx);
    assert_eq!(test.status(cx), SpeechStatus::Stopping);
    assert!(test.taken(index).borrow().finished);
    assert_eq!(test.text(cx), "/");
}

/// Checks that dictation queues confirmed words in order while an input
/// method is composing. Enter ends the composition without changing its
/// text. The composer inserts the queued words before any later words.
#[gpui_kit::test]
fn words_wait_for_an_input_method(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    let index = test.record(cx);
    test.compose("に", cx);
    test.hear(index, text("Hello", ""), cx);
    test.hear(index, text(" big", " wor"), cx);
    assert_eq!(test.text(cx), "に");
    test.press("enter", cx);
    assert_eq!(test.text(cx), "に Hello big");
    assert_eq!(test.tentative(cx), " wor");
    test.hear(index, text(" world", ""), cx);
    assert_eq!(test.text(cx), "に Hello big world");
    assert_eq!(test.status(cx), SpeechStatus::Recording);
}

/// Checks that Send waits for queued words as well as the last words from
/// the recognizer. Even after recognition ends, Studio keeps the recording
/// active until the composer inserts the queued words. Another recording
/// can't start in the meantime.
#[gpui_kit::test]
fn send_waits_for_queued_words(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    let composer = test.composer(cx);
    let sent = Rc::new(Cell::new(0));
    let _counting = cx.update(|cx| {
        let sent = sent.clone();
        cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
            if matches!(event, ComposerEvent::Submit(_)) {
                sent.set(sent.get() + 1);
            }
        })
    });
    test.type_text("Ask ", cx);
    let index = test.record(cx);
    test.compose("に", cx);
    test.hear(index, text("Hello", ""), cx);
    act(cx, test.window, |window, cx| window.click("send", cx));
    assert_eq!(test.status(cx), SpeechStatus::Stopping);
    assert!(test.taken(index).borrow().finished);
    test.hear(index, DictationEvent::Done, cx);
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(test.is_recording(cx));
    act(cx, test.window, |window, cx| window.click("send", cx));
    test.click(cx);
    assert_eq!(test.fake.opened.borrow().len(), index + 1, "none starts");
    assert_eq!((test.text(cx).as_str(), sent.get()), ("Ask に", 0));
    test.press("enter", cx);
    assert_eq!(test.text(cx), "Ask に Hello");
    assert!(!test.is_recording(cx));
    act(cx, test.window, |window, cx| window.click("send", cx));
    assert_eq!(sent.get(), 1);
}

/// Checks what happens if recording fails during composition. Once the input
/// method finishes, Studio inserts the queued words before reporting the
/// error. The next recording starts with its own queue.
#[gpui_kit::test]
fn a_failure_while_words_wait_puts_them_in_first(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    let index = test.record(cx);
    test.compose("に", cx);
    test.hear(index, text("Hello", ""), cx);
    let notes = test.notifications(cx);
    test.hear(
        index,
        DictationEvent::Failed("The microphone stopped (gone).".into()),
        cx,
    );
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(!test.microphone.on.get());
    assert_eq!(test.text(cx), "に");
    assert_eq!(test.notifications(cx), notes);
    test.click(cx);
    assert_eq!(test.fake.opened.borrow().len(), index + 1, "none starts");
    test.press("enter", cx);
    assert_eq!(test.text(cx), "に Hello");
    assert_eq!(test.notifications(cx), notes + 1);
    assert!(!test.is_recording(cx));

    let again = test.record(cx);
    assert_eq!(again, index + 1);
    test.hear(again, text("Again", ""), cx);
    assert_eq!(test.text(cx), "に Hello Again");
    test.press("escape", cx);
    assert_eq!(test.text(cx), "に Hello");
}

/// Checks that a timeout waiting for the last words ends the recording,
/// preserves the text so far, and notifies the user.
#[gpui_kit::test]
fn last_words_that_take_too_long_leave_the_rest(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.listening(cx);
    test.hear(0, text("Half", ""), cx);
    let notes = test.notifications(cx);
    test.click(cx);
    assert_eq!(test.status(cx), SpeechStatus::Stopping);
    cx.executor().advance_clock(Duration::from_secs(31));
    cx.run_until_parked();
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(test.taken(0).borrow().dropped);
    assert_eq!(test.text(cx), "Half");
    assert_eq!(test.notifications(cx), notes + 1);
}

/// Checks that answering a request for approval during recording leaves the
/// composer's text in place and out of the reply.
#[gpui_kit::test]
fn an_approval_answer_leaves_a_recordings_box_alone(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    let session = test.show_session(cx);
    session.update(cx, |session, cx| {
        let reading = arko::remote::Reading {
            approvals: vec![crate::approvals_tests::profile("a1", "3d-judge")],
            ..Default::default()
        };
        session.set_status(reading, Default::default(), cx)
    });
    act(cx, test.window, |window, _| window.activate_window());
    test.type_text("Run it on opus", cx);
    // Allow time to read the request before answering it.
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(
            arko::approvals::ShownApprovals::READ_MS,
        ));
    let index = test.record(cx);
    test.hear(index, text(" instead", ""), cx);
    act(cx, test.window, |window, cx| {
        window.click("approval-reject", cx)
    });
    assert_eq!(
        cx.read(|cx| session.read(cx).queued().to_vec()),
        [crate::approvals_tests::answers(&[("a1", false)], None)]
    );
    assert_eq!(test.text(cx), "Run it on opus instead");
    assert_eq!(test.status(cx), SpeechStatus::Recording);
}

/// Checks that Continue retries a message after Arko warns that a worker's
/// cache has expired. Recording prevents the retry.
#[gpui_kit::test]
fn a_retry_waits_for_no_recording(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    let session = test.show_session(cx);
    // Worker r1 finished two hours ago. Its prompt cache has expired.
    session.update(cx, |session, cx| {
        let r1 = crate::workers::ended_with_cache("r1", 2 * 3_600_000, 340_000);
        session.set_workers(vec![r1], &[], cx)
    });
    let view = cx.read(|cx| test.workspace.read(cx).session_view().clone());
    act(cx, test.window, |window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(Some("r1".into()), window, cx);
            view.focus_composer(window, cx);
        })
    });
    test.type_text("Use tabs.", cx);
    test.press("enter", cx);
    let refused: arko::Refusal = serde_json::from_value(serde_json::json!({
        "kind": "uncached", "worker": "r1", "words": "r1's cache expired.",
        "confirm": "continue_uncached"
    }))
    .unwrap();
    // Count the sends that receive this verdict.
    let answer = |verdict: arko::Verdict, cx: &mut TestAppContext| {
        let sent = session.update(cx, |session, _| session.answer_sends(|_| verdict.clone()));
        cx.run_until_parked();
        sent.len()
    };
    let shows_dialog = |cx: &mut TestAppContext| {
        cx.update_window(test.window, |_, window, cx| window.has_active_dialog(cx))
            .unwrap()
    };
    let continue_ = |cx: &mut TestAppContext| {
        act(cx, test.window, |window, cx| {
            window.within("dialog").click("ok", cx)
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    };
    assert_eq!(answer(arko::Verdict::Refused(refused.clone()), cx), 1);
    assert!(shows_dialog(cx));
    continue_(cx);
    assert_eq!(
        answer(arko::Verdict::Refused(refused.clone()), cx),
        1,
        "Continue sends again"
    );
    assert!(shows_dialog(cx));
    assert_eq!(test.text(cx), "Use tabs.");
    let dictation = test.dictation(cx);
    dictation.update(cx, |dictation, cx| dictation.start(cx));
    cx.run_until_parked();
    assert!(test.microphone.on.get());
    continue_(cx);
    let accepted = arko::Verdict::accepted(arko::remote::Delivery::Turn, None);
    assert_eq!(answer(accepted, cx), 0);
    assert_eq!(test.text(cx), "Use tabs.");
}

/// Checks that Studio asks before downloading a missing speech model. Cancel
/// skips the download. Download shows progress beside the button without
/// starting the microphone. The user can cancel the download or wait for a
/// notification that the model is ready.
#[gpui_kit::test]
fn the_first_recording_asks_before_downloading_the_model(cx: &mut TestAppContext) {
    let test = Test::start(false, cx);
    test.click(cx);
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(!test.microphone.on.get());
    act(cx, test.window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.within("dialog").click("cancel", cx)
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    act(cx, test.window, |window, cx| {
        assert!(!window.has_active_dialog(cx))
    });
    assert!(test.fake.opened.borrow().is_empty());

    test.click(cx);
    act(cx, test.window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    assert_eq!(test.fake.opened.borrow().len(), 1);
    assert!(test.fake.opened.borrow()[0].download, "it downloads");
    assert!(!test.microphone.on.get());
    assert_eq!(
        test.words(cx).as_deref(),
        Some("Downloading speech model (0 of 948 MB)")
    );
    act(cx, test.window, |window, _| {
        assert!(window.try_find("dictate").is_none());
        assert!(window.try_find("cancel-download").is_some());
    });
    test.hear(
        0,
        DictationEvent::Preparing(Preparing::Downloading {
            model: arko::dictation::ModelKind::Speech,
            done: 412_000_000,
            total: GRANITE.download_bytes(),
        }),
        cx,
    );
    assert_eq!(
        test.words(cx).as_deref(),
        Some("Downloading speech model (412 of 948 MB)")
    );
    test.hear(0, DictationEvent::Preparing(Preparing::Packing), cx);
    assert_eq!(test.words(cx).as_deref(), Some("Preparing speech model"));
    test.hear(0, DictationEvent::Preparing(Preparing::Loading), cx);
    assert_eq!(test.words(cx).as_deref(), Some("Loading speech model"));
    let notes = test.notifications(cx);
    test.hear(0, DictationEvent::Listening, cx);
    assert!(test.taken(0).borrow().dropped);
    assert_eq!(test.notifications(cx), notes + 1);
    assert_eq!(test.words(cx), None);
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(!test.microphone.on.get());

    test.click(cx);
    act(cx, test.window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    act(cx, test.window, |window, cx| {
        window.click("cancel-download", cx)
    });
    assert!(test.taken(1).borrow().dropped);
    assert_eq!(test.words(cx), None);
    act(cx, test.window, |window, _| {
        assert!(window.try_find("dictate").is_some());
    });
}

/// Checks that Studio asks only for the missing full cleanup model. As with
/// the speech model, the status beside the composer names the model during
/// download. Studio posts a notification unless another window finished
/// first and there was nothing to download.
#[gpui_kit::test]
fn full_cleanups_model_downloads_as_the_speech_model_does(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.fake.cleanup_missing.set(true);
    test.click(cx);
    act(cx, test.window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.within("dialog").click("ok", cx)
    });
    assert!(test.fake.opened.borrow()[0].download, "it downloads");
    assert!(!test.microphone.on.get());
    assert_eq!(
        test.words(cx).as_deref(),
        Some("Downloading cleanup model (0 of 158 MB)")
    );
    test.hear(
        0,
        DictationEvent::Preparing(Preparing::Downloading {
            model: arko::dictation::ModelKind::Cleanup,
            done: 12_000_000,
            total: 157_673_903,
        }),
        cx,
    );
    assert_eq!(
        test.words(cx).as_deref(),
        Some("Downloading cleanup model (12 of 158 MB)")
    );
    let notes = test.notifications(cx);
    test.hear(0, DictationEvent::Listening, cx);
    assert_eq!(test.notifications(cx), notes + 1);
    assert_eq!(test.words(cx), None);

    test.click(cx);
    act(cx, test.window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    let notes = test.notifications(cx);
    test.hear(1, DictationEvent::Listening, cx);
    assert_eq!(test.notifications(cx), notes);
    assert_eq!(test.words(cx), None);
}

/// Checks that labels for steps after the download shimmer unless motion is
/// reduced. The byte count stays still.
#[gpui_kit::test]
fn the_steps_after_the_download_shimmer_unless_motion_is_reduced(cx: &mut TestAppContext) {
    let test = Test::start(false, cx);
    test.start_download(cx);
    for (motion, step, label) in [
        (true, Preparing::Packing, "Preparing speech model"),
        (true, Preparing::Loading, "Loading speech model"),
        (false, Preparing::Packing, "Preparing speech model"),
        (false, Preparing::Loading, "Loading speech model"),
    ] {
        cx.update(|cx| cx.set_reduce_motion(!motion));
        test.hear(
            0,
            DictationEvent::Preparing(Preparing::Downloading {
                model: arko::dictation::ModelKind::Speech,
                done: 1_000_000,
                total: GRANITE.download_bytes(),
            }),
            cx,
        );
        act(cx, test.window, |window, _| {
            assert!(window.try_find("dictation-shimmer").is_none());
        });
        test.hear(0, DictationEvent::Preparing(step), cx);
        assert_eq!(test.words(cx).as_deref(), Some(label));
        act(cx, test.window, |window, _| {
            assert_eq!(
                window.try_find("dictation-shimmer").is_some(),
                motion,
                "{label}, motion {motion}"
            );
        });
    }
}

/// Checks that the user can cancel only while bytes are downloading. The
/// button disappears during preparation and loading, and a late click can't
/// interrupt either step.
#[gpui_kit::test]
fn the_download_cancels_only_while_bytes_come(cx: &mut TestAppContext) {
    let test = Test::start(false, cx);
    test.start_download(cx);
    let dictation = test.dictation(cx);
    for step in [Preparing::Packing, Preparing::Loading] {
        test.hear(0, DictationEvent::Preparing(step), cx);
        act(cx, test.window, |window, _| {
            assert!(window.try_find("cancel-download").is_none());
            assert!(window.try_find("dictate").is_none());
        });
        dictation.update(cx, |dictation, cx| dictation.cancel_download(cx));
        assert!(!test.taken(0).borrow().dropped);
        assert_eq!(test.words(cx).as_deref(), Some(step.label().as_str()));
    }
    test.hear(0, DictationEvent::Listening, cx);
    assert!(test.taken(0).borrow().dropped);
    assert_eq!(test.words(cx), None);
}

/// Checks that Studio notifies the user if the service is busy or a
/// recording fails. It keeps any text already inserted.
#[gpui_kit::test]
fn busy_and_failures_say_so(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.fake.busy.set(true);
    test.click(cx);
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(!test.microphone.on.get());
    assert_eq!(test.notifications(cx), 1);

    test.fake.busy.set(false);
    test.listening(cx);
    test.hear(0, text("Half", ""), cx);
    test.hear(
        0,
        DictationEvent::Failed("The microphone stopped (gone).".into()),
        cx,
    );
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert!(!test.microphone.on.get());
    assert_eq!(test.text(cx), "Half");
    assert_eq!(test.notifications(cx), 2);
}

/// Converts 16-bit mono WAV audio from 16 kHz to the recognizer's 48 kHz by
/// repeating each sample three times.
fn wav_at_48_khz(path: &std::path::Path) -> Vec<i16> {
    let bytes = std::fs::read(path).unwrap();
    let mut at = 12;
    let data = loop {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        if &bytes[at..at + 4] == b"data" {
            break &bytes[at + 8..at + 8 + size];
        }
        at += 8 + size + size % 2;
    };
    data.chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .flat_map(|sample| [sample; 3])
        .collect()
}

/// A fake microphone that sends a WAV clip followed by three seconds of
/// silence in 20 ms chunks.
struct WavMicrophone(Vec<i16>);

impl AudioInput for WavMicrophone {
    fn start(
        &self,
        _: AudioFormat,
        sink: AudioSink,
        cx: &mut App,
    ) -> Result<Subscription, SpeechError> {
        let silence = vec![0; 48_000 * 3];
        for piece in self.0.chunks(960).chain(silence.chunks(960)) {
            sink.push(piece.to_vec(), cx);
        }
        Ok(Subscription::new(|| {}))
    }
}

/// Creates a symbolic link at `to` pointing to `from` on Unix. Copies the
/// file on other platforms.
fn link(from: &std::ffi::OsStr, to: &std::path::Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(from, to).unwrap();
    #[cfg(not(unix))]
    std::fs::copy(from, to).unwrap();
}

/// Types “Notes:” into an empty composer and dictates the clip. The model
/// loads and the composer inserts words as the recognizer confirms them.
/// After the second click, wait for the last words before checking the text.
fn dictate_the_clip(test: &Test, cx: &mut TestAppContext) {
    test.set_text("", cx);
    test.type_text("Notes:", cx);
    let started = std::time::Instant::now();
    test.click(cx);
    crate::testing::wait_until(cx, "the model to listen", |cx| {
        test.status(cx) == SpeechStatus::Recording
    });
    eprintln!("listening after {:?}", started.elapsed());
    crate::testing::wait_until(cx, "the words", |cx| test.text(cx).contains("length"));
    eprintln!("words after {:?}: {:?}", started.elapsed(), test.text(cx));
    test.click(cx);
    crate::testing::wait_until(cx, "the last words", |cx| {
        test.status(cx) == SpeechStatus::Idle
    });
    let text = test.text(cx);
    eprintln!("done after {:?}: {text:?}", started.elapsed());
    assert!(text.starts_with("Notes: "), "{text:?}");
    let lower = text.to_lowercase();
    for word in ["i saw", "hamburg", "skeleton", "thirty feet in length"] {
        assert!(lower.contains(word), "{text:?}");
    }
}

/// Tests the recognizer and Arko's dictation service with the Granite Speech
/// pack. [`dictate_the_clip`] supplies WAV audio instead of microphone
/// input. As in Arko's test, set `ARKO_TEST_SPEECH_PACK` to Granite's int8
/// pack and `ARKO_TEST_SPEECH_WAV` to LibriSpeech clip 260-123286-0018. The
/// test skips dictation unless both are set.
///
/// Set `ARKO_TEST_CLEANUP_PACK` to the tagger pack to repeat the test with
/// full cleanup. Both runs share a test because each process has one service
/// that uses the first folder it receives.
#[gpui_kit::test]
fn a_wav_file_is_dictated_through_arkos_service(cx: &mut TestAppContext) {
    let (Some(pack), Some(wav)) = (
        std::env::var_os("ARKO_TEST_SPEECH_PACK"),
        std::env::var_os("ARKO_TEST_SPEECH_WAV"),
    ) else {
        eprintln!("skipped: ARKO_TEST_SPEECH_PACK and ARKO_TEST_SPEECH_WAV aren't set");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let settings = root.path().join(arko::dictation::settings::FILE);
    std::fs::write(&settings, r#"{"model": "granite"}"#).unwrap();
    link(&pack, &GRANITE.pack(root.path()));
    // Let the scheduler wait for Studio tasks to wake on events from the
    // service thread, just as it would for real I/O.
    cx.executor().allow_parking();
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    cx.update(|cx| {
        crate::init(Startup::for_tests(backend), cx);
        crate::dictation::init(root.path().to_path_buf(), cx);
        let mut speech = cx.global::<Speech>().clone();
        speech.input = Some(Rc::new(WavMicrophone(wav_at_48_khz(wav.as_ref()))));
        cx.set_global(speech);
    });
    let (window, workspace) = open(cx, 1300.);
    let test = Test {
        window,
        workspace,
        fake: Rc::default(),
        microphone: FakeMicrophone::default(),
    };
    dictate_the_clip(&test, cx);

    let Some(tagger) = std::env::var_os("ARKO_TEST_CLEANUP_PACK") else {
        eprintln!("skipped full cleanup: ARKO_TEST_CLEANUP_PACK isn't set");
        return;
    };
    let dir = arko::dictation::models::tagger_dir(root.path());
    link(&tagger, &dir.join(arko::dictation::models::PACK_FILE));
    std::fs::write(
        &settings,
        r#"{"model": "granite", "cleanup": "full", "language": "en"}"#,
    )
    .unwrap();
    dictate_the_clip(&test, cx);
}

/// Checks that listening redraws the session view once per audio level (80
/// ms of audio) with or without motion. Other panes stay unchanged. The
/// waveform scrolls during paint, so only the window root redraws between
/// levels.
#[gpui_kit::test]
fn listening_draws_no_other_pane(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    test.listening(cx);
    let audio = test.microphone.sink.borrow().clone().unwrap();
    let view = cx.read(|cx| test.workspace.read(cx).session_view().clone());
    for motion in [false, true] {
        cx.update(|cx| cx.set_reduce_motion(!motion));
        let before = cx.read(|cx| view.read(cx).render_count());
        crate::testing::count_renders();
        // Simulate one second at 60 Hz with 12 audio levels.
        for frame in 0..60 {
            if frame % 5 == 0 {
                cx.update(|cx| audio.push(vec![8_000; 3_840], cx));
            }
            cx.executor().advance_clock(Duration::from_micros(16_667));
            cx.update_window(test.window, |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        let drawn = cx.read(|cx| view.read(cx).render_count()) - before;
        let others = crate::testing::renders();
        assert!(others.keys().all(|view| *view == "Workspace"), "{others:?}");
        assert!(drawn <= 13, "motion {motion}: {drawn}");
    }
}

fn refuse_sends(session: &Entity<LiveSession>, cx: &mut TestAppContext) {
    session.update(cx, |session, _| {
        session.answer_sends(|_| {
            arko::Verdict::refused(arko::RefusalKind::Undelivered, "It didn't go.")
        })
    });
    cx.run_until_parked();
}

/// Checks that a refused message from another window waits while this window
/// records. The draft keeps the returned text until recording ends and the
/// composer appends it.
#[gpui_kit::test]
fn words_given_back_wait_for_a_recording_to_end(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    let session = test.show_session(cx);
    test.listening(cx);
    test.hear(0, text("Half a thought", ""), cx);
    let (two, second) = open(cx, 1300.);
    act(cx, two, |window, cx| {
        second.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    act(cx, two, |window, cx| window.input("Go on.", cx));
    act(cx, two, |window, cx| window.press("enter", cx));
    refuse_sends(&session, cx);
    assert_eq!(test.status(cx), SpeechStatus::Recording);
    assert_eq!(test.text(cx), "Half a thought");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let kept = cx
        .read(|cx| crate::drafts::get("s1", cx))
        .map(|draft| draft.text);
    assert_eq!(kept.as_deref(), Some("Half a thought\n\nGo on."));
    test.click(cx);
    test.hear(0, DictationEvent::Done, cx);
    assert_eq!(test.status(cx), SpeechStatus::Idle);
    assert_eq!(test.text(cx), "Half a thought\n\nGo on.");
}

/// Checks that recording continues if the composer already contains the text
/// of a refused message.
#[gpui_kit::test]
fn words_a_recording_box_holds_already_leave_it_recording(cx: &mut TestAppContext) {
    let test = Test::start(true, cx);
    let session = test.show_session(cx);
    test.type_text("Go on.", cx);
    test.listening(cx);
    let (two, second) = open(cx, 1300.);
    act(cx, two, |window, cx| {
        second.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    act(cx, two, |window, cx| window.input("Go on.", cx));
    act(cx, two, |window, cx| window.press("enter", cx));
    refuse_sends(&session, cx);
    assert_eq!(test.status(cx), SpeechStatus::Recording);
    assert_eq!(test.text(cx), "Go on.");
}
