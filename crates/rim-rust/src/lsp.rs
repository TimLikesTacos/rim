//! A small rust-analyzer client: hover and rename.
//!
//! rust-analyzer runs as a child process speaking JSON-RPC over stdio. A
//! reader thread parses its messages into a channel; [`Client::poll`] turns
//! them into [`LspEvent`]s on the UI thread, so nothing ever blocks the editor.
//!
//! Positions use the UTF-32 encoding (char columns), the same as rim's
//! `Position`, so no conversion is needed.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};

use rim_core::{FileEdit, Position, TextEdit};
use ropey::Rope;
use serde_json::{Value, json};

/// Something the editor should react to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspEvent {
    /// Hover docs (markdown), or None if there's nothing under the cursor.
    Hover(Option<String>),
    /// Edits for a rename, per file.
    Rename(Vec<FileEdit>),
    /// A request failed, or rust-analyzer said something worth showing.
    Error(String),
    /// rust-analyzer is busy (starting, indexing) or idle again.
    Busy(bool),
    /// The server went away.
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Initialize,
    Hover,
    Rename,
}

pub struct Client {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    next_id: i64,
    pending: HashMap<i64, Pending>,
    /// Initialized and accepting document requests.
    ready: bool,
    /// Open documents: path -> (LSP version, buffer version sent).
    open: HashMap<PathBuf, (i64, u64)>,
    /// Active `$/progress` tokens (indexing etc.).
    progress: usize,
}

impl Client {
    /// Start rust-analyzer for the workspace at `root`.
    pub fn start(root: &Path) -> io::Result<Self> {
        let mut child = Command::new("rust-analyzer")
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
            child,
            stdin,
            rx,
            next_id: 0,
            pending: HashMap::new(),
            ready: false,
            open: HashMap::new(),
            progress: 0,
        };
        let params = json!({
            "processId": std::process::id(),
            "rootUri": path_to_uri(root),
            "capabilities": {
                "general": { "positionEncodings": ["utf-32"] },
                "window": { "workDoneProgress": true },
                "textDocument": {
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "rename": { "prepareSupport": false },
                    "synchronization": { "didSave": false },
                },
                "workspace": { "workspaceEdit": { "documentChanges": true } },
            },
            "initializationOptions": {
                // rim runs cargo check/clippy itself; don't build twice.
                "checkOnSave": false,
                // Own target dir, so it never waits on rim's cargo lock.
                "cargo": { "targetDir": true },
            },
        });
        client.request("initialize", params, Pending::Initialize)?;
        Ok(client)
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
        match self.open.get_mut(path) {
            Some((_, sent)) if *sent == version => Ok(()),
            Some((lsp_version, sent)) => {
                *lsp_version += 1;
                *sent = version;
                let v = *lsp_version;
                self.notify(
                    "textDocument/didChange",
                    json!({
                        "textDocument": { "uri": uri, "version": v },
                        "contentChanges": [{ "text": full_text(text) }],
                    }),
                )
            }
            None => {
                self.open.insert(path.to_path_buf(), (1, version));
                self.notify(
                    "textDocument/didOpen",
                    json!({
                        "textDocument": { "uri": uri, "languageId": "rust", "version": 1, "text": full_text(text) },
                    }),
                )
            }
        }
    }

    pub fn hover(&mut self, path: &Path, pos: Position) -> io::Result<()> {
        self.request(
            "textDocument/hover",
            position_params(path, pos),
            Pending::Hover,
        )
    }

    pub fn rename(&mut self, path: &Path, pos: Position, new_name: &str) -> io::Result<()> {
        let mut params = position_params(path, pos);
        params["newName"] = json!(new_name);
        self.request("textDocument/rename", params, Pending::Rename)
    }

    /// Handle everything the server has sent since the last call.
    pub fn poll(&mut self) -> Vec<LspEvent> {
        let mut events = Vec::new();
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
                    "workspace/configuration" => {
                        let n = msg["params"]["items"].as_array().map_or(0, Vec::len);
                        Value::Array(vec![Value::Null; n])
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
                if let Some(err) = msg.get("error") {
                    let text = err["message"]
                        .as_str()
                        .unwrap_or("request failed")
                        .to_string();
                    events.push(LspEvent::Error(text));
                    return;
                }
                let result = &msg["result"];
                match kind {
                    Pending::Initialize => {
                        let encoding = result["capabilities"]["positionEncoding"]
                            .as_str()
                            .unwrap_or("utf-16");
                        if encoding != "utf-32" {
                            events.push(LspEvent::Error(format!(
                                "rust-analyzer uses {encoding} positions; rim needs utf-32 (update rust-analyzer)"
                            )));
                            return;
                        }
                        let _ = self.notify("initialized", json!({}));
                        self.ready = true;
                        // Busy from here on only while it reports progress.
                        events.push(LspEvent::Busy(self.progress > 0));
                    }
                    Pending::Hover => events.push(LspEvent::Hover(hover_text(result))),
                    Pending::Rename => events.push(LspEvent::Rename(workspace_edit(result))),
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
            // Type 1 = error. Everything else is chatter.
            "window/showMessage" if params["type"].as_i64() == Some(1) => {
                let text = params["message"].as_str().unwrap_or_default();
                events.push(LspEvent::Error(format!("rust-analyzer: {text}")));
            }
            _ => {}
        }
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

fn position_params(path: &Path, pos: Position) -> Value {
    json!({
        "textDocument": { "uri": path_to_uri(path) },
        "position": { "line": pos.line, "character": pos.col },
    })
}

/// Markdown from any of the hover content shapes.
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
    let pos = |p: &Value| {
        Some(Position::new(
            p["line"].as_u64()? as usize,
            p["character"].as_u64()? as usize,
        ))
    };
    Some(TextEdit {
        start: pos(&v["range"]["start"])?,
        end: pos(&v["range"]["end"])?,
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
}
