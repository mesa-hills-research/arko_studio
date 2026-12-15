//! Arko's dictation service recognizes speech locally and inserts the
//! words in the message box. GPUI Kit's [`SpeechState`] manages each
//! recording with [`SpeechButton`], [`SpeechWaveform`], and the kit's
//! microphone.
//!
//! The recognizer ([`ArkoRecognizer`]) passes final words to the kit as
//! committed phrases and tentative words as a hypothesis. The field shows
//! tentative text at the caret in a muted color with an underline. Final
//! words replace it there. While an input method is composing, the
//! recording queues final words in order. Recording ends only after the
//! queue drains. Dictation never sends a message.
//!
//! Esc removes dictated text unless something else changed the field
//! during recording. After typing, pasting, or undoing an edit, Esc ends
//! recording but leaves the text for Undo. Esc and the send key reach the
//! recording before the keymap or menus ([`Dictation::intercept`]). The
//! composer ends the recording or waits for it to finish before replacing
//! all text or taking the message to send.
//!
//! Pressing the button starts recording. A short click records until the
//! next click. Holding past [`HOLD`] records until release. If the first
//! recording needs a model, Studio asks before downloading it by default.
//! Progress appears beside the button and the microphone stays off during
//! the download.
//!
//! Recordings favor words from the current session unless disabled in
//! Arko's dictation settings. Arko gathers identifiers, file names, and
//! model names on a separate thread as recording starts
//! ([`favour_session_words`]).

