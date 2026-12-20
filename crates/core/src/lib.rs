//! Rudi – **R**epository **U**pdates **D**one **I**ntuitively.
//!
//! A git workflow for people who edit content in a repository without knowing git. A developer
//! prepares the repository once (optionally with `.config/rudi.toml`); afterwards three
//! plain-language actions are enough:
//!
//! * **Get latest version** ([`WorkingCopy::get_latest`]): sets local changes aside and checks out the
//!   latest version of the default branch.
//! * **Save changes** ([`WorkingCopy::save`]): commits the changed files of the content scope to a
//!   personal branch (created from a pattern when on the default branch) and pushes it.
//! * **Ask for review** ([`WorkingCopy::publish`]): creates or updates a merge request (GitLab) or
//!   pull request (GitHub) with reviewers.
//!
//! The settings of these actions are a *workflow*. Besides the standard one, the configuration can
//! define named workflows, e.g. for a release phase ([`selection`]).
//!
//! The crate does no I/O itself: git, HTTP, files and the clock are reached through the
//! [`Host`] trait. `rudi-git-native` implements it for desktop programs; a JavaScript host (VS Code
//! extension) can implement it for WebAssembly (`rudi-wasm`). Front ends talk to the workflow
//! through the JSON API in [`api`].
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod api;
pub mod commit;
pub mod config;
pub mod error;
pub mod forge;
pub mod git;
pub mod host;
pub mod i18n;
pub mod profile;
pub mod scope;
pub mod secret;
pub mod selection;
pub mod workflow;

pub use commit::BreakingStyle;
pub use config::Config;
pub use error::{Error, Result};
pub use forge::{Forge, MergeRequest, MergeRequestDraft, MergeRequestState, Provider, User};
pub use host::{GitOutput, GitRequest, Host, HttpRequest, HttpResponse, Timestamp};
pub use profile::Profile;
pub use selection::{WorkflowInfo, WorkflowItem};
pub use workflow::{
    ChangeKind, FileChange, GetLatestOptions, GetLatestReport, PublishOptions, PublishReport, SaveOptions, SaveReport, State, Status, StatusOptions, Versions,
    WorkingCopy,
};

#[cfg(test)]
pub(crate) mod testing;
