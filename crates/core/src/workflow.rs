//! Workflow state and the actions "get latest version", "save changes" and "ask for review".

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::commit::{self, NewCommit, Squash};
use crate::config::{self, Config, Files, STANDARD, Settings};
use crate::forge::github::GitHub;
use crate::forge::gitlab::GitLab;
use crate::forge::{self, Forge, ForgeClient, MergeRequest, MergeRequestDraft, MergeRequestQuery, MergeRequestState, Provider, User};
use crate::git::{Change, Git, Snapshot};
use crate::host::Host;
use crate::i18n::t;
use crate::profile::Profile;
use crate::scope::{self, Scope};
use crate::secret::{self, TokenRef};
use crate::selection::{self, Choice, Origin, WorkflowInfo, WorkflowItem};
use crate::{Error, Result, tf};

/// State of the working copy from the user's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// On the default branch, nothing changed, nothing new on the server.
    UpToDate,
    /// On the default branch, the server has a newer version.
    UpdateAvailable,
    /// Content changed or commits not yet pushed.
    Modified,
    /// Changes are on the server in a personal branch, no merge request yet.
    Saved,
    /// A merge request is open.
    InReview,
    /// The merge request was merged (or the branch removed on the server).
    Published,
    /// A specific commit is checked out.
    Detached,
}

impl State {
    /// Short description (translated).
    pub fn label(self) -> String {
        t(match self {
            State::UpToDate => "Up to date",
            State::UpdateAvailable => "Update available",
            State::Modified => "Changes not saved on the server",
            State::Saved => "Saved, not yet in review",
            State::InReview => "In review",
            State::Published => "Published",
            State::Detached => "Fixed version",
        })
    }

    /// What to do next (translated); `provider` chooses the server's term (merge request, pull request).
    pub fn hint(self, provider: Option<Provider>) -> String {
        t(match self {
            State::UpToDate => "Everything is up to date. Edit the files, then save your changes.",
            State::UpdateAvailable => "A newer version is available on the server: get the latest version.",
            State::Modified => "There are changes that are not yet saved on the server: save the changes.",
            State::Saved => "Your changes are saved on the server. When you are done, ask for a review.",
            State::InReview if provider == Some(Provider::GitHub) => "The pull request is waiting for review. You can still save further changes.",
            State::InReview => "The merge request is waiting for review. You can still save further changes.",
            State::Published => "Your changes were accepted. Get the latest version to continue.",
            State::Detached => "A fixed version is checked out. Get the latest version to continue working.",
        })
    }
}

/// Kind of change of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    /// Unresolved merge conflict.
    Conflict,
}

impl ChangeKind {
    fn of(code: &str) -> ChangeKind {
        if code.contains('U') || code == "AA" || code == "DD" {
            ChangeKind::Conflict
        } else if code == "??" || code.contains('A') {
            ChangeKind::Added
        } else if code.contains('D') {
            ChangeKind::Deleted
        } else if code.contains('R') {
            ChangeKind::Renamed
        } else {
            ChangeKind::Modified
        }
    }
}

/// A changed file (working copy path with `/`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub kind: ChangeKind,
    /// A submodule, not a file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub submodule: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusOptions {
    /// Run `git fetch` first.
    #[serde(default)]
    pub fetch: bool,
    /// Ask the server for merge requests.
    #[serde(default)]
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub state: State,
    /// Short description of the state.
    pub label: String,
    /// What to do next.
    pub hint: String,
    /// Kind of server (`None`: git only).
    pub provider: Option<Provider>,
    /// The workflow that applies to the current branch.
    pub workflow: WorkflowInfo,
    /// The selected workflow when "get latest version" will switch to it.
    pub next_workflow: Option<WorkflowInfo>,
    /// `None` when detached.
    pub branch: Option<String>,
    /// Base branch of the workflow.
    pub default_branch: String,
    /// Changed files of the content: saved by "save changes".
    pub changed: Vec<FileChange>,
    /// Changed files outside of the content: never saved, but set aside by "get latest version".
    pub other_changes: Vec<FileChange>,
    /// Local commits not on the server.
    pub unpushed: usize,
    /// Commits on the server's default branch missing locally (on the default branch only).
    pub behind: usize,
    /// The branch was removed on the server (typically after merging).
    pub upstream_gone: bool,
    /// "Ask for review" is possible: everything committed on the own branch is on the server.
    /// Changed files do not matter, they may stay local (backups, generated files).
    pub can_review: bool,
    pub merge_request: Option<MergeRequest>,
    /// Other open merge requests of Rudi branches (possible conflicts).
    pub other_requests: Vec<MergeRequest>,
    /// The server could not be reached by SSH: address of the repository with HTTPS
    /// ([`WorkingCopy::use_https`]).
    pub https_url: Option<String>,
    /// Non-fatal problems (offline, missing token, ...).
    pub warnings: Vec<String>,
}

impl Status {
    /// The server's notation of the merge request number (`!12`, `#12`).
    pub fn reference(&self, iid: u64) -> String {
        self.provider.unwrap_or(Provider::GitLab).reference(iid)
    }