use std::cell::RefCell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use arko::dictation::{
    CANCEL, DOWNLOAD, DictationError, DictationEvent, DictationOptions, DictationService,
    ModelKind, Preparing, Sink, downloaded, favour_session_words,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::speech::{
    AudioFormat, AudioInput, RecognitionSession, SpeechButton, SpeechError, SpeechEvent,
    SpeechRecognizer, SpeechSink, SpeechState, SpeechWaveform,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex,
    shimmer::ShimmerText,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tokio::sync::mpsc;

use crate::live::{Link, LiveSession};
use crate::transcript::SHIMMER_FPS;
use crate::workers::curly;

/// The minimum hold duration for recording until release.
pub const HOLD: Duration = Duration::from_millis(300);

/// The key context for dictation controls. Esc and the send key work here
/// during a recording just as they do in the composer.
const CONTEXT: &str = "Dictation";

/// The sample rate requested from the kit's microphone. Most devices use
/// it natively, so the kit can pass their audio straight to Arko's
/// resampler.
const RATE: u32 = 48_000;

/// An estimate of how long the kit should wait for the last words after
/// recording stops. Arko makes a final pass over at most 30 seconds of
/// unprocessed audio. It needs much less time on a computer that kept up
/// during recording.
const LAST_WORDS: Duration = Duration::from_secs(30);

/// The message to show if the last words take longer than [`LAST_WORDS`].
const TOO_SLOW: &str = "Dictation took too long to finish. The words so far stay in the box.";

/// The message to show when macOS denies microphone access.
const MICROPHONE_DENIED: &str = "Arko Studio isn’t allowed to use the microphone. Allow it in System Settings › Privacy & Security › Microphone.";

/// The recording interface to Arko's dictation service or a test double.
pub trait Service: 'static {
    /// Starts dictation and sends events to `sink`. Favors words from the
    /// linked `session`, if any. Returns
    /// [`DictationError::NeedsDownload`] for a missing model unless
    /// `options.download` is set.
    fn open(
        &self,
        options: DictationOptions,
        sink: Sink,
        session: Option<&Link>,
    ) -> Result<Box<dyn Opened>, DictationError>;

    /// Returns whether Arko can download the model without asking.
    fn downloads_without_asking(&self) -> bool;
}

/// An open dictation that accepts audio. Dropping it cancels the
/// recording.
pub trait Opened {
    /// Accepts mono audio at `rate` samples per second.
    fn push(&self, samples: &[f32], rate: u32);
    /// Ends the audio stream. The recognizer finalizes the last words
    /// before sending `Done`.
    fn finish(&mut self);
}

impl Opened for arko::dictation::Dictation {
    fn push(&self, samples: &[f32], rate: u32) {
        arko::dictation::Dictation::push(self, samples, rate);
    }

    fn finish(&mut self) {
        arko::dictation::Dictation::finish(self);
    }
}

/// Arko's dictation service for Arko's folder.
struct Arko {
    root: PathBuf,
}

impl Service for Arko {
    fn open(
        &self,
        options: DictationOptions,
        sink: Sink,
        session: Option<&Link>,
    ) -> Result<Box<dyn Opened>, DictationError> {
        let service = DictationService::shared(&self.root);
        // A missing model downloads on its own, never inside a recording, so
        // the microphone never runs through a download. Whether that asks
        // first is up to `Dictation::offer_download`.
        if !options.download
            && let Some(download) = service.missing()
        {
            return Err(DictationError::NeedsDownload(download));
        }
        let dictation = service.open(options, sink)?;
        if let Some(link) = session {
            favour_session_words(&dictation, &self.root, &link.feed, &link.details);
        }
        Ok(Box::new(dictation))
    }

    fn downloads_without_asking(&self) -> bool {
        arko::dictation::settings::Settings::load(&self.root).downloads_without_asking()
    }
}

/// Arko's dictation service and the audio source. Tests can supply audio
/// instead of using the kit's microphone.
#[derive(Clone)]
pub struct Speech {
    pub service: Rc<dyn Service>,
    pub input: Option<Rc<dyn AudioInput>>,
}

impl Global for Speech {}

/// Initializes recordings with Arko's service for the data folder `root`.
pub fn init(root: PathBuf, cx: &mut App) {
    cx.set_global(Speech {
        service: Rc::new(Arko { root }),
        input: None,
    });
}

/// The options for each recording. Set `download` if the user agreed to
/// download the model.
fn options(download: bool) -> DictationOptions {
    DictationOptions { download }
}

/// An adapter between the kit's recognizer and Arko's dictation service.
/// Both the kit and the recording's [`Dictation`] receive each event.
struct ArkoRecognizer {
    owner: WeakEntity<Dictation>,
    window: AnyWindowHandle,
    /// The session for which [`Dictation`] starts a recording during an
    /// update.
    session: Rc<RefCell<Option<WeakEntity<LiveSession>>>>,
}

impl SpeechRecognizer for ArkoRecognizer {
    fn audio_format(&self) -> AudioFormat {
        AudioFormat::new(RATE, 1)
    }

    fn start(
        &self,
        sink: SpeechSink,
        cx: &mut App,
    ) -> Result<Box<dyn RecognitionSession>, SpeechError> {
        let (sender, mut updates) = mpsc::unbounded_channel();
        let service = cx.global::<Speech>().service.clone();
        let session = self.session.borrow().as_ref().and_then(WeakEntity::upgrade);
        let opened = service
            .open(
                options(false),
                Box::new(move |update| {
                    let _ = sender.send(update.event);
                }),
                session.as_ref().and_then(|session| session.read(cx).link()),
            )
            .map_err(SpeechError::recognizer)?;
        let (owner, window) = (self.owner.clone(), self.window);
        let events = cx.spawn(async move |cx| {
            while let Some(event) = updates.recv().await {
                cx.update(|cx| {
                    match &event {
                        DictationEvent::Preparing(_) => {}
                        DictationEvent::Listening => sink.ready(cx),
                        DictationEvent::Text { settled, tentative } => {
                            if !settled.is_empty() {
                                sink.phrase(settled.clone(), cx);
                            }
                            sink.hypothesis(tentative.clone(), cx);
                        }
                        DictationEvent::Done => sink.finish(cx),
                        DictationEvent::Failed(why) => {
                            sink.error(SpeechError::recognizer(anyhow::Error::msg(why.clone())), cx)
                        }
                    }
                    window
                        .update(cx, |_, window, cx| {
                            owner.update(cx, |dictation, cx| dictation.heard(&event, window, cx))
                        })
                        .ok();
                });
            }
        });
        Ok(Box::new(Session {
            opened,
            samples: Vec::new(),
            _events: events,
        }))
    }
}

/// A recording's dictation, while the kit's state runs it.
struct Session {
    opened: Box<dyn Opened>,
    samples: Vec<f32>,
    _events: Task<()>,
}

impl RecognitionSession for Session {
    fn push_audio(&mut self, samples: &[i16], _: &mut App) {
        self.samples.clear();
        self.samples.extend(
            samples
                .iter()
                .map(|&sample| f32::from(sample) / f32::from(i16::MAX)),
        );
        self.opened.push(&self.samples, RATE);
    }

    fn finish(&mut self, _: &mut App) {
        self.opened.finish();
    }
}

/// The recording that's on.
struct Recording {
    /// The inserted words that canceling this recording would remove.
    owned: Option<Owned>,
    /// Whether the recording has inserted any words yet.
    wrote: bool,
    /// The next words from the recognizer. They may still change.
    tentative: SharedString,
    /// Whether the box shows the latest words. Display waits for any
    /// input method to finish composing.
    shown: bool,
    /// The character before the caret when the words appeared. It
    /// determines whether they need a leading space.
    after: Option<char>,
    /// The model's progress before it starts listening.
    preparing: Option<Preparing>,
    /// Finalized words waiting for the input method to finish composing.
    /// Insert them in the order they arrived.
    queue: String,
    /// How the kit ended the recording. The recording stays active until
    /// the queued words have been inserted.
    ended: Option<Ended>,
}

/// How the kit ended a recording.
enum Ended {
    Finished,
    /// A failure to report after inserting the queued words.
    Failed(SpeechError),
}

/// The ranges of text inserted by this recording in document order. Each
/// insertion updates the ranges. They stay valid only while the text
/// remains at the `revision` of the last insertion.
struct Owned {
    ranges: Vec<Range<usize>>,
    revision: u64,
}

/// A model download for future recordings. Dropping it stops the
/// download. The next download picks up where it left off.
struct Download {
    _opened: Box<dyn Opened>,
    step: Preparing,
    /// Whether the speech and cleanup models have each reported download
    /// progress.
    came: (bool, bool),
    _events: Task<()>,
}

impl Download {
    /// Returns whether the transfer can still be canceled. Cancellation
    /// is available only while bytes are downloading.
    fn is_downloading(&self) -> bool {
        matches!(self.step, Preparing::Downloading { .. })
    }
}

/// A press on the button that started a recording.
struct Press {
    /// Held past [`HOLD`], so the release stops the recording.
    held: bool,
    _timer: Task<()>,
}

/// The composer's recording, dictation button, and adjacent status
/// display.
pub struct Dictation {
    speech: Entity<SpeechState>,
    textarea: Entity<TextareaState>,
    /// The session that receives the message. Recognition favors its
    /// vocabulary.
    session: Rc<RefCell<Option<WeakEntity<LiveSession>>>>,
    recording: Option<Recording>,
    download: Option<Download>,
    press: Option<Press>,
    _subscriptions: Vec<Subscription>,
}

impl Dictation {
    pub fn new(
        textarea: Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let session = Rc::default();
        let recognizer = ArkoRecognizer {
            owner: cx.weak_entity(),
            window: window.window_handle(),
            session: Rc::clone(&session),
        };
        let input = cx
            .try_global::<Speech>()
            .and_then(|speech| speech.input.clone());
        let speech = cx.new(|cx| {
            let state = SpeechState::new(cx)
                .recognizer(recognizer)
                // Windows' own recognizer sends the audio to Microsoft.
                .system_fallback(false)
                .stop_timeout(LAST_WORDS)
                // Last words that don't come in time end it as a failure,
                // not as if they had come.
                .timeout_is_error(true);
            match input {
                Some(input) => state.input(input),
                None => state,
            }
        });
        let ours = window.window_handle();
        let this = cx.weak_entity();
        let subscriptions = vec![
            cx.subscribe_in(&speech, window, Self::on_speech_event),
            // Enter can end composition without changing the text. Every
            // redraw is a chance to insert the queued words.
            cx.observe_in(&textarea, window, |this, _, window, cx| {
                this.drain(window, cx)
            }),
            // The button and the waveform follow the state.
            cx.observe(&speech, |_, _, cx| cx.notify()),
            cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle() == ours {
                    this.update(cx, |this, cx| this.intercept(event, window, cx))
                        .ok();
                }
            }),
        ];
        Self {
            speech,
            textarea,
            session,
            recording: None,
            download: None,
            press: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn speech(&self) -> &Entity<SpeechState> {
        &self.speech
    }

    /// Sets the session whose words recordings favor. A new session's
    /// message box has no session yet.
    pub fn set_session(&mut self, session: Option<WeakEntity<LiveSession>>) {
        *self.session.borrow_mut() = session;
    }

    /// Returns whether a recording is active. This includes the time it
    /// takes to insert the last words and drain the queue.
    pub fn is_recording(&self, cx: &App) -> bool {
        self.recording.is_some() || self.speech.read(cx).status().is_active()
    }

    /// Starts recording unless a recording or model download is already
    /// in progress.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.download.is_none() && !self.is_recording(cx) {
            self.speech.update(cx, |speech, cx| speech.start(cx));
        }
    }

    /// Stops recording and lets the recognizer finish the last words.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.press = None;
        self.speech.update(cx, |speech, cx| speech.stop(cx));
    }

    /// Ends the recording before replacing all text with another draft, a
    /// message to edit, or a history entry. Words already inserted stay
    /// with the old text. Discards pending words, including queued ones.
    pub fn end(&mut self, cx: &mut Context<Self>) {
        self.clear_tentative(cx);
        self.recording = None;
        self.press = None;
        self.speech.update(cx, |speech, cx| speech.cancel(cx));
    }

    /// Cancels recording immediately on Esc and discards queued words.
    /// Removes the words already inserted unless another edit changed the
    /// text. In that case all inserted words stay.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.press = None;
        self.clear_tentative(cx);
        let owned = self.recording.take().and_then(|recording| recording.owned);
        let revision = self.textarea.read(cx).revision();
        if let Some(owned) = owned.filter(|owned| owned.revision == revision) {
            self.textarea.update(cx, |textarea, cx| {
                for range in owned.ranges.into_iter().rev() {
                    textarea.set_selected_range(range, cx);
                    textarea.replace("", window, cx);
                }
            });
        }
        self.speech.update(cx, |speech, cx| speech.cancel(cx));
        cx.notify();
    }

    /// Handles Esc and the send key during recording before the keymap
    /// (including Vim) or menus see them. This applies to both the box
    /// and the button unless an input method is composing.
    ///
    /// Esc cancels. The send key stops recording so the last words arrive
    /// before the user can send the message.
    fn intercept(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_recording(cx) {
            return;
        }
        let ours = event
            .context_stack
            .iter()
            .any(|context| context.contains(crate::composer::CONTEXT) || context.contains(CONTEXT));
        if !ours || self.is_composing(window, cx) {
            return;
        }
        let keystroke = &event.keystroke;
        if keystroke.key == "escape" && !keystroke.modifiers.modified() {
            self.cancel(window, cx);
        } else if keystroke.key == "enter" && self.sends(keystroke.modifiers, cx) {
            self.stop(cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    /// Checks whether Enter with `modifiers` sends a message.
    fn sends(&self, modifiers: Modifiers, cx: &App) -> bool {
        let rest = Modifiers {
            shift: false,
            ..modifiers
        };
        let secondary = rest == Modifiers::secondary_key();
        (secondary || rest == Modifiers::none())
            && self
                .textarea
                .read(cx)
                .is_submit_chord(secondary, modifiers.shift)
    }

    /// Checks whether an input method is composing text in the box.
    fn is_composing(&self, window: &mut Window, cx: &mut App) -> bool {
        self.textarea.update(cx, |textarea, cx| {
            textarea.marked_text_range(window, cx).is_some()
        })
    }

    /// Starts recording on a button press or stops the current recording.
    fn press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let speech = self.speech.read(cx);
        let (status, available) = (speech.status(), speech.is_available(cx));
        if status.is_capturing() {
            self.stop(cx);
            return;
        }
        if self.is_recording(cx) || !available {
            return;
        }
        // The words go where the caret is, and Esc reaches the box.
        self.textarea
            .update(cx, |textarea, cx| textarea.focus(window, cx));
        self.start(cx);
        if !self.is_recording(cx) {
            return;
        }
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            this.update(cx, |this, _| {
                if let Some(press) = &mut this.press {
                    press.held = true;
                }
            })
            .ok();
        });
        self.press = Some(Press {
            held: false,
            _timer: timer,
        });
    }

    /// Stops the recording on release if the press lasted longer than
    /// [`HOLD`]. A shorter press leaves the recording on.
    fn release(&mut self, cx: &mut Context<Self>) {
        if self.press.take().is_some_and(|press| press.held) {
            self.stop(cx);
        }
    }

    fn on_speech_event(
        &mut self,
        _: &Entity<SpeechState>,
        event: &SpeechEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SpeechEvent::Started => {
                self.recording = Some(Recording {
                    owned: Some(Owned {
                        ranges: Vec::new(),
                        revision: self.textarea.read(cx).revision(),
                    }),
                    wrote: false,
                    tentative: SharedString::default(),
                    shown: true,
                    after: None,
                    preparing: None,
                    queue: String::new(),
                    ended: None,
                });
            }
            SpeechEvent::Partial(_) => {}
            // Its words are the user's once its queue is in.
            SpeechEvent::Final(_) => {
                self.press = None;
                self.clear_tentative(cx);
                if let Some(recording) = &mut self.recording {
                    recording.ended = Some(Ended::Finished);
                }
                self.drain(window, cx);
            }
            SpeechEvent::Cancelled => {
                self.clear_tentative(cx);
                self.recording = None;
                self.press = None;
            }
            SpeechEvent::Error(error) => {
                self.press = None;
                self.clear_tentative(cx);
                match &mut self.recording {
                    Some(recording) => {
                        recording.ended = Some(Ended::Failed(error.clone()));
                        self.drain(window, cx);
                    }
                    None => self.failed(error, false, window, cx),
                }
            }
        }
        cx.notify();
    }

    /// Handles a dictation event after the kit has processed it.
    fn heard(&mut self, event: &DictationEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        match event {
            DictationEvent::Preparing(step) => recording.preparing = Some(*step),
            DictationEvent::Listening => recording.preparing = None,
            DictationEvent::Text { settled, tentative } => {
                recording.queue.push_str(settled);
                recording.tentative = tentative.clone().into();
                recording.shown = false;
                self.drain(window, cx);
            }
            DictationEvent::Done | DictationEvent::Failed(_) => {}
        }
        cx.notify();
    }

    /// Clears tentative words from the box and the recording.
    fn clear_tentative(&mut self, cx: &mut Context<Self>) {
        if let Some(recording) = &mut self.recording {
            recording.tentative = SharedString::default();
        }
        self.textarea
            .update(cx, |textarea, cx| textarea.clear_tentative_text(cx));
    }

    fn before_caret(&self, cx: &App) -> Option<char> {
        let textarea = self.textarea.read(cx);
        textarea.text().chars_at(textarea.cursor()).prev()
    }

    /// Shows the latest words at the caret and inserts the queued words
    /// unless an input method is composing. If the caret moved or
    /// composition finished, use the character now before the caret to
    /// choose the spacing. Once the kit stops recording, finish inserting
    /// queued words before ending the recording.
    fn drain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((queued, shown, after)) = self.recording.as_ref().map(|recording| {
            (
                !recording.queue.is_empty(),
                recording.shown,
                recording.after,
            )
        }) else {
            return;
        };
        let moved = shown && self.before_caret(cx) != after;
        if queued || !shown || moved {
            if self.is_composing(window, cx) {
                return;
            }
            self.put_in(window, cx);
        }
        let ended = self
            .recording
            .as_ref()
            .is_some_and(|recording| recording.ended.is_some());
        if ended {
            let ended = self.recording.take().and_then(|recording| recording.ended);
            if let Some(Ended::Failed(error)) = ended {
                self.failed(&error, true, window, cx);
            }
            cx.notify();
        }
    }

    /// Shows queued and tentative words as tentative text at the current
    /// caret. Commits the queued words and tracks the inserted ranges
    /// until another edit changes the text.
    fn put_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((wrote, queue, tentative)) = self.recording.as_ref().map(|recording| {
            (
                recording.wrote,
                recording.queue.clone(),
                recording.tentative.clone(),
            )
        }) else {
            return;
        };
        let before = self.textarea.read(cx).revision();
        let (at, len, landed, after) = self.textarea.update(cx, |textarea, cx| {
            let at = textarea.cursor();
            let text = textarea.text().to_string();
            let previous = text[..at].chars().next_back();
            let settled = spaced(previous, wrote, &queue);
            let last = settled.chars().next_back().or(previous);
            let tentative = spaced(last, wrote || !settled.is_empty(), &tentative);
            textarea.set_tentative_text(format!("{settled}{tentative}"), cx);
            if settled.is_empty() || !textarea.commit_tentative_text(settled.len(), window, cx) {
                return (at, 0, false, textarea.revision());
            }
            // The words, in one piece where the caret was.
            let landed = textarea.cursor() == at + settled.len()
                && textarea.text().to_string().get(at..at + settled.len())
                    == Some(settled.as_str());
            (at, settled.len(), landed, textarea.revision())
        });
        let joins = self.before_caret(cx);
        let Some(recording) = &mut self.recording else {
            return;
        };
        recording.shown = true;
        recording.after = joins;
        if len == 0 {
            return;
        }
        recording.queue.clear();
        recording.wrote = true;
        recording.owned = recording
            .owned
            .take()
            .filter(|owned| owned.revision == before && landed)
            .map(|mut owned| {
                own(&mut owned.ranges, at, len);
                owned.revision = after;
                owned
            });
    }

    /// Reports why a recording ended or couldn't start in Arko's own
    /// words. Offers to download a missing model.
    fn failed(
        &mut self,
        error: &SpeechError,
        started: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if error.is_timeout() {
            window.push_notification(Notification::warning(TOO_SLOW), cx);
            return;
        }
        let words = match error {
            SpeechError::Recognizer(error) => match error.downcast_ref::<DictationError>() {
                Some(DictationError::NeedsDownload(download)) => {
                    return self.offer_download(*download, window, cx);
                }
                Some(busy @ DictationError::Busy) => {
                    window.push_notification(curly(&busy.to_string()), cx);
                    return;
                }
                Some(other) => other.to_string(),
                None => error.to_string(),
            },
            SpeechError::NoInputDevice => "No microphone found.".into(),
            SpeechError::PermissionDenied => MICROPHONE_DENIED.into(),
            SpeechError::Input(error) if started => format!("The microphone stopped ({error})."),
            SpeechError::Input(error) => format!("Couldn't open the microphone ({error})."),
            SpeechError::Unsupported => DictationError::Unavailable.to_string(),
        };
        window.push_notification(Notification::error(curly(&words)), cx);
    }

    /// Asks before `download`, unless Arko's settings download without
    /// asking.
    fn offer_download(
        &mut self,
        download: arko::dictation::Download,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cx.global::<Speech>().service.downloads_without_asking() {
            return self.download(download, window, cx);
        }
        let this = cx.weak_entity();
        let offer = curly(&download.offer());
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(download.title())
                .description(offer.clone())
                .confirm()
                .ok_text(DOWNLOAD)
                .cancel_text(CANCEL)
                .on_ok(move |_, window, cx| {
                    this.update(cx, |this, cx| this.download(download, window, cx))
                        .ok();
                    true
                })
        });
    }

    /// Downloads and loads the models without recording. Progress appears
    /// beside the message box.
    fn download(
        &mut self,
        download: arko::dictation::Download,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.download.is_some() {
            return;
        }
        let (sender, mut updates) = mpsc::unbounded_channel();
        let service = cx.global::<Speech>().service.clone();
        let sink: Sink = Box::new(move |update| {
            let _ = sender.send(update.event);
        });
        let opened = match service.open(options(true), sink, None) {
            Ok(opened) => opened,
            Err(error) => {
                let error = SpeechError::recognizer(error);
                return self.failed(&error, false, window, cx);
            }
        };
        let events = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = updates.recv().await {
                let went = this.update_in(cx, |this, window, cx| {
                    this.download_event(event, window, cx)
                });
                if went.is_err() {
                    return;
                }
            }
        });
        self.download = Some(Download {
            _opened: opened,
            step: download.first_step(),
            came: (false, false),
            _events: events,
        });
        cx.notify();
    }

    fn download_event(
        &mut self,
        event: DictationEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DictationEvent::Preparing(step) => {
                if let Some(download) = &mut self.download {
                    download.step = step;
                    match step {
                        Preparing::Downloading {
                            model: ModelKind::Speech,
                            ..
                        } => download.came.0 = true,
                        Preparing::Downloading {
                            model: ModelKind::Cleanup,
                            ..
                        } => download.came.1 = true,
                        _ => {}
                    }
                }
            }
            // The models are ready. They stay loaded a while, and the
            // microphone waits for the button. Nothing came when another
            // window finished the download first, so nothing is said.
            DictationEvent::Listening | DictationEvent::Done => {
                let came = self.download.take().map(|download| download.came);
                if let Some((speech, cleanup)) = came.filter(|came| *came != (false, false)) {
                    window.push_notification(downloaded(speech, cleanup), cx);
                }
            }
            DictationEvent::Failed(why) => {
                self.download = None;
                window.push_notification(Notification::error(curly(&why)), cx);
            }
            DictationEvent::Text { .. } => {}
        }
        cx.notify();
    }

    /// Stops an active transfer. The next download resumes it. Once the
    /// transfer finishes and model preparation starts, even a click
    /// already in flight has no effect.
    pub(crate) fn cancel_download(&mut self, cx: &mut Context<Self>) {
        if self.download.as_ref().is_some_and(Download::is_downloading) {
            self.download = None;
            cx.notify();
        }
    }

    fn step(&self) -> Option<Preparing> {
        if let Some(download) = &self.download {
            return Some(download.step);
        }
        self.recording.as_ref()?.preparing
    }

    /// Returns the download or model preparation step shown beside the
    /// button. Recognized words appear in the message box.
    pub fn words(&self) -> Option<SharedString> {
        self.step().map(|step| step.label().into())
    }
}

