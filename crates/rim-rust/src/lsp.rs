//! A small language-server client: rust-analyzer for Rust, and
//! yaml-language-server for YAML (CI workflows and the like). Hover, rename,
//! go to definition, references, code actions, and for YAML its diagnostics (rust-analyzer's are left out: rim runs cargo
//! itself and keeps rustc and clippy distinct).
//!
//! Each server runs as a child process speaking JSON-RPC over stdio. A reader
//! thread parses its messages into a channel; [`Client::poll`] turns them
//! into [`LspEvent`]s on the UI thread, so nothing ever blocks the editor.
//!
//! rim's columns count chars (UTF-32). Servers that only speak UTF-16 get
//! columns converted using the text last sent to them.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};

use rim_core::{
    CompletionItem, Diagnostic, DiagnosticSource, FileEdit, InlayHint, Location, Position,
    Severity, TextEdit,
};
use ropey::Rope;
use serde_json::{Value, json};

/// The language servers rim knows. Hardcoded on purpose: one per file type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Server {
    RustAnalyzer,
    Yaml,
}

impl Server {
    pub const ALL: [Server; 2] = [Server::RustAnalyzer, Server::Yaml];

    /// The server for a file, by extension.
    pub fn for_path(path: &Path) -> Option<Server> {
        match path.extension()?.to_str()? {
            "rs" => Some(Server::RustAnalyzer),
            "yaml" | "yml" => Some(Server::Yaml),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Server::RustAnalyzer => "rust-analyzer",
            Server::Yaml => "yaml-language-server",
        }
    }

    /// How to install it, for the "can't start" message.
    pub fn install_hint(self) -> &'static str {
        match self {
            Server::RustAnalyzer => "rustup component add rust-analyzer",
            Server::Yaml => "npm install -g yaml-language-server",
        }
    }

    fn args(self) -> &'static [&'static str] {
        match self {
            Server::RustAnalyzer => &[],
            Server::Yaml => &["--stdio"],
        }
    }

    fn language_id(self) -> &'static str {
        match self {
            Server::RustAnalyzer => "rust",
            Server::Yaml => "yaml",
        }
    }

    fn init_options(self) -> Value {
        match self {
            Server::RustAnalyzer => json!({
                // rim runs cargo check/clippy itself; don't build twice.
                "checkOnSave": false,
                // Own target dir, so it never waits on rim's cargo lock.
                "cargo": { "targetDir": true },
                // Inferred types of `let` bindings (and closure / pattern
                // bindings), nothing else: no parameter names, no chains.
                "inlayHints": {
                    "typeHints": { "enable": true, "hideNamedConstructor": true },
                    "parameterHints": { "enable": false },
                    "chainingHints": { "enable": false },
                    "closingBraceHints": { "enable": false },
                    "closureReturnTypeHints": { "enable": "never" },
                    "lifetimeElisionHints": { "enable": "never" },
                    "reborrowHints": { "enable": "never" },
                    "bindingModeHints": { "enable": false },
                    "discriminantHints": { "enable": "never" },
                    "expressionAdjustmentHints": { "enable": "never" },
                    "implicitDrops": { "enable": false },
                    "rangeExclusiveHints": { "enable": false },
                    "genericParameterHints": {
                        "const": { "enable": false },
                        "type": { "enable": false },
                        "lifetime": { "enable": false },
                    },
                    "maxLength": 30,
                },
                // Plain names: no `(…)` placeholders or postfix snippets to
                // tab through; auto-imports on.
                "completion": {
                    "callable": { "snippets": "none" },
                    "postfix": { "enable": false },
                    "autoimport": { "enable": true },
                },
            }),
            Server::Yaml => json!({}),
        }
    }

    /// Answers to `workspace/configuration`, by section.
    fn settings(self) -> Value {
        match self {
            Server::RustAnalyzer => Value::Null,
            // Schemas from schemastore.org: GitHub workflows, docker-compose,
            // dependabot, ... are recognised by file name.
            Server::Yaml => json!({ "yaml": {
                "validate": true,
                "hover": true,
                "completion": false,
                "format": { "enable": false },
                "schemaStore": { "enable": true },
            }}),
        }
    }

    /// Where its diagnostics go, if rim shows them.
    fn diagnostic_source(self) -> Option<DiagnosticSource> {
        match self {
            // rustc/clippy come from rim's own cargo runs, kept distinct.
            Server::RustAnalyzer => None,
            Server::Yaml => Some(DiagnosticSource::Yaml),
        }
    }
}

/// Something the editor should react to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspEvent {
    /// Hover docs (markdown), or None if there's nothing under the cursor.
    Hover(Option<String>),
    /// Edits for a rename, per file.
    Rename(Vec<FileEdit>),
    /// The server's current diagnostics for one file, replacing earlier
    /// ones from that source.
    Diagnostics(PathBuf, DiagnosticSource, Vec<Diagnostic>),
    /// A request failed, or the server said something worth showing.
    Error(String),
    /// The server is busy (starting, indexing) or idle again.
    Busy(bool),
    /// The server went away.
    Exited,
    /// Where the symbol under the cursor is defined (several for e.g. a
    /// trait method), empty if nowhere.
    Definition(Vec<Location>),
    /// Every use of the symbol under the cursor, its declaration included.
    References(Vec<Location>),
    /// Code actions offered at the cursor (pick one with
    /// [`Client::code_action`]).
    CodeActions(Vec<CodeAction>),
    /// The edits of a picked code action, ready to apply.
    CodeActionEdits(String, Vec<FileEdit>),
    /// Type hints for the file at `path`, computed for buffer version
    /// `version`; `None` if the request failed (e.g. the server was busy).
    InlayHints {
        path: PathBuf,
        version: u64,
        hints: Option<Vec<InlayHint>>,
    },
    /// The server's hints may have changed (it finished loading, say):
    /// ask again.
    InlayHintsStale,
    /// Completion candidates for the word starting at `start` in `path`;
    /// `incomplete`: there are more, ask again as typing goes on.
    Completions {
        path: PathBuf,
        start: Position,
        items: Vec<CompletionItem>,
        incomplete: bool,
    },
    /// The other edits (auto-import) of a picked completion, for `path`.
    CompletionEdits { path: PathBuf, edits: Vec<TextEdit> },
}

