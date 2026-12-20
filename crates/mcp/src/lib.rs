//! MCP interface (Model Context Protocol) to the Rudi workflow.
//!
//! Start via `rudi-cli mcp [--repo <folder>]`; the server speaks MCP over stdio. The tools call the
//! same JSON API as the GUI ([`rudi_git::api`]). Signing in is deliberately not offered: access
//! tokens must not pass through an AI agent (`rudi-cli login` or the GUI store them).

use std::path::PathBuf;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use rudi_git::api::ErrorInfo;
use rudi_git::{Profile, api};
use rudi_git_native::{NativeHost, block_on};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

const INSTRUCTIONS: &str = "Rudi (Repository Updates Done Intuitively) saves changes of a git working copy for people \
who do not use git themselves. Typical workflow: status -> get_latest (only when the state is update_available or \
published, it sets local changes aside!) -> edit files -> status (lists the changed content files) -> \
save_changes (commit + push to a personal branch) -> reviewer_candidates -> request_review (GitLab merge request or \
GitHub pull request). Only files of the content scope (.config/rudi.toml, [content]) are saved; other changed \
files stay local. The user signs in to the server outside of MCP (rudi-cli login or the Rudi app).";

/// Runs the MCP server on stdin/stdout until the client disconnects. `repo` is the default folder
/// of the tools.
pub async fn serve_stdio(repo: Option<PathBuf>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let service = RudiServer::new(repo).serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}