impl Render for Dictation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let speech = self.speech.read(cx);
        let status = speech.status();
        let shown = speech.has_recognizer();
        // A new recording waits for the last one's queued words to go in.
        let waits = self.recording.is_some() && !status.is_active();
        let listening = status.is_capturing()
            && self
                .recording
                .as_ref()
                .is_some_and(|recording| recording.preparing.is_none());
        let step = self.step();
        let muted = cx.theme().muted_foreground;
        h_flex()
            .id("dictation")
            .key_context(CONTEXT)
            .flex_1()
            .min_w_0()
            .justify_end()
            .gap_2()
            .children(step.map(|step| {
                // Downloading shows its count. The steps after it have none,
                // so the label shimmers (still, with reduced motion).
                let words: AnyElement =
                    if !matches!(step, Preparing::Downloading { .. }) && !cx.reduce_motion() {
                        div()
                            .id("dictation-shimmer")
                            .test_support()
                            .child(
                                ShimmerText::new(step.label())
                                    .id("dictation-shimmer-text")
                                    .max_fps(SHIMMER_FPS),
                            )
                            .into_any_element()
                    } else {
                        SharedString::from(step.label()).into_any_element()
                    };
                div()
                    .id("dictation-words")
                    .test_support()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .text_sm()
                    .text_color(muted)
                    .child(words)
            }))
            .when(status.is_capturing(), |this| {
                this.child(
                    div()
                        .id("dictation-waveform")
                        .test_support()
                        .flex_none()
                        .when(listening, |this| {
                            this.role(Role::Status).aria_label("Listening")
                        })
                        .child(SpeechWaveform::new(&self.speech).w(px(48.)).xsmall()),
                )
            })
            .map(|this| match &self.download {
                Some(download) if download.is_downloading() => this.child(
                    Button::new("cancel-download")
                        .ghost()
                        .small()
                        .compact()
                        .icon(IconName::Close)
                        .tooltip("Cancel download")
                        .accessibility_label("Cancel download")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_download(cx))),
                ),
                Some(_) => this,
                None if shown => this.child(
                    // Handle pointer presses here. Start on press, toggle on click,
                    // and record while held on a long press. Leave the kit's click
                    // handler for keyboard activation.
                    div()
                        .id("dictate")
                        .test_support()
                        .flex_none()
                        .capture_any_mouse_down(cx.listener(
                            |this, event: &MouseDownEvent, window, cx| {
                                if event.button == MouseButton::Left {
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    this.press(window, cx);
                                }
                            },
                        ))
                        .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, _, cx| {
                            if event.button == MouseButton::Left {
                                cx.stop_propagation();
                                this.release(cx);
                            }
                        }))
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.release(cx)),
                        )
                        .child(SpeechButton::new(&self.speech).small().disabled(waits)),
                ),
                None => this,
            })
    }
}

