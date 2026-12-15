//! Test helpers run Arko's mock model server on a separate runtime and
//! real sessions in a temporary Arko folder. GPUI's test executor can
//! wait for work on the engine threads.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arko::testing::{ModelServer, Respond};
use gpui_kit::TestAppContext;

use crate::backend::{Configure, SessionId};

/// How long a test waits for the engine before it fails.
pub const WAIT: Duration = Duration::from_secs(30);

/// An answer the mock model server gives a request.
pub type Answer = Pin<Box<dyn Future<Output = String> + Send>>;

/// Arko's mock model server and the request bodies it received. It needs
/// its own runtime because the app's GPUI tests have none.
pub struct Mock {
    runtime: tokio::runtime::Runtime,
    server: Option<ModelServer>,
    pub bodies: Arc<Mutex<Vec<String>>>,
}

impl Mock {
    /// Starts a server that calls `respond` with each request's index and
    /// body. Use `arko::testing::reply` or a related helper for the
    /// answer.
    pub fn start(respond: impl Fn(usize, String) -> Answer + Send + Sync + 'static) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let bodies: Arc<Mutex<Vec<String>>> = Arc::default();
        let respond: Arc<Respond> = {
            let bodies = bodies.clone();
            Arc::new(move |index, body: String| {
                bodies.lock().unwrap().push(body.clone());
                respond(index, body)
            })
        };
        let server = runtime.block_on(ModelServer::start(respond));
        Self {
            runtime,
            server: Some(server),
            bodies,
        }
    }

    /// Configures every session to use the mock client. New sessions
    /// default to luna with plain-text replies. Workers use the API key
    /// without asking unless preferences specify different billing.
    pub fn configure(&self) -> Configure {
        let client = Arc::new(self.server.as_ref().unwrap().client());
        Arc::new(move |options: &mut arko::Options| {
            options.client = Some(arko::testing::GivenClient(client.clone()));
            if options.session == arko::SessionChoice::New {
                options.model.get_or_insert_with(|| "luna".into());
                options.openai_auth = Some(arko::OpenAiAuth::ApiKey);
                options.cache_1h = Some(false);
                options.text_replies = Some(true);
                options
                    .worker_billing
                    .get_or_insert(arko::WorkerBilling::Api);
            }
        })
    }

    /// Configures the server as in [`configure`](Self::configure) but
    /// uses a ChatGPT login for OpenAI models.
    pub fn configure_chatgpt(&self) -> Configure {
        let client = Arc::new(self.server.as_ref().unwrap().chatgpt_client());
        let configure = self.configure();
        Arc::new(move |options: &mut arko::Options| {
            configure(options);
            options.client = Some(arko::testing::GivenClient(client.clone()));
            if options.session == arko::SessionChoice::New {
                options.openai_auth = Some(arko::OpenAiAuth::ChatGpt);
            }
        })
    }

    /// Checks whether any request body contained `text`.
    pub fn was_sent(&self, text: &str) -> bool {
        self.bodies
            .lock()
            .unwrap()
            .iter()
            .any(|body| body.contains(text))
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        let _inside = self.runtime.enter();
        self.server.take();
    }
}

/// Returns a model turn that replies with `text` after `delay`.
pub fn reply_after(id: &str, text: &str, delay: Duration) -> Answer {
    let reply = arko::testing::reply(id, text);
    Box::pin(async move {
        tokio::time::sleep(delay).await;
        reply
    })
}

/// Returns a model turn that replies with `text` immediately.
pub fn reply(id: &str, text: &str) -> Answer {
    let reply = arko::testing::reply(id, text);
    Box::pin(async move { reply })
}

/// Creates a real session under Arko's `root` folder with `workspace` as
/// its working directory. Sends `message` as the first message and closes
/// the session.
pub fn create_session(root: &Path, workspace: &Path, message: &str) -> SessionId {
    let mock = Mock::start(|_, _| reply("a1", "Done."));
    let mut options = arko::Options {
        root: Some(root.to_path_buf()),
        workspace: Some(workspace.to_path_buf()),
        app: "arko-studio",
        app_name: "Arko Studio",
        ..arko::Options::default()
    };
    (mock.configure())(&mut options);
    let running = arko::spawn(options, Arc::new(arko::NoPrompter));
    mock.runtime.block_on(async {
        let seam = tokio::time::timeout(WAIT, running.opened)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        seam.input
            .send(arko::Input::Message(arko::Message {
                text: message.into(),
                ..Default::default()
            }))
            .unwrap();
        tokio::time::timeout(WAIT, async {
            loop {
                let answered = seam
                    .feed
                    .subscribe()
                    .0
                    .items
                    .iter()
                    .any(|item| item.text.contains("Done."));
                if answered && !seam.feed.activity().working {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        seam.input
            .send(arko::Input::Quit(Some(Vec::new())))
            .unwrap();
        tokio::time::timeout(WAIT, running.ended)
            .await
            .unwrap()
            .unwrap();
        SessionId(seam.session.id)
    })
}

/// Runs the app until `done` returns true or fails after [`WAIT`]. The
/// engine threads run in real time while GPUI's clock advances with them.
pub fn wait_until(
    cx: &mut TestAppContext,
    what: &str,
    mut done: impl FnMut(&mut TestAppContext) -> bool,
) {
    let deadline = Instant::now() + WAIT;
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(crate::live::FRAME);
    }
}

thread_local! {
    /// Render counts by view name.
    static RENDERS: std::cell::RefCell<std::collections::BTreeMap<&'static str, usize>> =
        std::cell::RefCell::default();
}

/// Counts one draw of view `name` from its `render` method.
pub fn rendered(name: &'static str) {
    RENDERS.with(|renders| *renders.borrow_mut().entry(name).or_default() += 1);
}

/// Returns render counts by view since [`count_renders`].
pub fn renders() -> std::collections::BTreeMap<&'static str, usize> {
    RENDERS.with(|renders| renders.borrow().clone())
}

/// Resets all render counts to zero.
pub fn count_renders() {
    RENDERS.with(|renders| renders.borrow_mut().clear());
}

thread_local! {
    /// The number of attempts to open a session that began waiting for
    /// engine events.
    static ATTEMPT_WAITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts an attempt when its task starts waiting for engine events.
pub fn attempt_waits() {
    ATTEMPT_WAITS.with(|waits| waits.set(waits.get() + 1));
}

/// Returns the number of attempts that started waiting for engine events
/// on this thread.
pub fn attempts_waiting() -> usize {
    ATTEMPT_WAITS.with(std::cell::Cell::get)
}

/// A one-pixel PNG.
pub const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];
