//! Test-only harness for the LSP client and service.
//!
//! [`fake_server`] runs a scripted language server in a background thread over
//! `std::io::pipe()` pairs: it speaks the real JSON-RPC framing on the wire, so
//! the client's reader/writer/handshake/failure paths are exercised without
//! spawning a process or depending on an installed server. [`FakeLauncher`]
//! wires the same fake servers into [`super::service::LspService`] through the
//! injectable launcher seam.
//!
//! Design notes:
//! - The server thread auto-handles `initialize` (reply or error, configurable)
//!   and, unless `manual_shutdown` is set, `shutdown`/`exit`; every message from
//!   the client is recorded in order for assertions, and the configured
//!   `behavior` callback sees everything after the automatic handling.
//! - `FakeProcess` implements the client's `ProcessControl` trait so the
//!   monitor thread observes a real exit code or a termination request.
//! - The server write half lives in a shared slot: `exit`/`close_output` drop
//!   it (EOF to the client), while `linger_on_close` keeps it open so a test can
//!   prove the client terminates a server that ignores shutdown.
//! - Helpers avoid environment mutation: overrides point at real placeholder
//!   files in temporary directories and the launcher ignores the program.

#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufReader, PipeWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::client::{Connection, ProcessControl};
use super::jsonrpc;
use super::lock;
use super::server::{LspServerConfig, LspSettings, ResolvedServer};

/// Default capabilities reported by the fake server: every feature the editor
/// consumes, with trigger characters and full-text sync.
pub(crate) fn fake_capabilities() -> Value {
    json!({
        "textDocumentSync": { "openClose": true, "change": 1, "save": true },
        "completionProvider": { "triggerCharacters": [".", ":", "("] },
        "hoverProvider": true,
        "definitionProvider": true,
        "documentFormattingProvider": true,
        "positionEncoding": "utf-16"
    })
}

/// Scripted behavior for one fake server instance, called for every client
/// message after the automatic `initialize`/`shutdown`/`exit` handling.
type FakeBehavior = Box<dyn FnMut(&mut FakeServerCtx<'_>, &Value) + Send>;

/// How the fake server answers the `initialize` request.
pub(crate) enum FakeInitialize {
    /// Reply with `{ "capabilities": <configured> }`.
    Reply,
    /// Reply with a JSON-RPC error.
    Error { code: i64, message: String },
    /// Do not reply at all (keeps the client in its starting phase).
    Silent,
}

/// Configuration for one fake server instance.
pub(crate) struct FakeServerConfig {
    capabilities: Value,
    initialize: FakeInitialize,
    auto_shutdown: bool,
    with_stderr: bool,
    linger_on_close: bool,
    behavior: FakeBehavior,
}

impl FakeServerConfig {
    /// A server with default capabilities and no scripted behavior.
    pub(crate) fn new() -> Self {
        Self {
            capabilities: fake_capabilities(),
            initialize: FakeInitialize::Reply,
            auto_shutdown: true,
            with_stderr: false,
            linger_on_close: false,
            behavior: Box::new(|_, _| {}),
        }
    }

    pub(crate) fn capabilities(mut self, capabilities: Value) -> Self {
        self.capabilities = capabilities;
        self
    }

    pub(crate) fn initialize_error(mut self, code: i64, message: &str) -> Self {
        self.initialize = FakeInitialize::Error {
            code,
            message: message.to_owned(),
        };
        self
    }

    pub(crate) fn silent_initialize(mut self) -> Self {
        self.initialize = FakeInitialize::Silent;
        self
    }

    /// Do not auto-answer `shutdown`/`exit`; the behavior callback decides.
    pub(crate) fn manual_shutdown(mut self) -> Self {
        self.auto_shutdown = false;
        self
    }

    /// Provide a stderr pipe the behavior can write failure text into.
    pub(crate) fn with_stderr(mut self) -> Self {
        self.with_stderr = true;
        self
    }

    /// On EOF from the client keep the output pipe open (simulates a server
    /// that ignores shutdown and lingers); the client must terminate it.
    pub(crate) fn linger_on_close(mut self) -> Self {
        self.linger_on_close = true;
        self
    }

    /// Script handler invoked for every client message after the automatic
    /// `initialize`/`shutdown`/`exit` handling.
    pub(crate) fn behavior<F>(mut self, behavior: F) -> Self
    where
        F: FnMut(&mut FakeServerCtx<'_>, &Value) + Send + 'static,
    {
        self.behavior = Box::new(behavior);
        self
    }
}

/// One fake server's process state; implements the client's `ProcessControl`.
pub(crate) struct FakeProcess {
    state: Mutex<FakeProcessState>,
    changed: Condvar,
}

struct FakeProcessState {
    exited: bool,
    exit_code: Option<i32>,
    terminated: bool,
}

impl FakeProcess {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FakeProcessState {
                exited: false,
                exit_code: None,
                terminated: false,
            }),
            changed: Condvar::new(),
        })
    }

    fn exit(&self, code: Option<i32>) {
        let mut state = lock(&self.state);
        state.exited = true;
        state.exit_code = code;
        self.changed.notify_all();
    }

    pub(crate) fn is_terminated(&self) -> bool {
        lock(&self.state).terminated
    }

    pub(crate) fn has_exited(&self) -> bool {
        lock(&self.state).exited
    }
}

