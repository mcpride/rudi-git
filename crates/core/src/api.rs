//! The JSON API shared by all front ends.
//!
//! Every action is a *method* with JSON parameters; the answer is a [`Reply`] with the result or
//! an error, plus the git commands that were run (`log`). The desktop GUI sends the methods
//! through Tauri, a VS Code extension through WebAssembly (`rudi-wasm`), and the MCP server and
//! the command line use the typed functions directly.
//!
//! | Method | Parameters | Result |
//! |---|---|---|
//! | `repo_info` | [`DirParams`] | [`RepoInfo`] |
//! | `status` | [`StatusParams`] | [`Status`] |
//! | `workflows` | [`DirParams`] | list of [`WorkflowItem`]: the standard workflow (`id` is `null`) and the named ones |
//! | `select_workflow` | [`SelectWorkflowParams`] | `null`; `get_latest` then switches to the workflow |
//! | `versions` | [`DirParams`] | [`Versions`]: branches and tags for `get_latest` |
//! | `get_latest` | [`GetLatestParams`] | [`GetLatestReport`] |
//! | `save_defaults` | [`DirParams`] | [`SaveOptions`]; `branch` is the one `save` uses when none is given |
//! | `save` | [`SaveParams`] | [`SaveReport`] |
//! | `publish_defaults` | [`DirParams`] | [`PublishOptions`] |
//! | `reviewers` | [`DirParams`] | list of [`User`] |
//! | `publish` | [`PublishParams`] | [`PublishReport`] |
//! | `login` | [`LoginParams`] | [`User`] |
//! | `logout` | [`DirParams`] | `null` |
//! | `init` | [`DirParams`] | path of the new configuration file |
//! | `config` | [`DirParams`] | [`ConfigInfo`] |
//! | `clone` | [`CloneParams`] | path of the new working copy |
//! | `trust` | [`DirParams`] | path of the working copy; only after the user agreed (error `untrusted`) |
//! | `use_https` | [`DirParams`] | new address; only after the user agreed (error `ssh`, `https_url` of the status) |

use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Files;
use crate::forge::User;
use crate::host::Host;
use crate::profile::Profile;
use crate::selection::WorkflowItem;
use crate::workflow::{
    self, GetLatestOptions, GetLatestReport, PublishOptions, PublishReport, RepoInfo, SaveOptions, SaveReport, Status, StatusOptions, Versions, WorkingCopy,
};
use crate::{Error, Result, tf};

/// All methods of [`call`].
pub const METHODS: &[&str] = &[
    "repo_info",
    "status",
    "workflows",
    "select_workflow",
    "versions",
    "get_latest",
    "save_defaults",
    "save",
    "publish_defaults",
    "reviewers",
    "publish",
    "login",
    "logout",
    "init",
    "config",
    "clone",
    "trust",
    "use_https",
];

