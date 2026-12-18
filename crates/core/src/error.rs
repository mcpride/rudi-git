//! Errors of the workflow, with a stable `kind` for front ends.

use std::fmt;

use crate::i18n::t;
use crate::tf;

/// The messages are translated when the error is created ([`crate::i18n`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Git {
        command: String,
        message: String,
    },
    /// The SSH connection to the server failed, but the server may be reachable by HTTPS
    /// ([`crate::WorkingCopy::use_https`]).
    Ssh {
        command: String,
        message: String,
        /// Address of the repository with HTTPS.
        https_url: String,
    },
    /// `git` could not be started: not installed or not on the `PATH`.
    GitNotFound,
    /// The folder is not inside a git working copy.
    NotARepository(String),
    /// git does not trust the working copy, because it belongs to another user; the folder as git
    /// expects it in `safe.directory`. See [`crate::workflow::trust_repository`].
    Untrusted(String),
    Config(String),
    Forge(String),
    Workflow(String),
    Io(String),
    /// A request of the JSON API could not be understood.
    InvalidRequest(String),
}

impl Error {
    /// Stable identifier for front ends (`git`, `git_not_found`, `not_a_repository`, `untrusted`, `ssh`, …).
    pub fn kind(&self) -> &'static str {
        match self {
            Error::Git { .. } => "git",
            Error::Ssh { .. } => "ssh",
            Error::GitNotFound => "git_not_found",
            Error::NotARepository(_) => "not_a_repository",
            Error::Untrusted(_) => "untrusted",
            Error::Config(_) => "config",
            Error::Forge(_) => "forge",
            Error::Workflow(_) => "workflow",
            Error::Io(_) => "io",
            Error::InvalidRequest(_) => "invalid_request",
        }
    }

    /// The folder the user has to trust ([`Error::Untrusted`]), for display.
    pub fn untrusted_folder(&self) -> Option<&str> {
        match self {
            // git writes network folders as `%(prefix)///server/share`.
            Error::Untrusted(folder) => Some(folder.strip_prefix("%(prefix)/").unwrap_or(folder)),
            _ => None,
        }
    }

    /// The address to use instead of SSH ([`Error::Ssh`]).
    pub fn https_url(&self) -> Option<&str> {
        match self {
            Error::Ssh { https_url, .. } => Some(https_url),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Git { command, message } | Error::Ssh { command, message, .. } => write!(f, "git {command}: {message}"),
            Error::GitNotFound => f.write_str(&t(
                "git was not found. Install git (on Windows: Git for Windows with the option \"Git from the command line and also from 3rd-party software\") and start the program again.",
            )),
            Error::NotARepository(dir) => {
                f.write_str(&tf!("{dir} is not inside a git working copy. Open the folder of a repository or get (clone) one first.", dir = dir))
            }
            Error::Untrusted(folder) => f.write_str(&tf!(
                "git does not trust the working copy (it belongs to another user). If you trust it, allow it with: git config --global --add safe.directory \"{folder}\"",
                folder = folder
            )),
            Error::Config(m) | Error::Forge(m) | Error::Workflow(m) | Error::Io(m) | Error::InvalidRequest(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T, E = Error> = std::result::Result<T, E>;