impl ProcessControl for FakeProcess {
    fn wait(&self) -> Option<i32> {
        let mut state = lock(&self.state);
        loop {
            if state.exited {
                return state.exit_code;
            }
            if state.terminated {
                return None;
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner());
        }
    }

    fn terminate(&self) {
        let mut state = lock(&self.state);
        state.terminated = true;
        self.changed.notify_all();
    }
}

/// Handle to a running fake server for scripted behavior and assertions.
pub(crate) struct FakeServerCtx<'a> {
    writer: &'a Arc<Mutex<Option<PipeWriter>>>,
    stderr: &'a mut Option<PipeWriter>,
    process: &'a Arc<FakeProcess>,
    exited: bool,
}

impl FakeServerCtx<'_> {
    /// Send one framed JSON message to the client.
    pub(crate) fn send(&mut self, message: Value) {
        write_framed(self.writer, &message);
    }

    /// Send raw bytes to the client (malformed framing / malformed JSON tests).
    pub(crate) fn send_raw(&mut self, bytes: &[u8]) {
        let mut guard = lock(self.writer);
        if let Some(writer) = guard.as_mut() {
            let _ = writer.write_all(bytes);
            let _ = writer.flush();
        }
    }

    /// Reply to a client request with a result.
    pub(crate) fn reply(&mut self, request: &Value, result: Value) {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        self.send(jsonrpc::response_result(id, result));
    }

    /// Reply to a client request with an error.
    pub(crate) fn reply_error(&mut self, request: &Value, code: i64, message: &str) {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        self.send(jsonrpc::response_error(id, code, message));
    }

    /// Send a notification to the client.
    pub(crate) fn notify(&mut self, method: &str, params: Value) {
        self.send(jsonrpc::notification(method, params));
    }

    /// Send a server→client request (the client auto-replies).
    pub(crate) fn request(&mut self, id: i64, method: &str, params: Value) {
        self.send(jsonrpc::request(id, method, params));
    }

    /// Write text to the stderr pipe (requires `with_stderr`).
    pub(crate) fn write_stderr(&mut self, text: &str) {
        if let Some(pipe) = self.stderr.as_mut() {
            let _ = pipe.write_all(text.as_bytes());
            let _ = pipe.flush();
        }
    }

    /// Close the output pipe (EOF to the client) but leave the process
    /// "running" so the client has to decide whether to terminate it.
    pub(crate) fn close_output(&mut self) {
        let writer = lock(self.writer).take();
        drop(writer);
    }

    /// Close the output/stderr pipes and report `code` as the process exit
    /// status; the server loop stops after the behavior returns.
    pub(crate) fn exit(&mut self, code: Option<i32>) {
        self.exited = true;
        let writer = lock(self.writer).take();
        drop(writer);
        let stderr = self.stderr.take();
        drop(stderr);
        self.process.exit(code);
    }

    /// Whether [`Self::exit`] was called (stops the server loop).
    pub(crate) fn has_exited(&self) -> bool {
        self.exited
    }
}