/// A code action (quick fix, refactoring) offered by the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeAction {
    pub title: String,
    /// The action as the server sent it (`edit`, `data` for resolving, ...).
    raw: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Initialize,
    Hover,
    Rename,
    Definition,
    References,
    CodeActions,
    ResolveCodeAction,
    /// Inlay hints for a file at a buffer version.
    InlayHints(PathBuf, u64),
    /// A picked completion's other edits, for a file.
    ResolveCompletion(PathBuf),
    /// Completions in a file, at a position (rim's columns).
    Completion(PathBuf, Position),
}

/// A document the server has open.
struct OpenDoc {
    lsp_version: i64,
    /// `Buffer::version()` last sent.
    sent: u64,
    /// The text as sent, for converting UTF-16 columns.
    text: Rope,
}

pub struct Client {
    server: Server,
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    next_id: i64,
    pending: HashMap<i64, Pending>,
    /// Initialized and accepting document requests.
    ready: bool,
    /// Columns are UTF-16 code units (else chars).
    utf16: bool,
    open: HashMap<PathBuf, OpenDoc>,
    /// Active `$/progress` tokens (indexing etc.).
    progress: usize,
    /// Events produced without asking the server, handed out by the next
    /// [`Client::poll`].
    queued: Vec<LspEvent>,
}

