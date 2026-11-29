//! Read-only LSP client, configured by the operator, never discovered from
//! `PATH` on its own.

mod client;
mod protocol;

pub use client::{LspClient, LspManager};
pub use protocol::file_uri;

use std::path::Path;

/// One explicitly registered language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServer {
    pub name: String,
    pub language: String,
    pub command: String,
    pub args: Vec<String>,
    pub extensions: Vec<String>,
    pub timeout_ms: u64,
}

impl LspServer {
    pub fn matches(&self, path: &Path) -> bool {
        let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
            return false;
        };
        let extension = extension.trim_start_matches('.').to_ascii_lowercase();
        self.extensions.iter().any(|candidate| {
            candidate
                .trim_start_matches('.')
                .eq_ignore_ascii_case(&extension)
        })
    }

    pub fn language_id(&self) -> &str {
        if self.language.is_empty() {
            "plaintext"
        } else {
            &self.language
        }
    }
}

/// The capability configured by `lsp.servers`. Empty means no `lsp` tool.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LspOptions {
    pub servers: Vec<LspServer>,
}