    pub fn on_default_branch(&self) -> bool {
        self.branch.as_deref() == Some(self.default_branch.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetLatestOptions {
    /// Branch to check out (default: the default branch).
    #[serde(default)]
    pub branch: Option<String>,
    /// Specific commit, tag or remote branch to check out read-only (overrides `branch`).
    #[serde(default)]
    pub commit: Option<String>,
    /// Check out the newest version of the submodules instead of the one the project uses; they
    /// are changes to save then.
    #[serde(default)]
    pub update_submodules: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GetLatestReport {
    /// Branch or commit now checked out.
    pub target: String,
    /// Short commit hash.
    pub commit: String,
    /// Stash message when local changes were set aside (`git stash list`).
    pub backup: Option<String>,
    /// Backup ref of local commits that were not on the server.
    pub saved_commits: Option<String>,
    /// Submodules that could not be updated.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveOptions {
    /// Summary of the changes: the header of the commit message without the type.
    pub message: String,
    /// Further details: the body of the commit message.
    #[serde(default)]
    pub details: String,
    /// Conventional commit type (`feat`, `fix`, `docs`, `chore`, empty).
    pub prefix: String,
    /// The changes break something for others; marked according to `save.breaking_change`.
    #[serde(default)]
    pub breaking: bool,
    /// What breaks (empty: the summary).
    #[serde(default)]
    pub breaking_description: String,
    pub ci_skip: bool,
    /// Name of a new branch (default: from the pattern when on the default branch).
    #[serde(default)]
    pub branch: Option<String>,
    /// Only these changed files of the content (default: all of them).
    #[serde(default)]
    pub files: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SaveReport {
    pub branch: String,
    pub created_branch: bool,
    /// Short hash of the new commit.
    pub commit: Option<String>,
    pub message: String,
    pub files: Vec<String>,
    pub pushed: bool,
    pub nothing_to_do: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishOptions {
    pub title: String,
    pub description: String,
    /// Target branch (empty: configured target or default branch).
    pub target: String,
    /// Usernames of the people who check the changes: reviewers and/or assignees of the merge
    /// request according to `publish.assign_as`.
    pub reviewers: Vec<String>,
    pub squash: bool,
    pub remove_source_branch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublishReport {
    pub merge_request: MergeRequest,
    /// `!12` or `#12`.
    pub reference: String,
    pub created: bool,
    /// Reasons why a release tool may not see all changes after a squash merge.
    pub warnings: Vec<String>,
}

/// What "get latest version" can check out, as known since the last `git fetch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Versions {
    pub default_branch: String,
    /// Branches on the server, the default branch first.
    pub branches: Vec<String>,
    /// Newest first.
    pub tags: Vec<String>,
}

/// Facts about a working copy for the front ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoInfo {
    pub root: PathBuf,
    /// Folder name of the working copy.
    pub name: String,
    /// A repository or working copy configuration exists (otherwise defaults are used).
    pub configured: bool,
    pub config_files: Files,
    pub provider: Option<Provider>,
    pub server_url: Option<String>,
    pub project: Option<String>,
    /// Where the user creates an access token.
    pub token_page: Option<String>,
    pub has_token: bool,
    /// The workflow that applies to the current branch.
    pub workflow: WorkflowInfo,
    /// The workflows to choose from, the standard one first.
    pub workflows: Vec<WorkflowItem>,
    pub default_branch: String,
    pub user_name: String,
    /// git knows the user's name and e-mail address.
    pub has_identity: bool,
    pub content_paths: Vec<String>,
    pub content_exclude: Vec<String>,
    /// Paths of the submodules that are checked out.
    pub submodules: Vec<String>,
    pub warnings: Vec<String>,
}

/// A git working copy with its workflow configuration.
///
/// Which workflow applies is determined by [`WorkingCopy::detect`]. Detect the working copy again
/// after "get latest version": the branch and the configuration files can be different ones.
pub struct WorkingCopy<H> {
    git: Git<H>,
    profile: Profile,
    settings: Settings,
    /// Settings of the workflow that applies to the current branch.
    config: Config,
    /// Its id (`None`: standard) and name.
    id: Option<String>,
    label: String,
    /// The workflow "get latest version" uses.
    selected: Choice,
    /// Id of the selection (`None`: standard), also when this workflow is no longer configured.
    wanted: Option<String>,
    /// Base branch of workflows without a configured one (`None`: not determined yet).
    fallback_base: Option<String>,
    /// The workflow was given for this call, not taken from the working copy file.
    requested: bool,
    /// Workflows are in use, so the branches have to be remembered.
    several: bool,
    root: PathBuf,
    /// The root as the program spells it (derived from the folder given to `detect`), when
    /// different from git's spelling (8.3 short names, mapped drives, symbolic links).
    given_root: Option<PathBuf>,
    git_dir: PathBuf,
    scope: Scope,
    /// Placeholders of the program (`{project}`) for messages, titles and branch names.
    vars: Vec<(String, String)>,
    default_branch: Mutex<Option<String>>,
}

/// Lower-case branch name component: `Anna Müller` → `anna.mueller`.
pub fn sanitize(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        match c {
            'ä' => out.push_str("ae"),
            'ö' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'ß' => out.push_str("ss"),
            c if c.is_ascii_alphanumeric() || c == '_' || c == '-' => out.push(c),
            c if c.is_whitespace() || c == '.' => out.push('.'),
            _ => out.push('-'),
        }
    }
    let mut cleaned = String::new();
    for c in out.chars() {
        if matches!(c, '.' | '-') && cleaned.ends_with(['.', '-']) {
            continue;
        }
        cleaned.push(c);
    }
    cleaned.trim_matches(['.', '-']).to_string()
}

fn io_error(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::Io(format!("{}: {e}", path.display()))
}

/// Clones `url` into the new folder `target` (its parent folder must exist).
pub async fn clone_repository<H: Host>(host: H, url: &str, target: &Path) -> (Result<PathBuf>, Vec<String>) {
    let url = url.trim();
    let (Some(parent), Some(name)) = (target.parent().filter(|p| !p.as_os_str().is_empty()), target.file_name().and_then(|n| n.to_str())) else {
        return (Err(Error::Workflow(tf!("Invalid target folder \"{folder}\"", folder = target.display()))), Vec::new());
    };
    if url.is_empty() {
        return (Err(Error::Workflow(t("The address of the repository is missing"))), Vec::new());
    }
    let git = Git::new(host, parent);
    let result = git.run_net(&["clone", "--", url, name]).await.map(|_| target.to_path_buf());
    (result, git.take_log())
}

/// The folder of git's advice `git config --global --add safe.directory <folder>` in an error
/// message. It is the folder git compares, not necessarily the one that was opened, and quoted for
/// the shell when necessary.
fn untrusted_folder(message: &str) -> Option<String> {
    let folder = message.lines().find_map(|l| l.split_once("--add safe.directory ")).map(|(_, f)| f.trim())?;
    let folder = match folder.strip_prefix('\'').and_then(|f| f.strip_suffix('\'')) {
        Some(quoted) => quoted.replace("'\\''", "'").replace("'\\!'", "!"),
        None => folder.to_string(),
    };
    (!folder.is_empty()).then_some(folder)
}

/// Root folder of the working copy containing the folder of `git`.
async fn toplevel<H: Host>(git: &Git<H>) -> Result<String> {
    let dir = git.dir().display().to_string();
    match git.query(&["rev-parse", "--show-toplevel"]).await {
        Ok(top) if !top.trim().is_empty() => Ok(top.trim().to_string()),
        Err(Error::Git { message, .. }) if message.contains("safe.directory") => {
            Err(Error::Untrusted(untrusted_folder(&message).unwrap_or_else(|| dir.replace('\\', "/"))))
        }
        Ok(_) | Err(Error::Git { .. }) => Err(Error::NotARepository(dir)),
        Err(e) => Err(e),
    }
}

/// Trusts the working copy containing `dir` although it belongs to another user
/// ([`Error::Untrusted`]): adds this folder to `safe.directory` of the user's git configuration.
/// Returns the root folder; does nothing when git trusts it already.
///
/// Hooks and settings of a trusted repository can start programs: only call it when the user
/// explicitly agreed.
pub async fn trust_repository<H: Host>(host: H, dir: &Path) -> (Result<String>, Vec<String>) {
    let git = Git::new(host, dir);
    let result = async {
        let Err(Error::Untrusted(folder)) = toplevel(&git).await else { return toplevel(&git).await };
        git.run(&["config", "--global", "--add", "safe.directory", &folder]).await?;
        match toplevel(&git).await {
            Err(Error::Untrusted(_)) => Err(Error::Workflow(tf!("git still does not trust the folder \"{folder}\". Please ask a developer.", folder = folder))),
            other => other,
        }
    }
    .await;
    (result, git.take_log())
}

impl<H: Host> WorkingCopy<H> {
    /// The working copy containing `dir`, with its configuration (the profile's defaults if
    /// there is none) and the selected workflow.
    pub async fn detect(host: H, dir: &Path, profile: &Profile) -> Result<WorkingCopy<H>> {
        Self::detect_with(host, dir, profile, None).await
    }

    /// Like [`WorkingCopy::detect`], with another workflow than the selected one (its id, or
    /// `standard`). A branch that belongs to a workflow keeps it.
    pub async fn detect_with(host: H, dir: &Path, profile: &Profile, workflow: Option<&str>) -> Result<WorkingCopy<H>> {
        let probe = Git::new(host, dir);
        let root = PathBuf::from(toplevel(&probe).await?);
        let git_dir = PathBuf::from(probe.query(&["rev-parse", "--absolute-git-dir"]).await?);
        let depth = probe.try_query(&["rev-parse", "--show-prefix"]).await.unwrap_or_default().split('/').filter(|s| !s.is_empty()).count();
        let given_root = dir.ancestors().nth(depth).filter(|r| r.is_absolute() && *r != root).map(Path::to_path_buf);
        let host = probe.into_host();
        let user = host.config_dir().map(|d| d.join(&profile.user_file));
        let repo: Vec<PathBuf> = profile.repo_files().iter().map(|f| root.join(f)).collect();
        let settings = config::load(&host, profile, user.as_deref(), &repo, &git_dir.join(profile.local_file_path())).await?;
        let standard = Choice::standard(&settings.standard);
        let mut wc = WorkingCopy {
            git: Git::new(host, &root),
            profile: profile.clone(),
            settings,
            config: standard.config.clone(),
            id: None,
            label: standard.label.clone(),
            selected: standard,
            wanted: None,
            fallback_base: None,
            requested: false,
            several: false,
            root,
            given_root,
            git_dir,
            scope: Scope::default(),
            vars: Vec::new(),
            default_branch: Mutex::new(None),
        };
        wc.choose_workflow(workflow.map(str::trim).filter(|w| !w.is_empty())).await?;
        wc.scope = Scope::new(&profile.repo_files(), &wc.config.content.paths, &wc.config.content.exclude);
        Ok(wc)
    }

    /// Determines the selected workflow and the one that applies to the current branch.
    async fn choose_workflow(&mut self, requested: Option<&str>) -> Result<()> {
        if let Some(id) = requested {
            self.check_workflow_id(id)?;
        }
        self.requested = requested.is_some();
        let chosen = requested.map(str::to_string).or_else(|| self.settings.selected.clone());
        self.wanted = chosen.clone().filter(|id| id != STANDARD);
        let mut origins: BTreeMap<String, Origin> = self.read_cache(&self.profile.branch_cache()).await.1;
        self.several = !self.settings.named.is_empty() || self.wanted.is_some() || !origins.is_empty();
        if !self.several {
            return Ok(());
        }
        let fallback = self.default_branch().await;
        let choices = selection::choices(&self.settings, &fallback);
        self.fallback_base = Some(fallback);
        let branch = self.git.current_branch().await;
        let origin = branch.as_ref().and_then(|b| origins.remove(b));
        if chosen.is_none() {
            self.wanted = self.profile.preferred().and_then(|id| selection::preferred(&self.settings, &choices, id, origin.as_ref()));
        }
        let Some(selected) = selection::selected(&choices, self.wanted.as_deref(), origin.as_ref()) else { return Ok(()) };
        let active = selection::active(&choices, &selected, branch.as_deref(), origin.as_ref(), self.requested);
        self.default_branch = Mutex::new(None);
        self.selected = selected;
        self.config = active.config;
        self.id = active.id;
        self.label = active.label;
        Ok(())
    }

    fn check_workflow_id(&self, id: &str) -> Result<()> {
        if id == STANDARD || self.settings.named.iter().any(|n| n.id == id) {
            return Ok(());
        }
        let known: Vec<&str> = std::iter::once(STANDARD).chain(self.settings.named.iter().filter(|n| !n.hidden).map(|n| n.id.as_str())).collect();
        Err(Error::Workflow(tf!("Unknown workflow \"{workflow}\" (known: {known})", workflow = id, known = known.join(", "))))
    }

    /// A workflow given for this call must be the one that is used: the changes of a branch
    /// cannot move to another workflow.
    fn check_requested(&self) -> Result<()> {
        match self.next_workflow() {
            Some(next) if self.requested => Err(Error::Workflow(tf!(
                "The current branch belongs to the workflow \"{current}\". Get the latest version of \"{next}\" first.",
                current = self.label,
                next = next.label
            ))),
            _ => Ok(()),
        }
    }

    /// The workflow that applies to the current branch.
    pub async fn workflow(&self) -> WorkflowInfo {
        WorkflowInfo { id: self.id.clone(), label: self.label.clone(), base_branch: self.default_branch().await }
    }

    /// The selected workflow if it is not the one that applies: "get latest version" switches to it.
    pub fn next_workflow(&self) -> Option<WorkflowInfo> {
        let s = &self.selected;
        (s.id != self.id || s.base() != self.config.git.default_branch.trim()).then(|| WorkflowInfo {
            id: s.id.clone(),
            label: s.label.clone(),
            base_branch: s.base().to_string(),
        })
    }

    /// The workflows to choose from, the standard one first.
    pub async fn workflows(&self) -> Vec<WorkflowItem> {
        let fallback = match &self.fallback_base {
            Some(base) => base.clone(),
            None => self.default_branch().await,
        };
        let item = |id: Option<&str>, label: &str, description: &str, base: &str| WorkflowItem {
            id: id.map(str::to_string),
            label: label.to_string(),
            description: description.to_string(),
            base_branch: if base.trim().is_empty() { fallback.clone() } else { base.trim().to_string() },
            selected: id == self.wanted.as_deref(),
        };
        let mut items = vec![item(None, &Choice::standard(&self.settings.standard).label, "", &self.settings.standard.git.default_branch)];
        items.extend(
            self.settings
                .named
                .iter()
                .map(|n| (n, item(Some(&n.id), &n.label, &n.description, &n.config.git.default_branch)))
                .filter(|(n, i)| !n.hidden || i.selected)
                .map(|(_, i)| i),
        );
        if let Some(id) = &self.wanted
            && !items.iter().any(|i| i.selected)
        {
            items.push(item(Some(id), id, "", self.selected.base()));
        }
        items
    }

    /// Selects a workflow for this working copy (`None`: the standard one). Only the setting
    /// changes; "get latest version" then checks out its base branch. If the program prefers a
    /// workflow ([`Profile::preferred_workflow`]), the choice of the standard one is stored as well.
    pub async fn select_workflow(&self, id: Option<&str>) -> Result<()> {
        let id = id.map(str::trim).filter(|id| !id.is_empty() && *id != STANDARD);
        if let Some(id) = id {
            self.check_workflow_id(id)?;
        }
        let path = self.git_dir.join(self.profile.local_file_path());
        let old = self.host().read_file(&path).await?.unwrap_or_default();
        let id = id.or(self.profile.preferred().map(|_| STANDARD));
        let text = config::with_selection(&String::from_utf8_lossy(&old), id)?;
        if text.trim().is_empty() {
            return self.host().remove_file(&path).await;
        }
        self.host().write_file(&path, text.as_bytes()).await
    }

    /// Workflows that are selected or belong to the current branch, but are no longer configured.
    fn missing_workflows(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = [self.wanted.as_deref(), self.id.as_deref()].into_iter().flatten().collect();
        ids.dedup();
        ids.retain(|id| !self.settings.named.iter().any(|n| n.id == *id));
        ids
    }

    /// Problems with the workflows for the status.
    async fn workflow_warnings(&self) -> Vec<String> {
        let mut warnings: Vec<String> = self
            .missing_workflows()
            .into_iter()
            .map(|id| {
                tf!("The workflow \"{workflow}\" is not in the configuration of this version. The settings of the standard workflow apply.", workflow = id)
            })
            .collect();
        let configured = |id: &Option<String>| id.is_some() || !self.settings.standard.git.default_branch.trim().is_empty();
        let mut bases: Vec<(&str, &str)> = Vec::new();
        if configured(&self.id) {
            bases.push((&self.label, self.config.git.default_branch.trim()));
        }
        if configured(&self.selected.id) {
            bases.push((&self.selected.label, self.selected.base()));
        }
        bases.dedup_by_key(|(_, base)| *base);
        let branches = self.remote_branches().await;
        for (label, base) in bases {
            // Without any branch the server was never asked.
            if !branches.is_empty() && !branches.iter().any(|b| b == base) {
                warnings.push(tf!(
                    "The branch \"{branch}\" of the workflow \"{workflow}\" does not exist on the server (any more). Choose another workflow or ask a developer.",
                    branch = base,
                    workflow = label
                ));
            }
        }
        warnings
    }

    /// Remembers that the current workflow is the one of `branch`.
    async fn remember_workflow(&self, branch: &str, id: &Option<String>, base: String) {
        if self.several {
            self.remember(&self.profile.branch_cache(), branch, Some(&Origin { workflow: id.clone(), base })).await;
        }
    }

    /// The working copy containing `dir` if it has a workflow configuration (repository or
    /// working copy), `None` otherwise: for programs that offer the workflow only where a
    /// developer prepared it. Without a configuration it neither runs git nor fails when git is
    /// missing.
    pub async fn detect_configured(host: H, dir: &Path, profile: &Profile) -> Result<Option<WorkingCopy<H>>> {
        let mut root = None;
        for candidate in dir.ancestors() {
            if host.exists(&candidate.join(".git")).await? {
                root = Some(candidate.to_path_buf());
                break;
            }
        }
        let Some(root) = root else { return Ok(None) };
        let mut candidates: Vec<PathBuf> = profile.repo_files().iter().map(|f| root.join(f)).collect();
        candidates.push(root.join(".git").join(profile.local_file_path()));
        let mut configured = false;
        for c in &candidates {
            if host.exists(c).await? {
                configured = true;
                break;
            }
        }
        if !configured {
            return Ok(None);
        }
        let workflow = WorkingCopy::detect(host, dir, profile).await?;
        Ok(workflow.configured().then_some(workflow))
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Restricts the content to the given files (working copy paths with `/`, see
    /// [`WorkingCopy::content_path`]) plus the files matching `content.paths`; e.g. the documents of
    /// a project a program has open. Files outside are "other changes": never saved, but set
    /// aside by "get latest version".
    pub fn set_content_files(&mut self, files: impl IntoIterator<Item = String>) {
        self.scope = Scope::new(&self.profile.repo_files(), &self.config.content.paths, &self.config.content.exclude).with_files(files);
    }

    /// Working copy path (relative to the root, with `/`) of a file, `None` outside of the working copy.
    pub fn content_path(&self, path: &Path) -> Option<String> {
        if !path.is_absolute() {
            return scope::relative_path(&self.root.join(path), &self.root);
        }
        scope::relative_path(path, &self.root).or_else(|| self.given_root.as_deref().and_then(|r| scope::relative_path(path, r)))
    }

    /// Whether a changed file (working copy path) is saved by "save changes".
    pub fn is_content(&self, path: &str) -> bool {
        self.scope.contains(path)
    }

    /// Sets a placeholder of the program (`project` → `{project}`) for the commit message, the
    /// title and description of merge requests and the branch pattern; it overrides a built-in one.
    pub fn set_var(&mut self, name: &str, value: &str) {
        self.vars.retain(|(k, _)| k != name);
        self.vars.push((name.to_string(), value.to_string()));
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn config_files(&self) -> &Files {
        &self.settings.files
    }

    /// A repository or working copy configuration exists.
    pub fn configured(&self) -> bool {
        self.settings.files.repo.is_some() || self.settings.files.local.is_some()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn host(&self) -> &H {
        self.git.host()
    }

    /// git commands run since the last call (for the output window).
    pub fn take_log(&self) -> Vec<String> {
        self.git.take_log()
    }

    /// Writes the configuration template of the profile (`.config/rudi.toml`).
    pub async fn init_config(&self) -> Result<PathBuf> {
        let path = self.root.join(&self.profile.config_file);
        if let Some(existing) = &self.settings.files.repo {
            return Err(Error::Workflow(tf!("{file} already exists", file = existing.display())));
        }
        self.host().write_file(&path, self.profile.template.as_bytes()).await?;
        Ok(path)
    }

    fn remote(&self) -> &str {
        self.config.git.remote.trim()
    }

    fn remote_ref(&self, branch: &str) -> String {
        format!("refs/remotes/{}/{branch}", self.remote())
    }

    /// Base branch of the selected workflow.
    async fn selected_base(&self) -> String {
        let base = self.selected.base();
        if base.is_empty() { self.default_branch().await } else { base.to_string() }
    }

    /// Default branch, the base branch of the workflow: configured, else the remote's HEAD, else `main`/`master`.
    pub async fn default_branch(&self) -> String {
        if let Some(known) = self.default_branch.lock().ok().and_then(|g| g.clone()) {
            return known;
        }
        let configured = self.config.git.default_branch.trim();
        let found = if configured.is_empty() { self.find_default_branch().await } else { configured.to_string() };
        if let Ok(mut g) = self.default_branch.lock() {
            *g = Some(found.clone());
        }
        found
    }

    async fn find_default_branch(&self) -> String {
        let remote = self.remote();
        if let Some(b) = self.git.try_query(&["symbolic-ref", "--short", &format!("refs/remotes/{remote}/HEAD")]).await
            && let Some(b) = b.strip_prefix(&format!("{remote}/"))
        {
            return b.to_string();
        }
        if let Ok(out) = self.git.query_net(&["ls-remote", "--symref", remote, "HEAD"]).await
            && let Some(b) = out.lines().find_map(|l| l.strip_prefix("ref: refs/heads/")).and_then(|l| l.split_whitespace().next())
        {
            return b.to_string();
        }
        for b in ["main", "master"] {
            if self.git.ref_exists(&self.remote_ref(b)).await {
                return b.to_string();
            }
        }
        "main".to_string()
    }

    /// Target branch for merge requests.
    pub async fn target_branch(&self) -> String {
        let t = self.config.publish.target_branch.trim();
        if t.is_empty() { self.default_branch().await } else { t.to_string() }
    }

    fn repo_name(&self) -> String {
        self.root.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
    }

    /// Display name of the user (configured, git `user.name`, login name).
    pub async fn user_name(&self) -> String {
        let configured = self.config.git.user.trim();
        if !configured.is_empty() {
            return configured.to_string();
        }
        if let Some(name) = self.git.try_query(&["config", "user.name"]).await {
            return name;
        }
        self.host().env("USERNAME").or_else(|| self.host().env("USER")).unwrap_or_else(|| "user".to_string())
    }

    async fn vars(&self) -> Vec<(String, String)> {
        let now = self.host().now();
        let mut vars: Vec<(String, String)> = [
            ("user", self.user_name().await),
            ("date", now.date()),
            ("time", now.time()),
            ("repo", self.repo_name()),
            ("branch", self.git.current_branch().await.unwrap_or_default()),
        ]
        .into_iter()
        .filter(|(k, _)| !self.vars.iter().any(|(name, _)| name == k))
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        vars.extend(self.vars.iter().cloned());
        vars
    }

    async fn expand(&self, template: &str) -> String {
        let vars = self.vars().await;
        let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        config::expand(template, &refs)
    }

    /// Default options of "save changes" (from the configuration).
    pub async fn save_defaults(&self) -> SaveOptions {
        let s = &self.config.save;
        SaveOptions { message: self.expand(&s.message).await, prefix: s.semantic_prefix.trim().to_string(), ci_skip: s.ci_skip, ..Default::default() }
    }

    /// Default options of "ask for review" (from the configuration).
    pub async fn publish_defaults(&self) -> PublishOptions {
        self.publish_defaults_for(None).await
    }

    /// Like [`WorkingCopy::publish_defaults`], for another target branch than the configured one.
    /// When the commits are combined (`publish.squash`), title and description are made from them.
    pub async fn publish_defaults_for(&self, target: Option<&str>) -> PublishOptions {
        let p = &self.config.publish;
        let target = match target.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => t.to_string(),
            None => self.target_branch().await,
        };
        let mut opts = PublishOptions {
            title: self.expand(&p.title).await,
            description: self.expand(&p.description).await,
            target,
            reviewers: p.reviewers.clone(),
            squash: p.squash,
            remove_source_branch: p.remove_source_branch,
        };
        if opts.squash
            && let Some(s) = self.squash(&opts.target).await
        {
            let branch = self.git.current_branch().await.unwrap_or_default();
            let current = self.cached_merge_request(&branch).await.filter(|m| m.state == MergeRequestState::Open);
            if let Some(title) = s.title(current.as_ref().map(|m| m.title.as_str())) {
                opts.title = title;
            }
            opts.description = commit::paragraphs([opts.description.as_str(), s.description.as_str()]);
        }
        opts
    }

    /// The commits of the current branch that `target` does not have, summed up for a squash merge.
    async fn squash(&self, target: &str) -> Option<Squash> {
        let range = format!("{}..HEAD", self.remote_ref(target));
        let out = self.git.try_query(&["log", "--reverse", "--no-merges", "--format=%B%x00", &range]).await?;
        Squash::of(out.split('\0'), self.config.save.breaking_change)
    }

    /// Whether commits saved after asking for the review are missing in the title or description,
    /// from which the server makes the commit.
    async fn review_outdated(&self, mr: Option<&MergeRequest>) -> bool {
        let Some(mr) = mr.filter(|m| self.config.publish.squash && m.state == MergeRequestState::Open) else { return false };
        self.squash(&mr.target_branch).await.is_some_and(|s| s.is_outdated(&mr.title, &mr.description))
    }

    /// What a release tool would miss in the commit of a squash merge.
    async fn squash_warnings<F: Forge>(&self, forge: &F, draft: &MergeRequestDraft) -> Vec<String> {
        if !draft.squash {
            return Vec::new();
        }
        if self.squash(&draft.target_branch).await.is_some_and(|s| s.is_outdated(&draft.title, &draft.description)) {
            return vec![t(
                "The title and description do not show the most significant change of the saved commits (its type or a breaking change). After the commits are combined, a release tool will not see it.",
            )];
        }
        // Best effort: the settings may not be visible with this token.
        if commit::breaking_only_in_description(&draft.title, &draft.description) && matches!(forge.squash_keeps_description().await, Ok(Some(false))) {
            return vec![t(
                "The breaking change is in the description, but the server uses only the title when it combines the commits: a release tool will not see it. A maintainer can add the description to the squash commit message in the settings of the project.",
            )];
        }
        Vec::new()
    }

    /// Branch "save changes" uses when none is given: the current one, or a new one when on the
    /// default branch or a fixed version.
    pub async fn save_branch(&self) -> String {
        let default_branch = self.default_branch().await;
        match self.git.current_branch().await.filter(|b| *b != default_branch) {
            Some(b) => b,
            None => self.new_branch_name().await,
        }
    }

    /// Name for a new branch from the pattern, unique locally and on the server.
    pub async fn new_branch_name(&self) -> String {
        let vars: Vec<(String, String)> = self.vars().await.into_iter().map(|(k, v)| (k, sanitize(&v))).collect();
        let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let base = config::expand(&self.config.git.branch_pattern, &refs);
        let base: String = base.split('/').map(sanitize).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/");
        let base = if base.is_empty() { "changes".to_string() } else { base };
        if !self.branch_taken(&base).await {
            return base;
        }
        for n in 2..1000 {
            let name = format!("{base}-{n}");
            if !self.branch_taken(&name).await {
                return name;
            }
        }
        base
    }

    async fn branch_taken(&self, name: &str) -> bool {
        self.git.ref_exists(&format!("refs/heads/{name}")).await || self.git.ref_exists(&self.remote_ref(name)).await
    }

    /// Changes split into content and other files, sorted and without duplicates.
    fn split_changes(&self, changes: &[Change]) -> (Vec<FileChange>, Vec<FileChange>) {
        let mut all: Vec<FileChange> =
            changes.iter().map(|c| FileChange { path: c.path.clone(), kind: ChangeKind::of(&c.code), submodule: c.submodule }).collect();
        all.sort_by(|a, b| a.path.cmp(&b.path));
        all.dedup_by(|a, b| a.path == b.path);
        all.into_iter().partition(|c| self.scope.contains(&c.path))
    }

    /// Local commits that are not on the server.
    async fn unpushed(&self, snap: &Snapshot) -> usize {
        if snap.upstream_gone() {
            return 0;
        }
        if let Some((ahead, _)) = snap.ahead_behind {
            return ahead;
        }
        let base = self.remote_ref(&self.default_branch().await);
        if self.git.ref_exists(&base).await { self.git.count(&format!("{base}..HEAD")).await } else { 0 }
    }

    /// Current state. With `online`, merge requests are read from the server (errors become warnings).
    pub async fn status(&self, opts: StatusOptions) -> Result<Status> {
        let mut warnings = Vec::new();
        let mut https_url = None;
        if opts.fetch
            && let Err(e) = self.git.query_net(&["fetch", "--prune", self.remote()]).await
        {
            let e = self.net_error(e).await;
            https_url = e.https_url().map(str::to_string);
            warnings.push(tf!("The server could not be reached: {error}", error = e));
        }
        let snap = self.git.snapshot().await?;
        if let Some(c) = snap.changes.iter().find(|c| c.code == "??" && self.scope.is_config(&c.path)) {
            warnings.push(tf!("The workflow configuration {file} is not committed. A developer should commit it to the default branch.", file = c.path));
        }
        warnings.extend(self.workflow_warnings().await);
        let default_branch = self.default_branch().await;
        let (changed, other_changes) = self.split_changes(&snap.changes);
        let on_default = snap.branch.as_deref() == Some(default_branch.as_str());
        let upstream_gone = snap.branch.is_some() && !on_default && snap.upstream_gone();
        let unpushed = self.unpushed(&snap).await;
        let behind = match snap.ahead_behind {
            _ if !on_default => 0,
            Some((_, behind)) => behind,
            None => self.git.count(&format!("HEAD..{}", self.remote_ref(&default_branch))).await,
        };
        let on_server = snap.branch.is_some() && !on_default && snap.ahead_behind.is_some() && unpushed == 0;
        let mut st = Status {
            state: State::UpToDate,
            label: String::new(),
            hint: String::new(),
            provider: self.provider().await,
            workflow: self.workflow().await,
            next_workflow: self.next_workflow(),
            branch: snap.branch,
            default_branch,
            changed,
            other_changes,
            unpushed,
            behind,
            upstream_gone,
            can_review: false,
            merge_request: None,
            other_requests: Vec::new(),
            https_url,
            warnings,
        };
        if let Some(b) = st.branch.as_deref().filter(|b| *b != st.default_branch) {
            st.merge_request = self.cached_merge_request(b).await;
        }
        if opts.online && self.config.has_forge() {
            self.query_forge(&mut st).await;
        }
        let request = st.merge_request.as_ref().map(|m| m.state);
        st.can_review = on_server && self.config.has_forge() && request != Some(MergeRequestState::Merged);
        if st.can_review && self.review_outdated(st.merge_request.as_ref()).await {
            st.warnings.push(t("The title or description of the review no longer fits the saved changes. Ask for a review again to update them."));
        }
        st.state = state_of(&st);
        st.label = st.state.label();
        st.hint = match st.state {
            State::Modified if st.can_review && request == Some(MergeRequestState::Open) => {
                t("Your saved changes are in review. Other changes are not yet saved on the server: save them if they belong to it.")
            }
            State::Modified if st.can_review => t("Some changes are not yet saved on the server: save them, or ask for a review of the changes already saved."),
            State::UpdateAvailable if let Some(next) = &st.next_workflow => {
                tf!("You selected the workflow \"{workflow}\": get the latest version to start with it.", workflow = next.label)
            }
            state => state.hint(st.provider),
        };
        Ok(st)
    }

    async fn query_forge(&self, st: &mut Status) {
        let forge = match self.forge().await {
            Ok(f) => f,
            Err(e) => return st.warnings.push(e.to_string()),
        };
        if let Some(b) = st.branch.clone().filter(|b| *b != st.default_branch) {
            let q = MergeRequestQuery { source_branch: Some(b.clone()), ..Default::default() };
            match forge.merge_requests(&q).await {
                Ok(list) => {
                    st.merge_request = list
                        .iter()
                        .find(|m| m.state == MergeRequestState::Open)
                        .or_else(|| list.iter().find(|m| m.state == MergeRequestState::Merged))
                        .cloned();
                    self.remember_merge_request(&b, st.merge_request.as_ref()).await;
                }
                Err(e) => return st.warnings.push(e.to_string()),
            }
        }
        let stem = self.config.git.branch_pattern.split('{').next().unwrap_or_default().to_string();
        let q = MergeRequestQuery { target_branch: Some(self.target_branch().await), only_open: true, ..Default::default() };
        match forge.merge_requests(&q).await {
            Ok(list) => {
                st.other_requests =
                    list.into_iter().filter(|m| Some(m.source_branch.as_str()) != st.branch.as_deref() && m.source_branch.starts_with(&stem)).collect();
            }
            Err(e) => st.warnings.push(e.to_string()),
        }
    }

    /// A cache in the git directory: values by local branch.
    async fn read_cache<T: DeserializeOwned>(&self, file: &str) -> (PathBuf, BTreeMap<String, T>) {
        let path = self.git_dir.join(file);
        let map = self.host().read_file(&path).await.ok().flatten().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        (path, map)
    }

    /// Last merge request seen on the server for `branch`, so the state is known offline too.
    async fn cached_merge_request(&self, branch: &str) -> Option<MergeRequest> {
        self.read_cache(&self.profile.merge_request_cache()).await.1.remove(branch)
    }

    /// Remembers (`None`: forgets) the merge request of `branch`. Best effort: a failure only
    /// affects the offline display.
    async fn remember_merge_request(&self, branch: &str, mr: Option<&MergeRequest>) {
        self.remember(&self.profile.merge_request_cache(), branch, mr).await;
    }

    /// Writes a value of a cache (`None`: forgets it), without those of deleted branches.
    async fn remember<T: Clone + PartialEq + Serialize + DeserializeOwned>(&self, file: &str, branch: &str, value: Option<&T>) {
        let (path, mut map) = self.read_cache::<T>(file).await;
        let changed = match value {
            Some(v) => map.insert(branch.to_string(), v.clone()).as_ref() != Some(v),
            None => map.remove(branch).is_some(),
        };
        if !changed {
            return;
        }
        let local = self.git.try_query(&["for-each-ref", "--format=%(refname:strip=2)", "refs/heads"]).await.unwrap_or_default();
        let local: std::collections::HashSet<&str> = local.lines().map(str::trim).collect();
        map.retain(|b, _| local.contains(b.as_str()));
        if map.is_empty() {
            let _ = self.host().remove_file(&path).await;
        } else if let Ok(json) = serde_json::to_string_pretty(&map) {
            let _ = self.host().write_file(&path, json.as_bytes()).await;
        }
    }

    /// Branches on the server (for the advanced options).
    pub async fn remote_branches(&self) -> Vec<String> {
        let out = self.git.try_query(&["for-each-ref", "--format=%(refname:strip=3)", &format!("refs/remotes/{}", self.remote())]).await.unwrap_or_default();
        out.lines().map(str::trim).filter(|b| !b.is_empty() && *b != "HEAD").map(str::to_string).collect()
    }

    /// Branches and tags for "get latest version".
    pub async fn versions(&self) -> Versions {
        let default_branch = self.selected_base().await;
        let mut branches = self.remote_branches().await;
        branches.retain(|b| *b != default_branch);
        branches.insert(0, default_branch.clone());
        let tags = self.git.try_query(&["for-each-ref", "--sort=-creatordate", "--format=%(refname:strip=2)", "refs/tags"]).await.unwrap_or_default();
        Versions { default_branch, branches, tags: tags.lines().map(str::to_string).collect() }
    }

    /// Whether `name` is a commit, tag or branch; a tag git has not fetched yet is fetched.
    async fn version_exists(&self, remote: &str, name: &str) -> bool {
        let commit = format!("{name}^{{commit}}");
        if self.git.ref_exists(&commit).await {
            return true;
        }
        let tag = format!("refs/tags/{name}");
        self.git.query_net(&["fetch", remote, &format!("{tag}:{tag}")]).await.is_ok() && self.git.ref_exists(&commit).await
    }

    /// People who recently changed the files of the current branch (or the repository), most
    /// recent first: `(name, email)`.
    pub async fn committers(&self) -> Vec<(String, String)> {
        let base = format!("{}/{}", self.remote(), self.default_branch().await);
        let files = self.git.try_query(&["diff", "--name-only", &format!("{base}...HEAD")]).await.unwrap_or_default();
        let mut args = vec!["log", "-n", "300", "--format=%an%x09%ae", "--"];
        args.extend(files.lines().map(str::trim).filter(|f| !f.is_empty()).take(50));
        let out = self.git.try_query(&args).await.unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        out.lines()
            .filter_map(|l| l.split_once('\t'))
            .filter(|(_, mail)| seen.insert(mail.to_lowercase()))
            .map(|(n, m)| (n.to_string(), m.to_string()))
            .collect()
    }

    /// "Get latest version": sets local changes aside and checks out the latest version of the
    /// selected workflow's base branch (or the given branch/commit). Submodules follow to the
    /// version the project uses, or to their newest one ([`GetLatestOptions::update_submodules`]).
    pub async fn get_latest(&self, opts: &GetLatestOptions) -> Result<GetLatestReport> {
        let remote = self.selected.config.git.remote.trim().to_string();
        let on_server = |branch: &str| format!("refs/remotes/{remote}/{branch}");
        let base = self.selected_base().await;
        if let Err(e) = self.git.run_net(&["fetch", "--prune", &remote]).await {
            return Err(self.net_error(e).await);
        }
        let commit = opts.commit.as_deref().map(str::trim).filter(|c| !c.is_empty());
        let branch = match opts.branch.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            Some(b) => b.to_string(),
            None => base.clone(),
        };
        if commit.is_none() && !self.git.ref_exists(&on_server(&branch)).await {
            return Err(Error::Workflow(tf!("The branch \"{branch}\" does not exist on the server", branch = branch)));
        }
        // Before anything is set aside.
        if let Some(c) = commit
            && !self.version_exists(&remote, c).await
        {
            return Err(Error::Workflow(tf!("The version \"{version}\" does not exist on the server", version = c)));
        }
        let ts = self.host().now().compact();
        let mut backup = None;
        let snap = self.git.snapshot().await?;
        // A workflow configuration that is not committed yet stays in place, everything else is
        // set aside. A committed one follows the checked-out version (also when it was removed).
        let config_files = self.profile.repo_files();
        let mut kept_config = Vec::new();
        for c in snap.changes.iter().filter(|c| c.code == "??" && self.scope.is_config(&c.path)) {
            let path = self.root.join(&c.path);
            if let Some(bytes) = self.host().read_file(&path).await? {
                kept_config.push((path, bytes));
            }
        }
        // git does not stash submodules, see `update_submodules`.
        if snap.changes.iter().any(|c| !c.submodule && !self.scope.is_config(&c.path)) {
            let msg = format!("{} {ts} ({})", self.profile.backup_prefix.trim(), snap.branch.as_deref().unwrap_or("HEAD"));
            let excludes: Vec<String> = config_files.iter().map(|f| format!(":(top,exclude,literal){f}")).collect();
            let mut args = vec!["stash", "push", "--include-untracked", "-m", &msg, "--", ":/"];
            args.extend(excludes.iter().map(String::as_str));
            self.git.run(&args).await?;
            backup = Some(msg);
        }
        let mut saved_commits = None;
        if commit.is_none()
            && self.git.ref_exists(&format!("refs/heads/{branch}")).await
            && self.git.count(&format!("{}..refs/heads/{branch}", on_server(&branch))).await > 0
        {
            let r = format!("{}/{branch}-{ts}", self.profile.backup_refs.trim_end_matches('/'));
            self.git.run(&["update-ref", &r, &format!("refs/heads/{branch}")]).await?;
            saved_commits = Some(r);
        }
        let before = self.git.try_query(&["rev-parse", "HEAD"]).await;
        // --discard-changes: only the configuration can still differ; the checked-out version wins.
        let target = match commit {
            Some(c) => {
                self.git.run(&["switch", "--discard-changes", "--detach", c]).await?;
                c.to_string()
            }
            None => {
                self.git.run(&["switch", "--discard-changes", "--force-create", &branch, "--track", &format!("{remote}/{branch}")]).await?;
                branch
            }
        };
        for (path, bytes) in kept_config {
            if self.host().read_file(&path).await?.is_none() {
                // Not part of the checked-out version: keep the workflow configuration.
                self.host().write_file(&path, &bytes).await.map_err(|e| io_error(&path, e))?;
            }
        }
        if commit.is_none() && target == base {
            // The configuration on this branch does not have to know the workflow.
            self.remember_workflow(&target, &self.selected.id, base).await;
        }
        let warnings = self.update_submodules(before.as_deref(), opts.update_submodules).await;
        let commit = self.git.query(&["rev-parse", "--short", "HEAD"]).await?;
        Ok(GetLatestReport { target, commit, backup, saved_commits, warnings })
    }

    /// The submodules that are checked out.
    async fn submodules(&self) -> Vec<Submodule> {
        if !matches!(self.host().read_file(&self.root.join(".gitmodules")).await, Ok(Some(_))) {
            return Vec::new();
        }
        let out = self.git.query(&["submodule", "status"]).await.unwrap_or_default();
        out.lines().filter_map(Submodule::parse).collect()
    }

    /// Checks out the version of each submodule that the project uses (or the `newest`). `git
    /// switch` leaves submodules at the old version, and saving would then bring it back.
    /// `before` is the commit that was checked out before. Problems are returned as warnings: the
    /// project itself is up to date already.
    async fn update_submodules(&self, before: Option<&str>, newest: bool) -> Vec<String> {
        let mut warnings = Vec::new();
        for s in self.submodules().await.iter().filter(|s| newest || s.differs) {
            if !self.is_on_server(s, before).await {
                warnings.push(tf!("The submodule \"{path}\" has commits that are not on the server; it was left unchanged.", path = s.path));
            } else if let Err(e) = self.update_submodule(&s.path, newest).await {
                warnings.push(tf!("The submodule \"{path}\" could not be updated: {error}", path = s.path, error = e));
            }
        }
        warnings
    }

    async fn update_submodule(&self, path: &str, newest: bool) -> Result<()> {
        if !newest {
            self.git.run_net(&["submodule", "update", "--recursive", "--", path]).await?;
            return Ok(());
        }
        self.git.run_net(&["submodule", "update", "--remote", "--", path]).await?;
        // Its own submodules stay at the version it uses.
        if self.host().read_file(&self.root.join(path).join(".gitmodules")).await?.is_some() {
            self.git.run_net(&["-C", path, "submodule", "update", "--recursive"]).await?;
        }
        Ok(())
    }

    /// Whether the checked-out commit of a submodule can be left without losing it: the project
    /// uses it, or it is on a branch or tag of the server.
    async fn is_on_server(&self, s: &Submodule, before: Option<&str>) -> bool {
        if !s.differs {
            return true;
        }
        if let Some(b) = before
            && self.git.try_query(&["rev-parse", "--verify", "--quiet", &format!("{b}:{}", s.path)]).await.as_deref() == Some(s.commit.as_str())
        {
            return true;
        }
        let local = ["-C", &s.path, "rev-list", "--count", "HEAD", "--not", "--remotes", "--tags"];
        self.git.try_query(&local).await.as_deref() == Some("0")
    }

    async fn check_identity(&self) -> Result<()> {
        if !self.git.has_identity().await {
            return Err(Error::Workflow(t(
                "git does not know your name and e-mail address yet. A developer can set them with git config --global user.name / user.email.",
            )));
        }
        Ok(())
    }

    /// The new branch the user wants, `None` to use the current or a generated one. A name in use is
    /// refused here, before the commit: otherwise only the push would fail.
    async fn chosen_branch<'o>(&self, opts: &'o SaveOptions, current: Option<&str>, default_branch: &str) -> Result<Option<&'o str>> {
        let Some(name) = opts.branch.as_deref().map(str::trim).filter(|b| !b.is_empty()) else { return Ok(None) };
        if name != default_branch && Some(name) == current {
            return Ok(None);
        }
        if name == default_branch || self.branch_taken(name).await {
            return Err(Error::Workflow(tf!("The branch \"{branch}\" already exists. Choose another name.", branch = name)));
        }
        Ok(Some(name))
    }

    /// "Save changes": commits the changed content files (on a new personal branch when on the
    /// default branch) and pushes them.
    pub async fn save(&self, opts: &SaveOptions) -> Result<SaveReport> {
        self.check_requested()?;
        let snap = self.git.snapshot().await?;
        let current = snap.branch.clone();
        let default_branch = self.default_branch().await;
        let explicit = self.chosen_branch(opts, current.as_deref(), &default_branch).await?;
        if explicit.is_none()
            && snap.upstream_gone()
            && let Some(b) = current.as_deref().filter(|b| *b != default_branch)
        {
            return Err(Error::Workflow(tf!(
                "The branch \"{branch}\" was already published and removed on the server. Get the latest version first.",
                branch = b
            )));
        }
        let mut changed: Vec<String> = self.split_changes(&snap.changes).0.into_iter().map(|c| c.path).collect();
        if let Some(selected) = &opts.files {
            if let Some(bad) = selected.iter().find(|f| !changed.contains(f)) {
                return Err(Error::Workflow(tf!("\"{file}\" is not a changed file of the content", file = bad)));
            }
            changed.retain(|f| selected.contains(f));
        }
        let unpushed = self.unpushed(&snap).await;
        let provider = self.provider().await;
        // GitLab skips the pipeline with a push option, GitHub Actions and others with "[skip ci]".
        let push_option = opts.ci_skip && provider == Some(Provider::GitLab);
        let message = NewCommit {
            kind: &opts.prefix,
            summary: &opts.message,
            details: &opts.details,
            breaking: opts.breaking.then_some(opts.breaking_description.as_str()),
            style: self.config.save.breaking_change,
            skip_ci: opts.ci_skip && !push_option,
        }
        .message();
        let mut report = SaveReport {
            branch: current.clone().unwrap_or_default(),
            created_branch: false,
            commit: None,
            message: message.clone(),
            files: changed.clone(),
            pushed: false,
            nothing_to_do: false,
        };
        if changed.is_empty() && unpushed == 0 && explicit.is_none() {
            report.nothing_to_do = true;
            return Ok(report);
        }
        if !changed.is_empty() {
            if opts.message.trim().is_empty() {
                return Err(Error::Workflow(t("Describe your changes in a few words.")));
            }
            self.check_identity().await?;
        }
        if explicit.is_some() || current.is_none() || current.as_deref() == Some(default_branch.as_str()) {
            let name = match explicit {
                Some(b) => b.to_string(),
                None => self.new_branch_name().await,
            };
            self.git
                .query(&["check-ref-format", "--branch", &name])
                .await
                .map_err(|_| Error::Workflow(tf!("Invalid branch name \"{branch}\"", branch = name)))?;
            self.git.run(&["switch", "-c", &name]).await?;
            report.branch = name;
            report.created_branch = true;
        }
        self.remember_workflow(&report.branch, &self.id, default_branch).await;
        if !changed.is_empty() {
            let spec = changed.join("\0");
            self.git.run_input(&["--literal-pathspecs", "add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], &spec).await?;
            self.git.run_input(&["--literal-pathspecs", "commit", "-q", "-m", &message, "--pathspec-from-file=-", "--pathspec-file-nul"], &spec).await?;
            report.commit = self.git.try_query(&["rev-parse", "--short", "HEAD"]).await;
        }
        let mut push = vec!["push", "-u"];
        if push_option {
            push.extend(["-o", "ci.skip"]);
        }
        push.extend([self.remote(), report.branch.as_str()]);
        if let Err(e) = self.git.run_net(&push).await {
            return Err(self.net_error(e).await);
        }
        report.pushed = true;
        Ok(report)
    }

    /// The HTTPS address for an SSH one.
    fn https_for(&self, url: &str) -> Option<String> {
        let (base, project) = forge::parse_remote(url).filter(|_| forge::is_ssh(url))?;
        let configured = self.config.forge.url.trim().trim_end_matches('/');
        let base = if configured.is_empty() { base.as_str() } else { configured };
        base.starts_with("https://").then(|| format!("{base}/{project}.git"))
    }

    /// HTTPS addresses of the remote where it uses SSH; `true`: its separate address for pushing.
    async fn https_urls(&self) -> Vec<(bool, String)> {
        let remote = self.remote();
        let mut urls = Vec::new();
        if let Some(u) = self.git.try_query(&["remote", "get-url", remote]).await.and_then(|u| self.https_for(&u)) {
            urls.push((false, u));
        }
        if self.git.try_query(&["config", "--get-all", &format!("remote.{remote}.pushurl")]).await.is_some()
            && let Some(u) = self.git.try_query(&["remote", "get-url", "--push", remote]).await.and_then(|u| self.https_for(&u))
        {
            urls.push((true, u));
        }
        urls
    }

    /// The error of a command that contacted the server, as [`Error::Ssh`] when HTTPS may help.
    async fn net_error(&self, e: Error) -> Error {
        match e {
            Error::Git { command, message } if forge::is_ssh_failure(&message) => match self.https_urls().await.into_iter().next() {
                Some((_, https_url)) => Error::Ssh { command, message, https_url },
                None => Error::Git { command, message },
            },
            e => e,
        }
    }

    /// Uses HTTPS instead of SSH for the server from now on (in the git configuration of this
    /// repository) and returns the new address. Nothing is changed unless the server answers by
    /// HTTPS; git's credential helper may ask the user to sign in.
    pub async fn use_https(&self) -> Result<String> {
        let urls = self.https_urls().await;
        let Some((_, https_url)) = urls.first().cloned() else {
            return Err(Error::Workflow(t("The server is not addressed by SSH, there is nothing to change.")));
        };
        for (_, url) in &urls {
            self.git
                .query_net(&["ls-remote", url, "HEAD"])
                .await
                .map_err(|e| Error::Workflow(tf!("The server could not be reached by HTTPS either, nothing was changed: {error}", error = e)))?;
        }
        for (push, url) in &urls {
            let mut args = vec!["remote", "set-url"];
            if *push {
                args.push("--push");
            }
            args.extend([self.remote(), url]);
            self.git.run(&args).await?;
        }
        Ok(https_url)
    }

    /// Kind of server: configured, or for `auto` derived from its address; `None` for git only.
    pub async fn provider(&self) -> Option<Provider> {
        match self.config.forge.provider.trim().to_ascii_lowercase().as_str() {
            "none" | "" => None,
            "gitlab" => Some(Provider::GitLab),
            "github" => Some(Provider::GitHub),
            _ => Some(self.forge_location().await.map_or(Provider::GitLab, |(url, _)| Provider::detect(&url))),
        }
    }

    /// Web address and project path of the server.
    pub async fn forge_location(&self) -> Result<(String, String)> {
        let f = &self.config.forge;
        let (url, project) = (f.url.trim().trim_end_matches('/'), f.project.trim().trim_matches('/'));
        if !url.is_empty() && !project.is_empty() {
            return Ok((url.to_string(), project.to_string()));
        }
        let remote_url = self.git.query(&["remote", "get-url", self.remote()]).await?;
        let (u, p) = forge::parse_remote(&remote_url).ok_or_else(|| {
            Error::Config(tf!("The server address cannot be derived from the remote URL \"{url}\"; set forge.url and forge.project.", url = remote_url))
        })?;
        Ok((if url.is_empty() { u } else { url.to_string() }, if project.is_empty() { p } else { project.to_string() }))
    }

    async fn token(&self, url: &str) -> Result<Option<String>> {
        Ok(secret::resolve(&TokenRef::parse(&self.config.forge.token)?, &self.git, url, &self.profile).await)
    }

    /// Whether an access token is available.
    pub async fn has_token(&self) -> bool {
        match self.forge_location().await {
            Ok((url, _)) => self.token(&url).await.ok().flatten().is_some(),
            Err(_) => false,
        }
    }

    /// Stores the access token with git's credential helper and returns its user.
    pub async fn sign_in(&self, token: &str) -> Result<User> {
        let (url, _) = self.forge_location().await?;
        let p = &self.profile;
        secret::store_as(&self.git, &url, &p.credential_user, token, &p.token_env).await?;
        match self.forge().await?.current_user().await {
            Ok(user) => Ok(user),
            Err(e) => {
                // A token the server does not accept is of no use.
                let _ = secret::forget_as(&self.git, &url, &self.profile.credential_user).await;
                Err(e)
            }
        }
    }

    /// Removes the stored access token.
    pub async fn sign_out(&self) -> Result<()> {
        let (url, _) = self.forge_location().await?;
        secret::forget_as(&self.git, &url, &self.profile.credential_user).await
    }

    /// Server client according to the configuration.
    pub async fn forge(&self) -> Result<ForgeClient<'_, H>> {
        if !self.config.has_forge() {
            return Err(Error::Workflow(t("No server is configured for merge or pull requests (forge.provider = \"none\").")));
        }
        let (url, project) = self.forge_location().await?;
        let Some(token) = self.token(&url).await? else {
            return Err(Error::Forge(tf!(
                "No access token for {server}. Sign in to the server first or set the environment variable {env}.",
                server = url,
                env = self.profile.token_env
            )));
        };
        Ok(match self.provider().await {
            Some(Provider::GitHub) => ForgeClient::GitHub(GitHub::new(self.host(), &url, &project, Some(token))),
            _ => ForgeClient::GitLab(GitLab::new(self.host(), &url, &project, Some(token))),
        })
    }

    /// Reviewer candidates: project members, recent committers of the changed files first.
    pub async fn reviewer_candidates<F: Forge>(&self, forge: &F) -> Result<Vec<User>> {
        let mut members = forge.members().await?;
        if self.config.publish.offer_committers {
            let committers: Vec<String> = self.committers().await.into_iter().map(|(n, _)| n.to_lowercase()).collect();
            let rank = |u: &User| committers.iter().position(|c| *c == u.name.to_lowercase() || *c == u.username.to_lowercase()).unwrap_or(usize::MAX);
            members.sort_by_key(|u| rank(u));
        }
        Ok(members)
    }

    /// "Ask for review": creates or updates the merge request of the current branch.
    pub async fn publish<F: Forge>(&self, forge: &F, opts: &PublishOptions) -> Result<PublishReport> {
        self.check_requested()?;
        let default_branch = self.default_branch().await;
        let snap = self.git.snapshot().await?;
        let Some(branch) = snap.branch.clone().filter(|b| *b != default_branch) else {
            return Err(Error::Workflow(t("Save your changes first: a review needs your own branch.")));
        };
        if snap.ahead_behind.is_none() || self.unpushed(&snap).await > 0 {
            return Err(Error::Workflow(t("Not all changes are saved on the server yet: save the changes first.")));
        }
        if opts.title.trim().is_empty() {
            return Err(Error::Workflow(t("The title must not be empty.")));
        }
        let target = if opts.target.trim().is_empty() { self.target_branch().await } else { opts.target.trim().to_string() };
        let people: Vec<String> = opts.reviewers.iter().map(|r| r.trim().trim_start_matches('@').to_string()).filter(|r| !r.is_empty()).collect();
        let assign_as = self.config.publish.assign_as;
        let draft = MergeRequestDraft {
            source_branch: branch.clone(),
            target_branch: target,
            title: opts.title.trim().to_string(),
            description: opts.description.clone(),
            reviewers: if assign_as.reviewers() { people.clone() } else { Vec::new() },
            assignees: if assign_as.assignees() { people } else { Vec::new() },
            squash: opts.squash,
            remove_source_branch: opts.remove_source_branch,
        };
        let q = MergeRequestQuery { source_branch: Some(branch.clone()), only_open: true, ..Default::default() };
        let (merge_request, created) = match forge.merge_requests(&q).await?.into_iter().next() {
            Some(mr) => (forge.update_merge_request(mr.iid, &draft).await?, false),
            None => (forge.create_merge_request(&draft).await?, true),
        };
        self.remember_merge_request(&branch, Some(&merge_request)).await;
        let reference = self.provider().await.unwrap_or(Provider::GitLab).reference(merge_request.iid);
        let warnings = self.squash_warnings(forge, &draft).await;
        Ok(PublishReport { merge_request, reference, created, warnings })
    }

    /// Facts about the working copy for the front ends.
    pub async fn info(&self) -> RepoInfo {
        let mut warnings = Vec::new();
        let provider = self.provider().await;
        let location = if self.config.has_forge() {
            match self.forge_location().await {
                Ok(l) => Some(l),
                Err(e) => {
                    warnings.push(e.to_string());
                    None
                }
            }
        } else {
            None
        };
        let has_token = match &location {
            Some((url, _)) => self.token(url).await.ok().flatten().is_some(),
            None => false,
        };
        let has_identity = self.git.has_identity().await;
        if !has_identity {
            warnings.push(t("git does not know your name and e-mail address yet: saving changes is not possible."));
        }
        RepoInfo {
            root: self.root.clone(),
            name: self.repo_name(),
            configured: self.configured(),
            config_files: self.settings.files.clone(),
            provider,
            token_page: provider.zip(location.as_ref()).map(|(p, (url, _))| p.token_page(url)),
            server_url: location.as_ref().map(|(u, _)| u.clone()),
            project: location.map(|(_, p)| p),
            has_token,
            workflow: self.workflow().await,
            workflows: self.workflows().await,
            default_branch: self.default_branch().await,
            user_name: self.user_name().await,
            has_identity,
            content_paths: self.config.content.paths.clone(),
            content_exclude: self.config.content.exclude.clone(),
            submodules: self.submodules().await.into_iter().map(|s| s.path).collect(),
            warnings,
        }
    }
}

/// A checked-out submodule, a line of `git submodule status`.
struct Submodule {
    path: String,
    /// The commit that is checked out.
    commit: String,
    /// It is not the one the project uses.
    differs: bool,
}

impl Submodule {
    /// `None` for submodules that are not checked out (`-`) or in a merge conflict (`U`).
    fn parse(line: &str) -> Option<Self> {
        let differs = match line.chars().next()? {
            ' ' => false,
            '+' => true,
            _ => return None,
        };
        let (commit, path) = line.get(1..)?.split_once(' ')?;
        // `path (description)`
        let path = path.strip_suffix(')').and_then(|p| p.rsplit_once(" (")).map_or(path, |(p, _)| p);
        Some(Self { path: path.to_string(), commit: commit.to_string(), differs })
    }
}

fn state_of(st: &Status) -> State {
    if !st.changed.is_empty() || st.unpushed > 0 {
        return State::Modified;
    }
    let Some(branch) = st.branch.as_deref() else { return State::Detached };
    if branch == st.default_branch {
        return if st.behind > 0 || st.next_workflow.is_some() { State::UpdateAvailable } else { State::UpToDate };
    }
    // A deleted server branch beats a remembered open merge request (merged in the meantime).
    if st.upstream_gone {
        return State::Published;
    }
    match st.merge_request.as_ref().map(|m| m.state) {
        Some(MergeRequestState::Open) => State::InReview,
        Some(MergeRequestState::Merged) => State::Published,
        _ => State::Saved,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_branch_components() {
        assert_eq!(sanitize("Anna Müller"), "anna.mueller");
        assert_eq!(sanitize(" Groß/Straße? "), "gross-strasse");
        assert_eq!(sanitize("a..b--c"), "a.b-c");
    }

    #[test]
    fn folder_to_trust() {
        let message = |folder: &str| {
            format!(
                "fatal: detected dubious ownership in repository at 'x'\nTo add an exception for this directory, call:\n\n\tgit config --global --add safe.directory {folder}"
            )
        };
        assert_eq!(untrusted_folder(&message("C:/Projects/App")).as_deref(), Some("C:/Projects/App"));
        assert_eq!(untrusted_folder(&message("'/srv/it'\\''s a repo'")).as_deref(), Some("/srv/it's a repo"));
        assert_eq!(untrusted_folder("fatal: see safe.directory"), None);
        let network = Error::Untrusted(untrusted_folder(&message("'%(prefix)///server/share/app'")).unwrap());
        assert!(network.to_string().ends_with("safe.directory \"%(prefix)///server/share/app\""), "{network}");
        assert_eq!(network.untrusted_folder(), Some("//server/share/app"));
    }

    #[test]
    fn change_kinds() {
        let kinds: Vec<ChangeKind> = ["??", ".M", "M.", "A.", ".D", "R.", "UU", "AA"].iter().map(|c| ChangeKind::of(c)).collect();
        use ChangeKind::{Added, Conflict, Deleted, Modified, Renamed};
        assert_eq!(kinds, [Added, Modified, Modified, Added, Deleted, Renamed, Conflict, Conflict]);
    }

    #[test]
    fn detects_only_configured_working_copies() {
        use crate::testing::FakeHost;
        let mut susi = Profile::rudi();
        susi.fallback_config_files = vec![".susi/workflow.toml".into()];
        let detect = |host: FakeHost, p: &Profile| pollster::block_on(WorkingCopy::detect_configured(host, Path::new("/w/docs"), p));
        // No working copy, or one without configuration: no git needed (the fake host has none).
        assert!(matches!(detect(FakeHost::default(), &susi), Ok(None)));
        let host = FakeHost::default();
        host.put("/w/.git/HEAD", "ref: refs/heads/main");
        host.put("/w/.rudi/workflow.toml", "");
        host.put("/w/.config/other.toml", "");
        assert!(matches!(detect(host, &susi), Ok(None)));
        // Configured: git is needed now.
        let host = FakeHost::default();
        host.put("/w/.git/HEAD", "ref: refs/heads/main");
        host.put("/w/.susi/workflow.toml", "");
        assert!(matches!(detect(host, &susi), Err(Error::GitNotFound)));
        let host = FakeHost::default();
        host.put("/w/.git/HEAD", "ref: refs/heads/main");
        host.put("/w/.config/rudi.toml", "");
        assert!(matches!(detect(host, &susi), Err(Error::GitNotFound)));
        let host = FakeHost::default();
        host.put("/w/.git/susi/workflow.local.toml", "");
        susi.git_dir_name = "susi".into();
        susi.local_file = "workflow.local.toml".into();
        assert!(matches!(detect(host, &susi), Err(Error::GitNotFound)));
    }

    #[test]
    fn messages_are_translated() {
        crate::i18n::set_translator(|text| match text {
            "Fixed version" => Some("Feste Version".into()),
            "Invalid branch name \"{branch}\"" => Some("Ungültiger Branch-Name „{branch}“".into()),
            _ => None,
        });
        let label = State::Detached.label();
        let message = tf!("Invalid branch name \"{branch}\"", branch = "a b");
        crate::i18n::clear_translator();
        assert_eq!(label, "Feste Version");
        assert_eq!(message, "Ungültiger Branch-Name „a b“");
        assert_eq!(State::UpToDate.label(), "Up to date");
    }

    #[test]
    fn state_labels_name_the_servers_term() {
        assert!(State::InReview.hint(Some(Provider::GitHub)).contains("pull request"));
        assert!(State::InReview.hint(None).contains("merge request"));
    }
}
