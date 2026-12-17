//! Everything the workflow needs from its environment.
//!
//! The workflow itself does no I/O: it runs git, talks to the server, reads files and asks for the
//! time through a [`Host`]. The methods are `async` so that a JavaScript host (WebAssembly in a
//! VS Code extension) can answer with promises; native hosts simply do the work synchronously.
//! The futures need not be `Send`: native front ends run the workflow on a worker thread with a
//! simple executor (`rudi_git_native::block_on`).
//!
//! All request and answer types are serializable, so a host in another language can exchange them
//! as JSON.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Result;

/// A git command to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRequest {
    /// Working directory (`git -C <dir>`).
    pub dir: PathBuf,
    /// Arguments after `git`.
    pub args: Vec<String>,
    /// Text for stdin (credentials, path lists); `None`: stdin is closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// The command contacts the server (`fetch`, `push`, `clone`, `ls-remote`). Only then may a
    /// host allow interactive sign-in (Git Credential Manager); terminal prompts are never allowed.
    #[serde(default)]
    pub network: bool,
}

/// Result of a git command that could be started.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitOutput {
    /// Exit code (0: success).
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// An HTTP request to the server's REST API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// JSON body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

/// Answer of the server; error statuses are answers, too.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    /// Response headers (names in any case).
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl HttpResponse {
    /// Header value, name compared case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Local date and time (the host knows the time zone).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timestamp {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl Timestamp {
    /// `2026-12-17`
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `0930`
    pub fn time(&self) -> String {
        format!("{:02}{:02}", self.hour, self.minute)
    }

    /// `20261217-093012`, for names of backups.
    pub fn compact(&self) -> String {
        format!("{:04}{:02}{:02}-{:02}{:02}{:02}", self.year, self.month, self.day, self.hour, self.minute, self.second)
    }
}

/// The environment of the workflow.
#[allow(async_fn_in_trait)]
pub trait Host {
    /// Runs git. A failing command is an `Ok` with its exit code; `Err(Error::GitNotFound)` when
    /// git cannot be started.
    async fn git(&self, request: GitRequest) -> Result<GitOutput>;
    /// Sends an HTTP request. `Err` only when the server cannot be reached.
    async fn http(&self, request: HttpRequest) -> Result<HttpResponse>;
    /// Content of a file, `None` if it does not exist.
    async fn read_file(&self, path: &Path) -> Result<Option<Vec<u8>>>;
    /// Writes a file, creating missing parent directories.
    async fn write_file(&self, path: &Path, data: &[u8]) -> Result<()>;
    /// Removes a file; a missing file is not an error.
    async fn remove_file(&self, path: &Path) -> Result<()>;
    /// Whether a file or directory exists.
    async fn exists(&self, path: &Path) -> Result<bool>;
    /// Environment variable (trimmed, empty counts as missing).
    fn env(&self, name: &str) -> Option<String>;
    /// Current local time.
    fn now(&self) -> Timestamp;
    /// Directory of the user's Rudi settings (`%APPDATA%\rudi`), `None` if there is none.
    fn config_dir(&self) -> Option<PathBuf>;
}