/// A folder inside the working copy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirParams {
    /// Folder inside the git working copy (absolute path).
    pub dir: String,
    /// Id of another workflow for this call, or `standard` (default: the selected one).
    #[serde(default)]
    pub workflow: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusParams {
    /// Folder inside the git working copy (absolute path).
    pub dir: String,
    /// Id of another workflow for this call, or `standard` (default: the selected one).
    #[serde(default)]
    pub workflow: Option<String>,
    /// Ask the server: git fetch and the state of the merge/pull request (default false).
    #[serde(default)]
    pub online: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetLatestParams {
    /// Folder inside the git working copy (absolute path).
    pub dir: String,
    /// Id of another workflow for this call, or `standard` (default: the selected one).
    #[serde(default)]
    pub workflow: Option<String>,
    /// Branch to check out (default: the default branch).
    #[serde(default)]
    pub branch: Option<String>,
    /// Commit or tag to check out read-only (overrides `branch`).
    #[serde(default)]
    pub commit: Option<String>,
    /// Newest version of the submodules instead of the one the project uses.
    #[serde(default)]
    pub update_submodules: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveParams {
    /// Folder inside the git working copy (absolute path).
    pub dir: String,
    /// Id of another workflow for this call, or `standard` (default: the selected one).
    #[serde(default)]
    pub workflow: Option<String>,
    /// Summary of the changes, the header of the commit message: present tense, not capitalized, no
    /// period at the end (default: from the configuration).
    #[serde(default)]
    pub message: Option<String>,
    /// Further details, the body of the commit message.
    #[serde(default)]
    pub details: Option<String>,
    /// The changes break something for others (the next version is a major one).
    #[serde(default)]
    pub breaking: bool,
    /// What breaks and what to do about it (default: the summary); a text implies `breaking`.
    #[serde(default)]
    pub breaking_description: Option<String>,
    /// Kind of change, the conventional commit type: feat, fix, docs, chore or "" (default: from the configuration).
    #[serde(default)]
    pub kind: Option<String>,
    /// Skip the CI pipeline (default: from the configuration).
    #[serde(default)]
    pub ci_skip: Option<bool>,
    /// Name of a new branch (default: the current one; generated when on the default branch).
    #[serde(default)]
    pub branch: Option<String>,
    /// Only these changed files (working copy paths as in `status.changed`; default: all).
    #[serde(default)]
    pub files: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishParams {
    /// Folder inside the git working copy (absolute path).
    pub dir: String,
    /// Id of another workflow for this call, or `standard` (default: the selected one).
    #[serde(default)]
    pub workflow: Option<String>,
    /// Title of the merge/pull request (default: from the configuration, with `publish.squash` from the commits).
    #[serde(default)]
    pub title: Option<String>,
    /// Description (default: from the configuration, with `publish.squash` also from the commits).
    #[serde(default)]
    pub description: Option<String>,
    /// Target branch (default: from the configuration or the default branch).
    #[serde(default)]
    pub target: Option<String>,
    /// Usernames of the reviewers (default: from the configuration).
    #[serde(default)]
    pub reviewers: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginParams {
    /// Folder inside the git working copy (absolute path).
    pub dir: String,
    /// Id of another workflow for this call, or `standard` (default: the selected one).
    #[serde(default)]
    pub workflow: Option<String>,
    /// Personal access token of the server.
    pub token: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneParams {
    /// Address of the repository (https://… or git@…).
    pub url: String,
    /// New folder for the working copy (absolute path; its parent folder must exist).
    pub target: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectWorkflowParams {
    /// Folder inside the git working copy (absolute path).
    pub dir: String,
    /// Id of the workflow (`null` or `standard`: the standard workflow).
    #[serde(default)]
    pub id: Option<String>,
}

/// The effective configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigInfo {
    pub files: Files,
    /// Effective configuration as TOML.
    pub toml: String,
}

/// Result of an action and the git commands it ran.
#[derive(Debug)]
pub struct Outcome<T> {
    pub result: Result<T>,
    pub log: Vec<String>,
}

impl<T> Outcome<T> {
    fn err(e: Error) -> Self {
        Self { result: Err(e), log: Vec::new() }
    }
}

/// Error of a [`Reply`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorInfo {
    /// Stable identifier, see [`Error::kind`].
    pub kind: String,
    pub message: String,
    /// The folder to trust (kind `untrusted`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Address to use instead of SSH (kind `ssh`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub https_url: Option<String>,
}

impl From<Error> for ErrorInfo {
    fn from(e: Error) -> Self {
        Self { kind: e.kind().into(), message: e.to_string(), folder: e.untrusted_folder().map(str::to_string), https_url: e.https_url().map(str::to_string) }
    }
}

/// Answer of [`call`]: `{"result": …, "log": […]}` or `{"error": {"kind", "message"}, "log": […]}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorInfo>,
    #[serde(default)]
    pub log: Vec<String>,
}

impl<T: Serialize> From<Outcome<T>> for Reply {
    fn from(o: Outcome<T>) -> Self {
        let result = o.result.and_then(|v| serde_json::to_value(v).map_err(|e| Error::Io(e.to_string())));
        match result {
            Ok(v) => Reply { result: Some(v), error: None, log: o.log },
            Err(e) => Reply { result: None, error: Some(e.into()), log: o.log },
        }
    }
}

async fn with<H: Host, T>(host: H, profile: &Profile, dir: &str, workflow: &Option<String>, f: impl AsyncFnOnce(&WorkingCopy<H>) -> Result<T>) -> Outcome<T> {
    match WorkingCopy::detect_with(host, Path::new(dir.trim()), profile, workflow.as_deref()).await {
        Ok(wf) => {
            let result = f(&wf).await;
            Outcome { result, log: wf.take_log() }
        }
        Err(e) => Outcome::err(e),
    }
}

pub async fn repo_info<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<RepoInfo> {
    with(host, profile, &p.dir, &p.workflow, async |wf| Ok(wf.info().await)).await
}

pub async fn status<H: Host>(host: H, profile: &Profile, p: StatusParams) -> Outcome<Status> {
    with(host, profile, &p.dir, &p.workflow, async |wf| wf.status(StatusOptions { fetch: p.online, online: p.online }).await).await
}

pub async fn workflows<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<Vec<WorkflowItem>> {
    with(host, profile, &p.dir, &p.workflow, async |wf| Ok(wf.workflows().await)).await
}

pub async fn select_workflow<H: Host>(host: H, profile: &Profile, p: SelectWorkflowParams) -> Outcome<()> {
    with(host, profile, &p.dir, &None, async |wf| wf.select_workflow(p.id.as_deref()).await).await
}

pub async fn versions<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<Versions> {
    with(host, profile, &p.dir, &p.workflow, async |wf| Ok(wf.versions().await)).await
}

pub async fn get_latest<H: Host>(host: H, profile: &Profile, p: GetLatestParams) -> Outcome<GetLatestReport> {
    let opts = GetLatestOptions { branch: p.branch, commit: p.commit, update_submodules: p.update_submodules };
    with(host, profile, &p.dir, &p.workflow, async |wf| wf.get_latest(&opts).await).await
}

pub async fn save_defaults<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<SaveOptions> {
    with(host, profile, &p.dir, &p.workflow, async |wf| {
        let mut opts = wf.save_defaults().await;
        opts.branch = Some(wf.save_branch().await);
        Ok(opts)
    })
    .await
}

pub async fn save<H: Host>(host: H, profile: &Profile, p: SaveParams) -> Outcome<SaveReport> {
    with(host, profile, &p.dir, &p.workflow, async |wf| {
        let mut opts = wf.save_defaults().await;
        if let Some(m) = p.message {
            opts.message = m;
        }
        if let Some(k) = p.kind {
            opts.prefix = k;
        }
        opts.details = p.details.unwrap_or_default();
        opts.breaking_description = p.breaking_description.unwrap_or_default();
        opts.breaking = p.breaking || !opts.breaking_description.trim().is_empty();
        if let Some(c) = p.ci_skip {
            opts.ci_skip = c;
        }
        opts.branch = p.branch;
        opts.files = p.files;
        wf.save(&opts).await
    })
    .await
}

pub async fn publish_defaults<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<PublishOptions> {
    with(host, profile, &p.dir, &p.workflow, async |wf| Ok(wf.publish_defaults().await)).await
}

pub async fn reviewers<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<Vec<User>> {
    with(host, profile, &p.dir, &p.workflow, async |wf| {
        let forge = wf.forge().await?;
        wf.reviewer_candidates(&forge).await
    })
    .await
}

pub async fn publish<H: Host>(host: H, profile: &Profile, p: PublishParams) -> Outcome<PublishReport> {
    with(host, profile, &p.dir, &p.workflow, async |wf| {
        let mut opts = wf.publish_defaults_for(p.target.as_deref()).await;
        if let Some(v) = p.title {
            opts.title = v;
        }
        if let Some(v) = p.description {
            opts.description = v;
        }
        if let Some(v) = p.reviewers {
            opts.reviewers = v;
        }
        let forge = wf.forge().await?;
        wf.publish(&forge, &opts).await
    })
    .await
}

pub async fn login<H: Host>(host: H, profile: &Profile, p: LoginParams) -> Outcome<User> {
    with(host, profile, &p.dir, &p.workflow, async |wf| wf.sign_in(&p.token).await).await
}

pub async fn logout<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<()> {
    with(host, profile, &p.dir, &p.workflow, async |wf| wf.sign_out().await).await
}

pub async fn init<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<PathBuf> {
    with(host, profile, &p.dir, &p.workflow, async |wf| wf.init_config().await).await
}

pub async fn config<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<ConfigInfo> {
    with(host, profile, &p.dir, &p.workflow, async |wf| Ok(ConfigInfo { files: wf.config_files().clone(), toml: wf.config().to_toml() })).await
}

pub async fn clone<H: Host>(host: H, _profile: &Profile, p: CloneParams) -> Outcome<PathBuf> {
    let (result, log) = workflow::clone_repository(host, &p.url, Path::new(p.target.trim())).await;
    Outcome { result, log }
}

/// Trusts a working copy of another user, see [`workflow::trust_repository`].
pub async fn trust<H: Host>(host: H, _profile: &Profile, p: DirParams) -> Outcome<String> {
    let (result, log) = workflow::trust_repository(host, Path::new(p.dir.trim())).await;
    Outcome { result, log }
}

/// Replaces SSH by HTTPS for the server, see [`WorkingCopy::use_https`].
pub async fn use_https<H: Host>(host: H, profile: &Profile, p: DirParams) -> Outcome<String> {
    with(host, profile, &p.dir, &p.workflow, async |wf| wf.use_https().await).await
}

fn params<P: DeserializeOwned>(params: Value) -> Result<P> {
    let params = if params.is_null() { Value::Object(Default::default()) } else { params };
    serde_json::from_value(params).map_err(|e| Error::InvalidRequest(tf!("Invalid parameters: {error}", error = e)))
}

async fn run<P: DeserializeOwned, T: Serialize>(p: Value, method: impl AsyncFnOnce(P) -> Outcome<T>) -> Reply {
    match params(p) {
        Ok(p) => method(p).await.into(),
        Err(e) => Outcome::<()>::err(e).into(),
    }
}

/// Runs a method with JSON parameters.
pub async fn call<H: Host>(host: H, profile: &Profile, method: &str, p: Value) -> Reply {
    macro_rules! run {
        ($f:ident) => {
            run(p, async |p| $f(host, profile, p).await).await
        };
    }
    match method {
        "repo_info" => run!(repo_info),
        "status" => run!(status),
        "workflows" => run!(workflows),
        "select_workflow" => run!(select_workflow),
        "versions" => run!(versions),
        "get_latest" => run!(get_latest),
        "save_defaults" => run!(save_defaults),
        "save" => run!(save),
        "publish_defaults" => run!(publish_defaults),
        "reviewers" => run!(reviewers),
        "publish" => run!(publish),
        "login" => run!(login),
        "logout" => run!(logout),
        "init" => run!(init),
        "config" => run!(config),
        "clone" => run!(clone),
        "trust" => run!(trust),
        "use_https" => run!(use_https),
        other => Reply::from(Outcome::<()>::err(Error::InvalidRequest(tf!(
            "Unknown method \"{method}\" (known: {methods})",
            method = other,
            methods = METHODS.join(", ")
        )))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;

    #[test]
    fn errors_have_a_kind() {
        let r = pollster::block_on(call(FakeHost::default(), &Profile::rudi(), "status", serde_json::json!({"dir": "/x"})));
        assert_eq!(r.error.map(|e| e.kind), Some("git_not_found".to_string()));
        let r = pollster::block_on(call(FakeHost::default(), &Profile::rudi(), "status", serde_json::json!({"online": "yes"})));
        assert_eq!(r.error.map(|e| e.kind), Some("invalid_request".to_string()));
        let r = pollster::block_on(call(FakeHost::default(), &Profile::rudi(), "fly", Value::Null));
        assert!(r.error.unwrap().message.contains("repo_info"));
    }
}