#[derive(Clone)]
pub struct RudiServer {
    repo: Option<PathBuf>,
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct DirInput {
    /// Folder inside the git working copy (default: the folder Rudi was started for).
    pub dir: Option<String>,
    /// Id of another workflow for this call, see workflows (default: the selected one; "standard": the standard workflow).
    pub workflow: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SelectWorkflowInput {
    /// Folder inside the git working copy (default: the folder Rudi was started for).
    pub dir: Option<String>,
    /// Id of the workflow, see workflows (default: the standard workflow).
    pub id: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct StatusInput {
    /// Folder inside the git working copy (default: the folder Rudi was started for).
    pub dir: Option<String>,
    /// Id of another workflow for this call, see workflows (default: the selected one; "standard": the standard workflow).
    pub workflow: Option<String>,
    /// Ask the server: git fetch and the state of the merge/pull request (default false).
    pub online: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct GetLatestInput {
    /// Folder inside the git working copy (default: the folder Rudi was started for).
    pub dir: Option<String>,
    /// Id of another workflow for this call, see workflows (default: the selected one; "standard": the standard workflow).
    pub workflow: Option<String>,
    /// Branch to check out (default: the default branch).
    pub branch: Option<String>,
    /// Commit or tag to check out read-only (overrides branch).
    pub commit: Option<String>,
    /// Newest version of the git submodules instead of the one the project uses (default: false); they are changes to save then. Only when the user asks for it.
    pub update_submodules: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SaveInput {
    /// Folder inside the git working copy (default: the folder Rudi was started for).
    pub dir: Option<String>,
    /// Id of another workflow for this call, see workflows (default: the selected one; "standard": the standard workflow).
    pub workflow: Option<String>,
    /// Summary of the changes in one line, without the kind: present tense, not capitalized, no period at the end (default: from the configuration).
    pub message: Option<String>,
    /// Further details (what and why), the body of the commit message; only when the summary does not say enough.
    pub details: Option<String>,
    /// The changes break something for others, so the next version is a major one (default: false). Only when the user confirmed it.
    pub breaking: Option<bool>,
    /// What breaks and what to do about it (default: the summary). A text marks the changes as breaking.
    pub breaking_description: Option<String>,
    /// Kind of change: feat (new content), fix (corrections), docs, chore or "" (default: from the configuration).
    pub kind: Option<String>,
    /// Skip the CI pipeline (default: from the configuration).
    pub ci_skip: Option<bool>,
    /// Name of a new branch, if the user wants a certain one (default: the current personal branch, or a generated name).
    pub branch: Option<String>,
    /// Only these changed files (paths as listed by status in `changed`; default: all).
    pub files: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ReviewInput {
    /// Folder inside the git working copy (default: the folder Rudi was started for).
    pub dir: Option<String>,
    /// Id of another workflow for this call, see workflows (default: the selected one; "standard": the standard workflow).
    pub workflow: Option<String>,
    /// Title of the merge/pull request (default: from the configuration; with publish.squash made from the commits, then better leave it out).
    pub title: Option<String>,
    /// Description (default: from the configuration; with publish.squash also made from the commits, then better leave it out).
    pub description: Option<String>,
    /// Target branch (default: the default branch).
    pub target: Option<String>,
    /// Usernames of the reviewers (see reviewer_candidates; default: from the configuration).
    pub reviewers: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CloneInput {
    /// Address of the repository (https://… or git@…).
    pub url: String,
    /// New folder for the working copy (absolute path; its parent folder must exist).
    pub target: String,
}

impl RudiServer {
    pub fn new(repo: Option<PathBuf>) -> Self {
        Self { repo, tool_router: Self::tool_router() }
    }

    fn dir(&self, dir: Option<String>) -> String {
        dir.filter(|d| !d.trim().is_empty())
            .or_else(|| self.repo.as_ref().map(|r| r.display().to_string()))
            .or_else(|| std::env::current_dir().ok().map(|d| d.display().to_string()))
            .unwrap_or_else(|| ".".into())
    }

    /// Runs an API method on a worker thread (git and HTTP block).
    async fn call(&self, method: &'static str, params: Value) -> Result<String, String> {
        let reply = tokio::task::spawn_blocking(move || block_on(api::call(NativeHost::new(false), &Profile::rudi(), method, params)))
            .await
            .map_err(|e| e.to_string())?;
        let log = reply.log.iter().map(|l| format!("$ {l}")).collect::<Vec<_>>().join("\n");
        match (reply.result, reply.error) {
            // Trusting a folder is the user's decision, an agent must not make it.
            (_, Some(ErrorInfo { kind, folder: Some(folder), .. })) => Err(format!(
                "git does not trust the folder {folder}, it belongs to another user [{kind}]. Do not change this yourself: ask the user to open the folder in the Rudi app or to run `rudi-cli trust` there, if they trust it."
            )),
            (_, Some(ErrorInfo { message, https_url: Some(url), .. })) => Err(format!(
                "{message}\n\nThe SSH connection failed. Do not change the address yourself: ask the user whether to use {url} instead; they can switch in the Rudi app or with `rudi-cli use-https`."
            )),
            (_, Some(e)) if log.is_empty() => Err(format!("{} [{}]", e.message, e.kind)),
            (_, Some(e)) => Err(format!("{} [{}]\n\ngit commands run:\n{log}", e.message, e.kind)),
            (result, None) => serde_json::to_string_pretty(&json!({ "result": result, "git_commands": reply.log })).map_err(|e| e.to_string()),
        }
    }
}

#[tool_router]
impl RudiServer {
    #[tool(
        description = "Facts about the working copy: server (GitLab/GitHub), project, default branch, whether an access token is stored, the content scope."
    )]
    async fn repo_info(&self, Parameters(i): Parameters<DirInput>) -> Result<String, String> {
        self.call("repo_info", json!({ "dir": self.dir(i.dir), "workflow": i.workflow })).await
    }

    #[tool(
        description = "State of the working copy (up_to_date, update_available, modified, saved, in_review, published, detached) with a hint what to do next, the changed content files, other changed files (not saved), the merge/pull request. can_review tells whether request_review is possible; changed files do not prevent it."
    )]
    async fn status(&self, Parameters(i): Parameters<StatusInput>) -> Result<String, String> {
        self.call("status", json!({ "dir": self.dir(i.dir), "workflow": i.workflow, "online": i.online.unwrap_or(false) })).await
    }

    #[tool(
        description = "Get the latest version from the server and check out the default branch. Local changes that are not saved on the server are SET ASIDE (git stash); only use it when the state is update_available, published or detached, or the user asks for it."
    )]
    async fn get_latest(&self, Parameters(i): Parameters<GetLatestInput>) -> Result<String, String> {
        let update_submodules = i.update_submodules.unwrap_or(false);
        let params = json!({ "dir": self.dir(i.dir), "workflow": i.workflow, "branch": i.branch, "commit": i.commit, "update_submodules": update_submodules });
        self.call("get_latest", params).await
    }

    #[tool(
        description = "The workflows of the repository (e.g. for a release phase): id (null: the standard workflow), label, description, and which one is selected."
    )]
    async fn workflows(&self, Parameters(i): Parameters<DirInput>) -> Result<String, String> {
        self.call("workflows", json!({ "dir": self.dir(i.dir), "workflow": i.workflow })).await
    }

    #[tool(
        description = "Select a workflow for this working copy; only when the user asks for it. Files and branch stay as they are, get_latest then switches to the base branch of the workflow. Changes on the current branch keep their workflow."
    )]
    async fn select_workflow(&self, Parameters(i): Parameters<SelectWorkflowInput>) -> Result<String, String> {
        self.call("select_workflow", json!({ "dir": self.dir(i.dir), "id": i.id })).await
    }

    #[tool(description = "Save the changed content files on the server: commit and push to the user's personal branch (created when needed).")]
    async fn save_changes(&self, Parameters(i): Parameters<SaveInput>) -> Result<String, String> {
        let p = json!({
            "dir": self.dir(i.dir), "workflow": i.workflow, "message": i.message, "details": i.details, "kind": i.kind,
            "breaking": i.breaking.unwrap_or(false), "breaking_description": i.breaking_description,
            "ci_skip": i.ci_skip, "branch": i.branch, "files": i.files,
        });
        self.call("save", p).await
    }

    #[tool(description = "People who can review the changes (project members; recent authors of the changed files first).")]
    async fn reviewer_candidates(&self, Parameters(i): Parameters<DirInput>) -> Result<String, String> {
        self.call("reviewers", json!({ "dir": self.dir(i.dir), "workflow": i.workflow })).await
    }

    #[tool(
        description = "Ask for a review: create or update the merge request (GitLab) or pull request (GitHub) of the saved changes. Changed files that are not saved stay local and are not part of it."
    )]
    async fn request_review(&self, Parameters(i): Parameters<ReviewInput>) -> Result<String, String> {
        let p = json!({ "dir": self.dir(i.dir), "workflow": i.workflow, "title": i.title, "description": i.description, "target": i.target, "reviewers": i.reviewers });
        self.call("publish", p).await
    }

    #[tool(description = "The effective workflow configuration (TOML) and the files it comes from.")]
    async fn config(&self, Parameters(i): Parameters<DirInput>) -> Result<String, String> {
        self.call("config", json!({ "dir": self.dir(i.dir), "workflow": i.workflow })).await
    }

    #[tool(description = "Create the configuration template .config/rudi.toml in the working copy (for developers; commit it afterwards).")]
    async fn init_config(&self, Parameters(i): Parameters<DirInput>) -> Result<String, String> {
        self.call("init", json!({ "dir": self.dir(i.dir), "workflow": i.workflow })).await
    }

    #[tool(description = "Clone a repository into a new folder.")]
    async fn clone_repository(&self, Parameters(i): Parameters<CloneInput>) -> Result<String, String> {
        self.call("clone", json!({ "url": i.url, "target": i.target })).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for RudiServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("rudi", env!("CARGO_PKG_VERSION")).with_title("Rudi – Repository Updates Done Intuitively"))
            .with_instructions(INSTRUCTIONS)
    }
}
