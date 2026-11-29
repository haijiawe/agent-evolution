//! A tiny, deterministic LSP server used by `crates/tool/tests/lsp.rs`.
//!
//! It exists so the client's framing, initialize handshake, document lifecycle,
//! timeout and response formatting can be tested without depending on a real
//! language server being installed on the machine. It is not a product server.

use std::io::{self, BufRead, BufReader, Write};

use serde_json::{json, Value};

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut stdout = io::stdout();
    loop {
        let Some(message) = read(&mut reader)? else {
            return Ok(());
        };
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        if method == "exit" {
            return Ok(());
        }
        let Some(id) = message.get("id").cloned() else {
            continue;
        };
        let uri = message
            .get("params")
            .and_then(|params| params.get("textDocument"))
            .and_then(|document| document.get("uri"))
            .and_then(Value::as_str)
            .unwrap_or("file:///tmp/fake.rs")
            .to_string();
        let result = match method {
            "initialize" => json!({
                "capabilities": {
                    "documentSymbolProvider": true,
                    "definitionProvider": true,
                    "referencesProvider": true,
                    "hoverProvider": true,
                    "diagnosticProvider": {"interFileDependencies": false, "workspaceDiagnostics": false}
                }
            }),
            "textDocument/documentSymbol" => json!([
                {
                    "name": "alpha",
                    "kind": 12,
                    "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 8}},
                    "selectionRange": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 8}}
                }
            ]),
            "textDocument/definition" => json!([
                {
                    "uri": uri,
                    "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 8}}
                }
            ]),
            "textDocument/references" => json!([
                {
                    "uri": uri,
                    "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 8}}
                },
                {
                    "uri": uri,
                    "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 5}}
                }
            ]),
            "textDocument/hover" => json!({
                "contents": {"kind": "plaintext", "value": "alpha: i32"}
            }),
            "textDocument/diagnostic" => json!({
                "kind": "full",
                "items": [{
                    "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 8}},
                    "severity": 2,
                    "source": "fake-lsp",
                    "message": "alpha is unused"
                }]
            }),
            "shutdown" => Value::Null,
            _ => {
                write(
                    &mut stdout,
                    &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}}),
                )?;
                continue;
            }
        };
        write(
            &mut stdout,
            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
        )?;
    }
}

fn read<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let Some(length) = length else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "missing length"));
    };
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn write<W: Write>(writer: &mut W, value: &Value) -> io::Result<()> {
    let body =
        serde_json::to_vec(value).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}