/// Observations and controls for one fake server.
#[derive(Clone)]
pub(crate) struct FakeHandle {
    recorded: Arc<Mutex<Vec<Value>>>,
    process: Arc<FakeProcess>,
    /// Kept so a lingering server's write half stays open until the test drops
    /// the handle.
    writer: Arc<Mutex<Option<PipeWriter>>>,
}

impl FakeHandle {
    /// Every message received from the client so far, in order.
    pub(crate) fn messages(&self) -> Vec<Value> {
        lock(&self.recorded).clone()
    }

    /// Methods of received messages that carry one (notifications and
    /// requests), in order.
    pub(crate) fn methods(&self) -> Vec<String> {
        self.messages()
            .iter()
            .filter_map(|message| {
                message
                    .get("method")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect()
    }

    /// Poll until `predicate` holds over the recorded messages or `timeout`
    /// elapses.
    pub(crate) fn wait_until(
        &self,
        timeout: Duration,
        predicate: impl Fn(&[Value]) -> bool,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if predicate(&lock(&self.recorded)) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// Wait until a message with `method` has been received.
    pub(crate) fn wait_for_method(&self, method: &str, timeout: Duration) -> bool {
        self.wait_until(timeout, |messages| {
            messages
                .iter()
                .any(|message| message.get("method").and_then(Value::as_str) == Some(method))
        })
    }

    /// Wait until at least `count` messages with `method` have been received.
    pub(crate) fn wait_for_method_count(
        &self,
        method: &str,
        count: usize,
        timeout: Duration,
    ) -> bool {
        self.wait_until(timeout, |messages| {
            messages
                .iter()
                .filter(|message| message.get("method").and_then(Value::as_str) == Some(method))
                .count()
                >= count
        })
    }

    /// First received message with `method`.
    pub(crate) fn message_with_method(&self, method: &str) -> Option<Value> {
        self.messages()
            .into_iter()
            .find(|message| message.get("method").and_then(Value::as_str) == Some(method))
    }

    /// All received requests (messages that carry both a method and an id).
    pub(crate) fn requests(&self) -> Vec<Value> {
        self.messages()
            .into_iter()
            .filter(|message| {
                message.get("method").is_some() && message.get("id").is_some_and(|id| !id.is_null())
            })
            .collect()
    }

    /// Responses the client sent to server→client requests (messages with an
    /// id and a result/error but no method), as `(id, result-or-error)` pairs.
    pub(crate) fn client_responses(&self) -> Vec<(Value, Value)> {
        self.messages()
            .into_iter()
            .filter(|message| message.get("method").is_none())
            .filter_map(|message| {
                let id = message.get("id")?.clone();
                let payload = message
                    .get("result")
                    .or_else(|| message.get("error"))
                    .cloned()?;
                Some((id, payload))
            })
            .collect()
    }

    pub(crate) fn count_method(&self, method: &str) -> usize {
        self.methods()
            .iter()
            .filter(|received| received.as_str() == method)
            .count()
    }

    /// Whether the client terminated the fake process tree.
    pub(crate) fn is_terminated(&self) -> bool {
        self.process.is_terminated()
    }

    pub(crate) fn is_exited(&self) -> bool {
        self.process.has_exited()
    }

    pub(crate) fn wait_terminated(&self, timeout: Duration) -> bool {
        wait_until(timeout, || self.process.is_terminated())
    }

    pub(crate) fn process(&self) -> Arc<FakeProcess> {
        Arc::clone(&self.process)
    }

    /// Send a framed message to the client directly from the test thread.
    ///
    /// Used to release a `silent_initialize` server (reply to the recorded
    /// `initialize` request) or to deliver a deliberately late response.
    pub(crate) fn send_message(&self, message: Value) {
        write_framed(&self.writer, &message);
    }
}

/// Create an in-memory fake server: returns the client-side [`Connection`] and
/// a [`FakeHandle`] for assertions/scripting.
pub(crate) fn fake_server(config: FakeServerConfig) -> (Connection, FakeHandle) {
    let (client_out_r, client_out_w) = std::io::pipe().expect("pipe for client stdout");
    let (server_out_r, server_out_w) = std::io::pipe().expect("pipe for server stdout");
    let (stderr_reader, stderr_writer) = if config.with_stderr {
        let (reader, writer) = std::io::pipe().expect("pipe for stderr");
        (Some(reader), Some(writer))
    } else {
        (None, None)
    };
    let process = FakeProcess::new();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let server_writer = Arc::new(Mutex::new(Some(server_out_w)));
    let handle = FakeHandle {
        recorded: Arc::clone(&recorded),
        process: Arc::clone(&process),
        writer: Arc::clone(&server_writer),
    };
    let connection = Connection {
        outgoing: Box::new(client_out_w),
        incoming: Box::new(server_out_r),
        stderr: stderr_reader.map(|reader| Box::new(reader) as Box<dyn std::io::Read + Send>),
        process: Arc::clone(&process) as Arc<dyn ProcessControl>,
    };
    spawn_fake_server(
        config,
        client_out_r,
        server_writer,
        stderr_writer,
        process,
        recorded,
    );
    (connection, handle)
}

fn spawn_fake_server(
    config: FakeServerConfig,
    client_out_r: std::io::PipeReader,
    server_writer: Arc<Mutex<Option<PipeWriter>>>,
    mut stderr_writer: Option<PipeWriter>,
    process: Arc<FakeProcess>,
    recorded: Arc<Mutex<Vec<Value>>>,
) {
    let FakeServerConfig {
        capabilities,
        initialize,
        auto_shutdown,
        with_stderr: _,
        linger_on_close,
        mut behavior,
    } = config;
    thread::spawn(move || {
        let mut reader = BufReader::new(client_out_r);
        let mut exited = false;
        // The client never sends malformed frames; anything else ends the
        // scripted session.
        while let Ok(jsonrpc::ReadOutcome::Message(message)) = jsonrpc::read_message(&mut reader) {
            lock(&recorded).push(message.clone());
            let method = message
                .get("method")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let mut ctx = FakeServerCtx {
                writer: &server_writer,
                stderr: &mut stderr_writer,
                process: &process,
                exited: false,
            };
            let mut handled = false;
            match method.as_deref() {
                Some("initialize") => {
                    handled = true;
                    match &initialize {
                        FakeInitialize::Reply => {
                            ctx.reply(&message, json!({ "capabilities": capabilities.clone() }))
                        }
                        FakeInitialize::Error {
                            code,
                            message: text,
                        } => ctx.reply_error(&message, *code, text),
                        FakeInitialize::Silent => {}
                    }
                }
                Some("shutdown") if auto_shutdown => {
                    handled = true;
                    ctx.reply(&message, Value::Null);
                }
                Some("exit") if auto_shutdown => {
                    handled = true;
                    ctx.exit(Some(0));
                }
                _ => {}
            }
            if !handled {
                behavior(&mut ctx, &message);
            }
            if ctx.has_exited() {
                exited = true;
                break;
            }
        }
        if !exited && !linger_on_close {
            // Client closed stdin (shutdown or drop): close our output and
            // report a clean exit so the client's monitor wakes.
            let writer = lock(&server_writer).take();
            drop(writer);
            let stderr = stderr_writer.take();
            drop(stderr);
            process.exit(Some(0));
        }
    });
}

/// Write one framed message to the fake server's output slot.
fn write_framed(writer: &Mutex<Option<PipeWriter>>, message: &Value) {
    let mut guard = lock(writer);
    if let Some(writer) = guard.as_mut() {
        let _ = jsonrpc::write_message(writer, message);
    }
}

/// Build a JSON-RPC error response for a server request id.
pub(crate) fn error_response(id: i64, code: i64, message: &str) -> Value {
    jsonrpc::response_error(json!(id), code, message)
}

// ---------------------------------------------------------------------------
// Injectable launcher for service tests
// ---------------------------------------------------------------------------

struct LauncherRoute {
    tag: String,
    factory: Box<dyn Fn() -> FakeServerConfig + Send>,
}

struct LauncherState {
    routes: HashMap<String, LauncherRoute>,
    handles: Vec<(String, FakeHandle)>,
    roots: Vec<Option<PathBuf>>,
    configs: Vec<LspServerConfig>,
}

/// Test launcher that maps override commands to fake-server factories and
/// records every handle/root it produced.
#[derive(Clone)]
pub(crate) struct FakeLauncher {
    inner: Arc<Mutex<LauncherState>>,
}

impl FakeLauncher {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(LauncherState {
                routes: HashMap::new(),
                handles: Vec::new(),
                roots: Vec::new(),
                configs: Vec::new(),
            })),
        }
    }