impl Client {
    /// Start `server` for the workspace at `root`.
    pub fn start(server: Server, root: &Path) -> io::Result<Self> {
        let mut child = Command::new(server.name())
            .args(server.args())
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no stdout"))?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Some(msg) = read_message(&mut reader) {
                if tx.send(msg).is_err() {
                    break;
                }
            }
            // Signal EOF with a marker the client turns into Exited.
            let _ = tx.send(json!({ "rim-exited": true }));
        });

        let mut client = Self {
            server,
            child,
            stdin,
            rx,
            next_id: 0,
            pending: HashMap::new(),
            ready: false,
            utf16: true,
            open: HashMap::new(),
            progress: 0,
            queued: Vec::new(),
        };
        let params = json!({
            "processId": std::process::id(),
            "rootUri": path_to_uri(root),
            "capabilities": {
                "general": { "positionEncodings": ["utf-32", "utf-16"] },
                "window": { "workDoneProgress": true },
                "textDocument": {
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "rename": { "prepareSupport": false },
                    "synchronization": { "didSave": false },
                    "publishDiagnostics": { "relatedInformation": false },
                    "definition": { "linkSupport": true },
                    "references": {},
                    "inlayHint": {},
                    "completion": {
                        // Plain text only; edits (auto-imports) come with
                        // each item, not resolved later.
                        "completionItem": {
                            "snippetSupport": false,
                            // Needed for auto-import suggestions.
                            "resolveSupport": { "properties": ["additionalTextEdits"] },
                        },
                        "contextSupport": false,
                    },
                    "codeAction": {
                        // Without literal support servers send bare commands.
                        "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                            "", "quickfix", "refactor", "refactor.extract",
                            "refactor.inline", "refactor.rewrite", "source",
                            "source.organizeImports",
                        ]}},
                        "dataSupport": true,
                        // Edits are computed lazily, when an action is picked.
                        "resolveSupport": { "properties": ["edit"] },
                    },
                },
                "workspace": {
                    "workspaceEdit": { "documentChanges": true },
                    "configuration": true,
                    "inlayHint": { "refreshSupport": true },
                },
            },
            "initializationOptions": server.init_options(),
        });
        client.request("initialize", params, Pending::Initialize)?;
        Ok(client)
    }

    pub fn server(&self) -> Server {
        self.server
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Tell the server about a buffer's current text (open it, or send the
    /// new text if it changed since last time). Cheap when nothing changed.
    pub fn sync(&mut self, path: &Path, version: u64, text: &Rope) -> io::Result<()> {
        if !self.ready {
            return Ok(());
        }
        let uri = path_to_uri(path);
        let msg = match self.open.get_mut(path) {
            Some(doc) if doc.sent == version => return Ok(()),
            Some(doc) => {
                doc.lsp_version += 1;
                doc.sent = version;
                doc.text = text.clone();
                (
                    "textDocument/didChange",
                    json!({
                        "textDocument": { "uri": uri, "version": doc.lsp_version },
                        "contentChanges": [{ "text": full_text(text) }],
                    }),
                )
            }
            None => {
                let doc = OpenDoc {
                    lsp_version: 1,
                    sent: version,
                    text: text.clone(),
                };
                self.open.insert(path.to_path_buf(), doc);
                (
                    "textDocument/didOpen",
                    json!({ "textDocument": {
                        "uri": uri,
                        "languageId": self.server.language_id(),
                        "version": 1,
                        "text": full_text(text),
                    }}),
                )
            }
        };
        self.notify(msg.0, msg.1)
    }

    pub fn hover(&mut self, path: &Path, pos: Position) -> io::Result<()> {
        let params = self.position_params(path, pos);
        self.request("textDocument/hover", params, Pending::Hover)
    }

    pub fn rename(&mut self, path: &Path, pos: Position, new_name: &str) -> io::Result<()> {
        let mut params = self.position_params(path, pos);
        params["newName"] = json!(new_name);
        self.request("textDocument/rename", params, Pending::Rename)
    }

    /// Ask for the type hints of the whole file at `path`, as last synced
    /// (buffer version `version`). Answered with [`LspEvent::InlayHints`].
    pub fn inlay_hints(&mut self, path: &Path, version: u64) -> io::Result<()> {
        let lines = self.open.get(path).map_or(0, |d| d.text.len_lines());
        let params = json!({
            "textDocument": { "uri": path_to_uri(path) },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": lines, "character": 0 },
            },
        });
        let pending = Pending::InlayHints(path.to_path_buf(), version);
        self.request("textDocument/inlayHint", params, pending)
    }

    /// Ask for completions at `pos` in `path` (as last synced). Answered
    /// with [`LspEvent::Completions`]; an earlier unanswered request is
    /// forgotten.
    pub fn completion(&mut self, path: &Path, pos: Position) -> io::Result<()> {
        self.pending
            .retain(|_, p| !matches!(p, Pending::Completion(..)));
        let params = self.position_params(path, pos);
        let pending = Pending::Completion(path.to_path_buf(), pos);
        self.request("textDocument/completion", params, pending)
    }

    /// Ask for the other edits (auto-import) of a picked completion item:
    /// `item` is its [`CompletionItem::resolve`] data. Answered with
    /// [`LspEvent::CompletionEdits`].
    pub fn resolve_completion(&mut self, path: &Path, item: &str) -> io::Result<()> {
        let params: Value = serde_json::from_str(item).map_err(io::Error::other)?;
        let pending = Pending::ResolveCompletion(path.to_path_buf());
        self.request("completionItem/resolve", params, pending)
    }

    /// A completion request is still unanswered.
    pub fn completion_pending(&self) -> bool {
        self.pending
            .values()
            .any(|p| matches!(p, Pending::Completion(..)))
    }

    /// A type-hints request for `path` is still unanswered.
    pub fn inlay_hints_pending(&self, path: &Path) -> bool {
        self.pending
            .values()
            .any(|p| matches!(p, Pending::InlayHints(q, _) if q == path))
    }

    pub fn definition(&mut self, path: &Path, pos: Position) -> io::Result<()> {
        let params = self.position_params(path, pos);
        self.request("textDocument/definition", params, Pending::Definition)
    }

    pub fn references(&mut self, path: &Path, pos: Position) -> io::Result<()> {
        let mut params = self.position_params(path, pos);
        params["context"] = json!({ "includeDeclaration": true });
        self.request("textDocument/references", params, Pending::References)
    }

    /// Ask for the code actions at `pos`. `diagnostics` (those under the
    /// cursor) are passed along, so the server can offer their fixes.
    pub fn code_actions(
        &mut self,
        path: &Path,
        pos: Position,
        diagnostics: &[Diagnostic],
    ) -> io::Result<()> {
        let mut params = self.position_params(path, pos);
        let at = params["position"].take();
        let diagnostics: Vec<Value> = diagnostics
            .iter()
            .map(|d| {
                let start = self.lsp_column(&d.path, d.start);
                let end = self.lsp_column(&d.path, d.end);
                json!({
                    "range": {
                        "start": { "line": start.line, "character": start.col },
                        "end": { "line": end.line, "character": end.col },
                    },
                    "severity": match d.severity {
                        Severity::Error => 1,
                        Severity::Warning => 2,
                        Severity::Note => 3,
                        Severity::Help => 4,
                    },
                    "source": d.source.label(),
                    "message": d.message,
                })
            })
            .collect();
        let params = json!({
            "textDocument": params["textDocument"].take(),
            "range": { "start": at, "end": at },
            "context": { "diagnostics": diagnostics, "triggerKind": 1 },
        });
        self.request("textDocument/codeAction", params, Pending::CodeActions)
    }

    /// Run a code action from [`LspEvent::CodeActions`]: its edits come as
    /// [`LspEvent::CodeActionEdits`] (straight away, or once the server has
    /// resolved them), or an error if rim can't apply it.
    pub fn code_action(&mut self, action: &CodeAction) -> io::Result<()> {
        if action.raw.get("edit").is_some() || action.raw.get("data").is_none() {
            let event = self.code_action_event(&action.raw);
            self.queued.push(event);
            return Ok(());
        }
        self.request(
            "codeAction/resolve",
            action.raw.clone(),
            Pending::ResolveCodeAction,
        )
    }

    /// Edits for a (resolved) code action, or why there are none.
    fn code_action_event(&self, action: &Value) -> LspEvent {
        let title = action["title"]
            .as_str()
            .unwrap_or("code action")
            .to_string();
        let Some(edit) = action.get("edit") else {
            return LspEvent::Error(format!(
                "\"{title}\" runs a server command, which rim doesn't support"
            ));
        };
        if has_file_operations(edit) {
            return LspEvent::Error(format!(
                "\"{title}\" creates, renames or deletes files, which rim doesn't support"
            ));
        }
        LspEvent::CodeActionEdits(title, self.rim_edits(workspace_edit(edit)))
    }

    /// Handle everything the server has sent since the last call.
    pub fn poll(&mut self) -> Vec<LspEvent> {
        let mut events = std::mem::take(&mut self.queued);
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(msg, &mut events);
        }
        events
    }

    fn handle(&mut self, msg: Value, events: &mut Vec<LspEvent>) {
        if msg.get("rim-exited").is_some() {
            self.ready = false;
            events.push(LspEvent::Exited);
            return;
        }
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id").cloned();
        match (method, id) {
            // A request from the server: answer so it doesn't wait on us.
            (Some(method), Some(id)) => {
                let result = match method {
                    "workspace/inlayHint/refresh" => {
                        events.push(LspEvent::InlayHintsStale);
                        Value::Null
                    }
                    "workspace/configuration" => {
                        let settings = self.server.settings();
                        let items = msg["params"]["items"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        Value::Array(
                            items
                                .iter()
                                .map(|item| {
                                    setting(&settings, item["section"].as_str().unwrap_or(""))
                                })
                                .collect(),
                        )
                    }
                    _ => Value::Null,
                };
                let _ = self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
            }
            (Some(method), None) => self.notification(method, &msg["params"], events),
            (None, Some(id)) => {
                let Some(kind) = id.as_i64().and_then(|i| self.pending.remove(&i)) else {
                    return;
                };
                if let (Some(_), Pending::InlayHints(path, version)) = (msg.get("error"), &kind) {
                    // Quietly: it's asked for all the time, and asked again.
                    events.push(LspEvent::InlayHints {
                        path: path.clone(),
                        version: *version,
                        hints: None,
                    });
                    return;
                }
                if let Some(err) = msg.get("error") {
                    let text = err["message"].as_str().unwrap_or("request failed");
                    events.push(LspEvent::Error(format!("{}: {text}", self.server.name())));
                    return;
                }
                let result = &msg["result"];
                match kind {
                    Pending::Initialize => {
                        let encoding = result["capabilities"]["positionEncoding"].as_str();
                        self.utf16 = encoding != Some("utf-32");
                        let _ = self.notify("initialized", json!({}));
                        let settings = self.server.settings();
                        if !settings.is_null() {
                            let _ = self.notify(
                                "workspace/didChangeConfiguration",
                                json!({ "settings": settings }),
                            );
                        }
                        self.ready = true;
                        // Busy from here on only while it reports progress.
                        events.push(LspEvent::Busy(self.progress > 0));
                    }
                    Pending::Hover => events.push(LspEvent::Hover(hover_text(result))),
                    Pending::Rename => {
                        events.push(LspEvent::Rename(self.rim_edits(workspace_edit(result))));
                    }
                    Pending::Definition => {
                        events.push(LspEvent::Definition(self.locations(result)));
                    }
                    Pending::References => {
                        events.push(LspEvent::References(self.locations(result)));
                    }
                    Pending::CodeActions => {
                        events.push(LspEvent::CodeActions(code_actions(result)));
                    }
                    Pending::ResolveCodeAction => {
                        events.push(self.code_action_event(result));
                    }
                    Pending::Completion(path, pos) => {
                        events.push(self.completions(path, pos, result));
                    }
                    Pending::ResolveCompletion(path) => {
                        let mut texts = Texts::new(self);
                        let edits: Vec<TextEdit> = result["additionalTextEdits"]
                            .as_array()
                            .map(|edits| {
                                edits
                                    .iter()
                                    .filter_map(text_edit)
                                    .map(|mut e| {
                                        e.start = texts.rim_position(&path, e.start);
                                        e.end = texts.rim_position(&path, e.end);
                                        e
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !edits.is_empty() {
                            events.push(LspEvent::CompletionEdits { path, edits });
                        }
                    }
                    Pending::InlayHints(path, version) => {
                        let hints = self.inlay_hints_of(&path, result);
                        events.push(LspEvent::InlayHints {
                            path,
                            version,
                            hints: Some(hints),
                        });
                    }
                }
            }
            (None, None) => {}
        }
    }

    fn notification(&mut self, method: &str, params: &Value, events: &mut Vec<LspEvent>) {
        match method {
            "$/progress" => {
                let was_busy = self.progress > 0;
                match params["value"]["kind"].as_str() {
                    Some("begin") => self.progress += 1,
                    Some("end") => self.progress = self.progress.saturating_sub(1),
                    _ => {}
                }
                let busy = self.progress > 0;
                if busy != was_busy {
                    events.push(LspEvent::Busy(busy));
                }
            }
            "textDocument/publishDiagnostics" => {
                let Some(source) = self.server.diagnostic_source() else {
                    return;
                };
                let Some(path) = params["uri"].as_str().and_then(uri_to_path) else {
                    return;
                };
                let diagnostics = params["diagnostics"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| self.diagnostic(&path, source, d))
                    .collect();
                events.push(LspEvent::Diagnostics(path, source, diagnostics));
            }
            // Type 1 = error. Everything else is chatter.
            "window/showMessage" if params["type"].as_i64() == Some(1) => {
                let text = params["message"].as_str().unwrap_or_default();
                events.push(LspEvent::Error(format!("{}: {text}", self.server.name())));
            }
            _ => {}
        }
    }

    fn diagnostic(&self, path: &Path, source: DiagnosticSource, d: &Value) -> Option<Diagnostic> {
        let start = lsp_position(&d["range"]["start"])?;
        let end = lsp_position(&d["range"]["end"])?;
        let code = match &d["code"] {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        Some(Diagnostic {
            path: path.to_path_buf(),
            start: self.rim_position(path, start),
            end: self.rim_position(path, end),
            severity: match d["severity"].as_i64() {
                Some(1) | None => Severity::Error,
                Some(2) => Severity::Warning,
                Some(3) => Severity::Note,
                _ => Severity::Help,
            },
            source,
            code,
            message: d["message"].as_str()?.to_string(),
            detail: None,
        })
    }

    fn position_params(&self, path: &Path, pos: Position) -> Value {
        let pos = self.lsp_column(path, pos);
        json!({
            "textDocument": { "uri": path_to_uri(path) },
            "position": { "line": pos.line, "character": pos.col },
        })
    }

    /// A `completion` result (a list, or just its items) asked for at `pos`.
    fn completions(&self, path: PathBuf, pos: Position, result: &Value) -> LspEvent {
        let (items, incomplete) = match result {
            Value::Array(items) => (items.as_slice(), false),
            Value::Object(_) => (
                result["items"].as_array().map_or(&[][..], Vec::as_slice),
                result["isIncomplete"].as_bool().unwrap_or(false),
            ),
            _ => (&[][..], false),
        };
        let mut texts = Texts::new(self);
        // The word starts where the server's edit does (else at the
        // identifier before `pos`).
        let mut start = None;
        let items = items
            .iter()
            .filter_map(|item| {
                let label = item["label"].as_str()?.to_string();
                let snippet = item["insertTextFormat"].as_u64() == Some(2);
                let edit = &item["textEdit"];
                let mut insert = edit["newText"]
                    .as_str()
                    .or_else(|| item["insertText"].as_str())
                    .unwrap_or(&label)
                    .to_string();
                if snippet {
                    insert = strip_snippet(&insert);
                }
                if let Some(at) = lsp_position(&edit["range"]["start"]) {
                    start.get_or_insert(texts.rim_position(&path, at));
                }
                let extra_edits = item["additionalTextEdits"]
                    .as_array()
                    .map(|edits| {
                        edits
                            .iter()
                            .filter_map(text_edit)
                            .map(|mut e| {
                                e.start = texts.rim_position(&path, e.start);
                                e.end = texts.rim_position(&path, e.end);
                                e
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some(CompletionItem {
                    filter: item["filterText"].as_str().unwrap_or(&label).to_string(),
                    sort: item["sortText"].as_str().unwrap_or(&label).to_string(),
                    kind: completion_kind(item["kind"].as_u64()),
                    detail: item["detail"].as_str().map(String::from),
                    label,
                    insert,
                    resolve: item.get("data").map(|_| item.to_string()),
                    extra_edits,
                })
            })
            .collect();
        let start = start.unwrap_or_else(|| {
            let line = self
                .line(&path, pos.line)
                .map(|l| l.to_string())
                .unwrap_or_default();
            let chars: Vec<char> = line.chars().take(pos.col).collect();
            let col = chars
                .iter()
                .rposition(|c| !(c.is_alphanumeric() || *c == '_'))
                .map_or(0, |i| i + 1);
            Position::new(pos.line, col)
        });
        LspEvent::Completions {
            path,
            start,
            items,
            incomplete,
        }
    }

    /// The type hints in an `inlayHint` result, with rim's columns.
    fn inlay_hints_of(&self, path: &Path, result: &Value) -> Vec<InlayHint> {
        const TYPE: u64 = 1;
        let Some(items) = result.as_array() else {
            return Vec::new();
        };
        items
            .iter()
            // No kind means the server didn't say; rim only asks for types.
            .filter(|h| h["kind"].as_u64().is_none_or(|k| k == TYPE))
            .filter_map(|h| {
                let pos = self.rim_position(path, lsp_position(&h["position"])?);
                let label = inlay_label(&h["label"])?;
                let pad = |key: &str| {
                    if h[key].as_bool() == Some(true) {
                        " "
                    } else {
                        ""
                    }
                };
                Some(InlayHint {
                    pos,
                    label: format!("{}{label}{}", pad("paddingLeft"), pad("paddingRight")),
                })
            })
            .collect()
    }

    /// rim's char column to the server's column.
    fn lsp_column(&self, path: &Path, pos: Position) -> Position {
        match self.line(path, pos.line) {
            Some(line) if self.utf16 => Position::new(pos.line, utf16_col(line, pos.col)),
            _ => pos,
        }
    }

    /// The server's column to rim's char column.
    fn rim_position(&self, path: &Path, pos: Position) -> Position {
        match self.line(path, pos.line) {
            Some(line) if self.utf16 => Position::new(pos.line, char_col(line, pos.col)),
            _ => pos,
        }
    }

    /// Server edits with rim's char columns.
    fn rim_edits(&self, mut files: Vec<FileEdit>) -> Vec<FileEdit> {
        let mut texts = Texts::new(self);
        for f in &mut files {
            for e in &mut f.edits {
                e.start = texts.rim_position(&f.path, e.start);
                e.end = texts.rim_position(&f.path, e.end);
            }
        }
        files
    }

    /// The locations in a definition / references result, with rim's
    /// columns and each line's text.
    fn locations(&self, result: &Value) -> Vec<Location> {
        let mut texts = Texts::new(self);
        lsp_locations(result)
            .into_iter()
            .map(|(path, pos)| {
                let line = texts.line(&path, pos.line).unwrap_or_default();
                let pos = texts.rim_position(&path, pos);
                // Highlight the identifier the location points at.
                let len = line
                    .chars()
                    .skip(pos.col)
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .count();
                Location::on_line(path, pos, &line, len)
            })
            .collect()
    }

    /// A line of the text last sent for `path`, if the server has it open.
    fn line(&self, path: &Path, line: usize) -> Option<ropey::RopeSlice<'_>> {
        let text = &self.open.get(path)?.text;
        (line < text.len_lines()).then(|| text.line(line))
    }

    fn request(&mut self, method: &str, params: Value, kind: Pending) -> io::Result<()> {
        self.next_id += 1;
        let id = self.next_id;
        self.pending.insert(id, kind);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
    }

    fn notify(&mut self, method: &str, params: Value) -> io::Result<()> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    fn send(&mut self, msg: &Value) -> io::Result<()> {
        let body = msg.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len())?;
        self.stdin.flush()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// File texts for converting columns and showing lines: what the server was
/// last sent, else the file on disk (each read once).
struct Texts<'a> {
    client: &'a Client,
    disk: HashMap<PathBuf, Option<Rope>>,
}

impl<'a> Texts<'a> {
    fn new(client: &'a Client) -> Self {
        Self {
            client,
            disk: HashMap::new(),
        }
    }

    fn line(&mut self, path: &Path, line: usize) -> Option<String> {
        let text = match self.client.open.get(path) {
            Some(doc) => &doc.text,
            None => self
                .disk
                .entry(path.to_path_buf())
                .or_insert_with(|| {
                    std::fs::File::open(path)
                        .and_then(|f| Rope::from_reader(BufReader::new(f)))
                        .ok()
                })
                .as_ref()?,
        };
        (line < text.len_lines()).then(|| {
            let l = text.line(line).to_string();
            l.trim_end_matches(['\n', '\r']).to_string()
        })
    }

    /// The server's column to rim's char column.
    fn rim_position(&mut self, path: &Path, pos: Position) -> Position {
        if !self.client.utf16 {
            return pos;
        }
        match self.line(path, pos.line) {
            Some(line) => Position::new(pos.line, char_col_of(line.chars(), pos.col)),
            None => pos,
        }
    }
}

/// Paths and (server) start positions of a `Location`, `Location[]` or
/// `LocationLink[]` result.
fn lsp_locations(result: &Value) -> Vec<(PathBuf, Position)> {
    let one = |v: &Value| {
        // LocationLink: the name's range, else the whole item's.
        let (uri, range) = match v.get("targetUri") {
            Some(uri) => (
                uri,
                v.get("targetSelectionRange").unwrap_or(&v["targetRange"]),
            ),
            None => (&v["uri"], &v["range"]),
        };
        Some((uri_to_path(uri.as_str()?)?, lsp_position(&range["start"])?))
    };
    match result {
        Value::Array(items) => items.iter().filter_map(one).collect(),
        Value::Object(_) => one(result).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The enabled actions in a `textDocument/codeAction` result. Bare
/// commands are kept (picking one says it's unsupported).
fn code_actions(result: &Value) -> Vec<CodeAction> {
    result
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a.get("disabled").is_none())
        .filter_map(|a| {
            Some(CodeAction {
                title: a["title"].as_str()?.to_string(),
                raw: a.clone(),
            })
        })
        .collect()
}

/// Whether a WorkspaceEdit creates, renames or deletes files.
fn has_file_operations(edit: &Value) -> bool {
    edit.get("documentChanges")
        .and_then(Value::as_array)
        .is_some_and(|changes| changes.iter().any(|c| c.get("kind").is_some()))
}

/// `section` ("yaml", "yaml.format", or "" for everything) out of `settings`.
fn setting(settings: &Value, section: &str) -> Value {
    section
        .split('.')
        .filter(|s| !s.is_empty())
        .try_fold(settings, |v, key| v.get(key))
        .cloned()
        .unwrap_or(Value::Null)
}

/// UTF-16 code units before char column `col`.
fn utf16_col(line: ropey::RopeSlice, col: usize) -> usize {
    line.chars().take(col).map(char::len_utf16).sum()
}

/// The char column at `units` UTF-16 code units (rounding down inside a
/// surrogate pair).
fn char_col(line: ropey::RopeSlice, units: usize) -> usize {
    char_col_of(line.chars(), units)
}

fn char_col_of(chars: impl Iterator<Item = char>, units: usize) -> usize {
    let mut seen = 0;
    chars
        .take_while(|c| {
            seen += c.len_utf16();
            seen <= units
        })
        .count()
}

fn lsp_position(p: &Value) -> Option<Position> {
    Some(Position::new(
        p["line"].as_u64()? as usize,
        p["character"].as_u64()? as usize,
    ))
}

/// One `Content-Length`-framed JSON message, or None at EOF.
fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    loop {
        let mut len = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.strip_prefix("Content-Length:") {
                len = n.trim().parse::<usize>().ok();
            }
        }
        let Some(len) = len else { continue };
        let mut body = vec![0; len];
        reader.read_exact(&mut body).ok()?;
        if let Ok(v) = serde_json::from_slice(&body) {
            return Some(v);
        }
    }
}

/// Buffers drop the file's final newline; send the text as saved on disk.
fn full_text(text: &Rope) -> String {
    let mut s = text.to_string();
    s.push('\n');
    s
}

/// Markdown from any of the hover content shapes.
/// Short name for an LSP `CompletionItemKind`.
fn completion_kind(kind: Option<u64>) -> &'static str {
    match kind {
        Some(2) => "method",
        Some(3) => "fn",
        Some(4) => "new",
        Some(5) => "field",
        Some(6) => "let",
        Some(7) => "class",
        Some(8) => "trait",
        Some(9) => "mod",
        Some(10) => "prop",
        Some(13) => "enum",
        Some(14) => "keyword",
        Some(15) => "snippet",
        Some(17) => "file",
        Some(20) => "variant",
        Some(21) => "const",
        Some(22) => "struct",
        Some(23) => "event",
        Some(24) => "op",
        Some(25) => "type",
        _ => "",
    }
}

/// Snippet syntax to plain text: `$1`, `$0` go; `${1:x}` becomes `x`.
fn strip_snippet(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            '$' if chars.peek() == Some(&'{') => {
                chars.next();
                // Skip the tab stop number and `:`, keep the placeholder.
                while chars.peek().is_some_and(char::is_ascii_digit) {
                    chars.next();
                }
                if chars.peek() == Some(&':') {
                    chars.next();
                }
                let mut depth = 1;
                for c in chars.by_ref() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    out.push(c);
                }
            }
            '$' if chars.peek().is_some_and(char::is_ascii_digit) => {
                while chars.peek().is_some_and(char::is_ascii_digit) {
                    chars.next();
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// An inlay hint's label: a string, or parts whose values are joined.
fn inlay_label(label: &Value) -> Option<String> {
    let text = match label {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["value"].as_str()).collect(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

fn hover_text(result: &Value) -> Option<String> {
    let contents = result.get("contents")?;
    let piece = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Object(o) => {
            let value = o.get("value").and_then(Value::as_str).unwrap_or_default();
            match o.get("language").and_then(Value::as_str) {
                Some(lang) => format!("```{lang}\n{value}\n```"),
                None => value.to_string(),
            }
        }
        _ => String::new(),
    };
    let text = match contents {
        Value::Array(items) => items.iter().map(piece).collect::<Vec<_>>().join("\n\n"),
        other => piece(other),
    };
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The text edits in a WorkspaceEdit (`changes` or `documentChanges`).
fn workspace_edit(result: &Value) -> Vec<FileEdit> {
    let mut files: Vec<FileEdit> = Vec::new();
    let mut add = |uri: &str, edits: &Value| {
        let Some(path) = uri_to_path(uri) else { return };
        let edits: Vec<TextEdit> = edits
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(text_edit)
            .collect();
        match files.iter_mut().find(|f| f.path == path) {
            Some(f) => f.edits.extend(edits),
            None => files.push(FileEdit { path, edits }),
        }
    };
    if let Some(changes) = result.get("changes").and_then(Value::as_object) {
        for (uri, edits) in changes {
            add(uri, edits);
        }
    }
    for change in result
        .get("documentChanges")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        // Only TextDocumentEdits; file creates/renames don't happen for a rename of a symbol.
        if let Some(uri) = change["textDocument"]["uri"].as_str() {
            add(uri, &change["edits"]);
        }
    }
    files
}

fn text_edit(v: &Value) -> Option<TextEdit> {
    Some(TextEdit {
        start: lsp_position(&v["range"]["start"])?,
        end: lsp_position(&v["range"]["end"])?,
        new_text: v["newText"].as_str()?.to_string(),
    })
}

/// `file://` URI with percent-encoding for anything outside the safe set.
pub fn path_to_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(rest.len());
    let mut it = rest.bytes();
    while let Some(b) = it.next() {
        if b == b'%' {
            let hex = [it.next()?, it.next()?];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    Some(PathBuf::from(String::from_utf8(bytes).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_columns() {
        let rope = Rope::from_str("a😀b: é\n");
        let line = rope.line(0);
        // 😀 is two UTF-16 units, é one.
        assert_eq!(utf16_col(line, 2), 3);
        assert_eq!(char_col(line, 3), 2);
        assert_eq!(char_col(line, 2), 1); // inside the pair: round down
        for col in 0..6 {
            assert_eq!(char_col(line, utf16_col(line, col)), col);
        }
    }

    #[test]
    fn settings_by_section() {
        let s = Server::Yaml.settings();
        assert_eq!(setting(&s, "yaml.schemaStore.enable"), json!(true));
        assert_eq!(setting(&s, "yaml")["validate"], json!(true));
        assert_eq!(setting(&s, ""), s);
        assert_eq!(setting(&s, "editor"), Value::Null);
        assert_eq!(
            Server::for_path(Path::new(".github/workflows/ci.yml")),
            Some(Server::Yaml)
        );
        assert_eq!(
            Server::for_path(Path::new("src/main.rs")),
            Some(Server::RustAnalyzer)
        );
        assert_eq!(Server::for_path(Path::new("Cargo.toml")), None);
    }

    #[test]
    fn uri_round_trip() {
        let p = Path::new("/home/me/my proj/src/ä.rs");
        let uri = path_to_uri(p);
        assert_eq!(uri, "file:///home/me/my%20proj/src/%C3%A4.rs");
        assert_eq!(uri_to_path(&uri).unwrap(), p);
    }

    #[test]
    fn framing() {
        let raw = b"Content-Length: 17\r\nContent-Type: x\r\n\r\n{\"jsonrpc\":\"2.0\"}Content-Length: 2\r\n\r\n{}";
        let mut r = &raw[..];
        assert_eq!(read_message(&mut r).unwrap(), json!({"jsonrpc": "2.0"}));
        assert_eq!(read_message(&mut r).unwrap(), json!({}));
        assert!(read_message(&mut r).is_none());
    }

    #[test]
    fn snippets_become_plain_text() {
        assert_eq!(strip_snippet("foo(${1:a}, ${2:b})$0"), "foo(a, b)");
        assert_eq!(strip_snippet("vec![$0]"), "vec![]");
        assert_eq!(strip_snippet("a\\$b"), "a$b");
    }

    #[test]
    fn completions_with_auto_import() {
        let client = offline_client(&[("/a.rs", "fn f() {\n    let m = HashM\n}\n")]);
        let result = json!({"isIncomplete": true, "items": [{
            "label": "HashMap", "kind": 22, "detail": "std::collections::HashMap",
            "sortText": "7fff",
            "textEdit": {"range": {"start": {"line": 1, "character": 12},
                                   "end": {"line": 1, "character": 17}}, "newText": "HashMap"},
            "additionalTextEdits": [{"range": {"start": {"line": 0, "character": 0},
                                               "end": {"line": 0, "character": 0}},
                                     "newText": "use std::collections::HashMap;\n\n"}],
        }]});
        let LspEvent::Completions {
            start,
            items,
            incomplete,
            ..
        } = client.completions(PathBuf::from("/a.rs"), Position::new(1, 17), &result)
        else {
            panic!("not completions");
        };
        assert_eq!(start, Position::new(1, 12));
        assert!(incomplete);
        assert_eq!(items[0].kind, "struct");
        assert_eq!(items[0].insert, "HashMap");
        assert_eq!(items[0].extra_edits.len(), 1);
    }

    #[test]
    fn inlay_hints_become_type_labels() {
        let client = offline_client(&[("/a.rs", "fn f() {\n    let é😀 = parse();\n}\n")]);
        let result = json!([
            // After `é😀`: UTF-16 column 8 + 1 + 2 = 11 is char 10.
            {"position": {"line": 1, "character": 11}, "label": ": u32", "kind": 1},
            {"position": {"line": 1, "character": 14}, "label": "s:", "kind": 2},
            {"position": {"line": 0, "character": 3}, "label": [{"value": ": "}, {"value": "Vec<u8>"}],
             "paddingRight": true},
        ]);
        let hints = client.inlay_hints_of(Path::new("/a.rs"), &result);
        let got: Vec<_> = hints.iter().map(|h| (h.pos, h.label.as_str())).collect();
        assert_eq!(
            got,
            [
                (Position::new(1, 10), ": u32"),
                (Position::new(0, 3), ": Vec<u8> ")
            ]
        );
    }

    #[test]
    fn hover_shapes() {
        let md =
            json!({"contents": {"kind": "markdown", "value": "```rust\nfn f()\n```\n\nDocs."}});
        assert_eq!(hover_text(&md).unwrap(), "```rust\nfn f()\n```\n\nDocs.");
        let marked = json!({"contents": [{"language": "rust", "value": "u32"}, "plain"]});
        assert_eq!(hover_text(&marked).unwrap(), "```rust\nu32\n```\n\nplain");
        assert!(hover_text(&Value::Null).is_none());
    }

    #[test]
    fn rename_edits_both_shapes() {
        let edit = json!({"range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 7}}, "newText": "bar"});
        let changes = json!({"changes": {"file:///a.rs": [edit.clone()]}});
        let doc = json!({"documentChanges": [{"textDocument": {"uri": "file:///a.rs", "version": 3}, "edits": [edit]}]});
        for v in [changes, doc] {
            let files = workspace_edit(&v);
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].path, PathBuf::from("/a.rs"));
            assert_eq!(
                files[0].edits,
                vec![TextEdit {
                    start: Position::new(1, 4),
                    end: Position::new(1, 7),
                    new_text: "bar".into()
                }]
            );
        }
    }

    /// A client with no server behind it (`cat` stands in), for testing
    /// result handling. `docs` are open with the given text.
    fn offline_client(docs: &[(&str, &str)]) -> Client {
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let open = docs
            .iter()
            .map(|(path, text)| {
                let doc = OpenDoc {
                    lsp_version: 1,
                    sent: 1,
                    text: Rope::from_str(text),
                };
                (PathBuf::from(path), doc)
            })
            .collect();
        Client {
            server: Server::RustAnalyzer,
            child,
            stdin,
            rx: mpsc::channel().1,
            next_id: 0,
            pending: HashMap::new(),
            ready: true,
            utf16: true,
            open,
            progress: 0,
            queued: Vec::new(),
        }
    }

    fn range(l: usize, c: usize) -> Value {
        json!({"start": {"line": l, "character": c}, "end": {"line": l, "character": c + 3}})
    }

    #[test]
    fn definition_shapes() {
        let loc = json!({"uri": "file:///a.rs", "range": range(2, 4)});
        let want = vec![(PathBuf::from("/a.rs"), Position::new(2, 4))];
        assert_eq!(lsp_locations(&loc), want);
        assert_eq!(lsp_locations(&json!([loc])), want);
        let link = json!([{
            "targetUri": "file:///a.rs",
            "targetRange": range(1, 0),
            "targetSelectionRange": range(2, 4),
        }, {
            "targetUri": "file:///b.rs",
            "targetRange": range(7, 1),
        }]);
        assert_eq!(
            lsp_locations(&link),
            vec![
                (PathBuf::from("/a.rs"), Position::new(2, 4)),
                (PathBuf::from("/b.rs"), Position::new(7, 1)),
            ]
        );
        assert!(lsp_locations(&Value::Null).is_empty());
    }

    #[test]
    fn references_become_locations() {
        let dir = std::env::temp_dir().join(format!("rim-lsp-refs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let on_disk = dir.join("b.rs");
        std::fs::write(&on_disk, "fn b() {\r\n    let é😀 = parse();\r\n}\r\n").unwrap();

        let client = offline_client(&[("/a.rs", "use x::parse;\n  let s = \"😀\"; parse()\n")]);
        let result = json!([
            {"uri": "file:///a.rs", "range": range(0, 7)},
            // After 😀 (two UTF-16 units): char col 13, not 14.
            {"uri": "file:///a.rs", "range": range(1, 14)},
            {"uri": path_to_uri(&on_disk), "range": range(1, 15)},
            {"uri": "file:///gone.rs", "range": range(3, 2)},
        ]);
        let locs = client.locations(&result);
        let got: Vec<_> = locs
            .iter()
            .map(|l| {
                (
                    l.path.to_string_lossy().into_owned(),
                    l.pos,
                    l.text.as_str(),
                )
            })
            .collect();
        let disk = on_disk.to_string_lossy().into_owned();
        assert_eq!(
            got,
            vec![
                ("/a.rs".into(), Position::new(0, 7), "use x::parse;"),
                (
                    "/a.rs".into(),
                    Position::new(1, 13),
                    "let s = \"😀\"; parse()"
                ),
                (disk, Position::new(1, 14), "let é😀 = parse();"),
                ("/gone.rs".into(), Position::new(3, 2), ""),
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn code_action_parsing() {
        let result = json!([
            {"title": "Add missing match arms", "kind": "quickfix", "data": {"id": 1}},
            {"title": "Organize imports", "command": "rust-analyzer.organize"},
            {"title": "Can't here", "disabled": {"reason": "no"}},
            {"title": "Inline", "edit": {"changes": {"file:///a.rs": [
                {"range": range(1, 4), "newText": "x"}
            ]}}},
        ]);
        let actions = code_actions(&result);
        let titles: Vec<_> = actions.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Add missing match arms", "Organize imports", "Inline"]
        );

        let mut client = offline_client(&[("/a.rs", "x\nlet 😀abc = 1;\n")]);
        // Has edits: applied straight away, columns converted.
        client.code_action(&actions[2]).unwrap();
        let LspEvent::CodeActionEdits(title, files) = &client.poll()[0] else {
            panic!()
        };
        assert_eq!(title, "Inline");
        assert_eq!(files[0].edits[0].start, Position::new(1, 4));
        // Bare command: unsupported.
        client.code_action(&actions[1]).unwrap();
        assert!(matches!(&client.poll()[0], LspEvent::Error(e) if e.contains("command")));
        // Needs resolving: a request goes out.
        client.code_action(&actions[0]).unwrap();
        assert!(client.poll().is_empty());
        assert_eq!(
            client.pending.values().collect::<Vec<_>>(),
            [&Pending::ResolveCodeAction]
        );
        // The resolved action creates a file: refused.
        let creates = json!({"title": "Move to file", "edit": {"documentChanges": [
            {"kind": "create", "uri": "file:///m.rs"},
        ]}});
        assert!(
            matches!(client.code_action_event(&creates), LspEvent::Error(e) if e.contains("files"))
        );
    }
}