/// Adds a leading space to the recording's first words if `text` would
/// otherwise touch a non-whitespace character before the caret.
fn spaced(before: Option<char>, wrote: bool, text: &str) -> String {
    let joins = !wrote
        && !text.starts_with(char::is_whitespace)
        && before.is_some_and(|c| !c.is_whitespace());
    if joins && !text.is_empty() {
        format!(" {text}")
    } else {
        text.to_string()
    }
}

/// Updates `ranges` after the recording inserts `len` bytes at `at`.
/// Shifts later ranges, extends the range containing the insertion, and
/// merges any ranges that touch the new words.
fn own(ranges: &mut Vec<Range<usize>>, at: usize, len: usize) {
    for range in ranges.iter_mut() {
        if range.start >= at {
            range.start += len;
            range.end += len;
        } else if range.end > at {
            range.end += len;
        }
    }
    ranges.push(at..at + len);
    ranges.sort_by_key(|range| range.start);
    let mut joined: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges.drain(..) {
        match joined.last_mut() {
            Some(last) if last.end >= range.start => last.end = last.end.max(range.end),
            _ => joined.push(range),
        }
    }
    *ranges = joined;
}

#[cfg(test)]
mod tests {
    use super::{own, spaced};

    #[test]
    fn the_first_words_get_a_space_after_a_word() {
        assert_eq!(spaced(Some(':'), false, "Hello"), " Hello");
        assert_eq!(spaced(Some(' '), false, "Hello"), "Hello");
        assert_eq!(spaced(None, false, "Hello"), "Hello");
        assert_eq!(spaced(Some('a'), true, " world"), " world");
        assert_eq!(spaced(Some('a'), true, "world"), "world");
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn the_recordings_own_words_move_its_ranges() {
        let mut ranges = Vec::new();
        own(&mut ranges, 5, 3);
        assert_eq!(ranges, [5..8]);
        // Before them, they move, and the two stay apart.
        own(&mut ranges, 0, 4);
        assert_eq!(ranges, [0..4, 9..12]);
        // Right after one, it grows.
        own(&mut ranges, 12, 2);
        assert_eq!(ranges, [0..4, 9..14]);
        // Inside one, it grows.
        own(&mut ranges, 10, 1);
        assert_eq!(ranges, [0..4, 9..15]);
        // Right after one, it grows, and the one after moves.
        own(&mut ranges, 4, 5);
        assert_eq!(ranges, [0..9, 14..20]);
    }
}