    /// Register a fake server for override command `command` under `tag`.
    /// The factory runs on every spawn (restart starts a fresh fake server).
    pub(crate) fn route<F>(&self, command: &str, tag: &str, factory: F)
    where
        F: Fn() -> FakeServerConfig + Send + 'static,
    {
        lock(&self.inner).routes.insert(
            command.to_owned(),
            LauncherRoute {
                tag: tag.to_owned(),
                factory: Box::new(factory),
            },
        );
    }

    /// The launcher closure to pass to `LspService::with_test_launcher`.
    pub(crate) fn launcher(
        &self,
    ) -> impl Fn(&ResolvedServer, Option<&Path>) -> Result<Connection, String> + Send + Sync + 'static
    {
        let inner = Arc::clone(&self.inner);
        move |server: &ResolvedServer, root: Option<&Path>| {
            let command = server.config.command.clone();
            let (tag, config) = {
                let state = lock(&inner);
                let route = state
                    .routes
                    .get(&command)
                    .ok_or_else(|| format!("fake launcher has no route for `{command}`"))?;
                (route.tag.clone(), (route.factory)())
            };
            let (connection, handle) = fake_server(config);
            let mut state = lock(&inner);
            state.handles.push((tag, handle));
            state.roots.push(root.map(Path::to_path_buf));
            state.configs.push(server.config.clone());
            Ok(connection)
        }
    }

    /// All fake-server handles spawned under `tag`, in launch order.
    pub(crate) fn handles(&self, tag: &str) -> Vec<FakeHandle> {
        lock(&self.inner)
            .handles
            .iter()
            .filter(|(handle_tag, _)| handle_tag == tag)
            .map(|(_, handle)| handle.clone())
            .collect()
    }

    /// The most recently spawned handle under `tag`.
    pub(crate) fn last_handle(&self, tag: &str) -> Option<FakeHandle> {
        self.handles(tag).pop()
    }

    /// Number of servers launched under `tag`.
    pub(crate) fn spawn_count(&self, tag: &str) -> usize {
        self.handles(tag).len()
    }

    /// Roots passed to the launcher, in launch order.
    pub(crate) fn roots(&self) -> Vec<Option<PathBuf>> {
        lock(&self.inner).roots.clone()
    }

    /// Server configs passed to the launcher, in launch order.
    pub(crate) fn configs(&self) -> Vec<LspServerConfig> {
        lock(&self.inner).configs.clone()
    }
}

// ---------------------------------------------------------------------------
// Settings/command helpers
// ---------------------------------------------------------------------------

/// Create a placeholder executable file for `language_id` under `dir` and
/// return its absolute path as a command string.
///
/// The injected launcher never executes it; it only needs to exist so the
/// registry's override resolution succeeds without consulting `PATH`.
pub(crate) fn fake_command(dir: &Path, language_id: &str) -> String {
    let path = dir.join(format!("fake-{language_id}-server"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create fake command dir");
    }
    std::fs::write(&path, b"fake server placeholder").expect("write fake command");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake command");
    }
    path.to_string_lossy().into_owned()
}

/// An enabled [`LspSettings`] with the given overrides (and no others).
pub(crate) fn settings_with_servers(
    servers: impl IntoIterator<Item = (&'static str, LspServerConfig)>,
) -> LspSettings {
    LspSettings {
        enabled: true,
        format_on_save: false,
        servers: servers
            .into_iter()
            .map(|(language_id, config)| (language_id.to_owned(), config))
            .collect(),
    }
}

/// One override config.
pub(crate) fn server_config(command: &str, args: &[&str]) -> LspServerConfig {
    LspServerConfig {
        command: command.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
    }
}

/// Poll `check` until it returns `true` or `timeout` elapses.
pub(crate) fn wait_until(timeout: Duration, mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if check() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
}
