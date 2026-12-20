//! `rudi-cli`: the Rudi workflow on the command line, and the MCP server (`rudi-cli mcp`).

use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use rudi_git::api::{self, Outcome};
use rudi_git::{ChangeKind, FileChange, Profile, Status, WorkflowItem};
use rudi_git_native::{NativeHost, block_on};
use serde::Serialize;

/// `println!` that ends the program quietly when the reader of the output is gone
/// (`rudi-cli config | head -3`), where the one of std panics.
macro_rules! println {
    () => {
        $crate::out(format_args!("\n"))
    };
    ($($arg:tt)*) => {
        $crate::out(format_args!("{}\n", format_args!($($arg)*)))
    };
}

/// Writes to stdout. A closed output ends the program successfully (nobody reads the rest);
/// another write error ends it with a message.
fn out(args: std::fmt::Arguments) {
    use std::io::Write;
    if let Err(e) = std::io::stdout().lock().write_fmt(args) {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        eprintln!("rudi-cli: output: {e}");
        std::process::exit(1);
    }
}

#[derive(Parser)]
#[command(name = "rudi-cli", version, about = "Rudi – Repository Updates Done Intuitively", long_about = LONG_ABOUT)]
struct Cli {
    /// Folder inside the git working copy (default: the current folder).
    #[arg(long, short = 'C', global = true, env = "RUDI_REPO", value_name = "FOLDER")]
    repo: Option<PathBuf>,
    /// Use another workflow than the selected one for this call ("standard": the standard workflow).
    #[arg(long, global = true, value_name = "ID")]
    workflow: Option<String>,
    /// Print the answers as JSON (the API of the GUI).
    #[arg(long, global = true)]
    json: bool,
    /// Show the git commands that were run.
    #[arg(long, short, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

const LONG_ABOUT: &str = "Rudi – Repository Updates Done Intuitively

Saves changes in a git repository without git knowledge:
  rudi-cli status     what is the state, what to do next?
  rudi-cli get        get the latest version from the server
  rudi-cli save       save the changes on the server (in your own branch)
  rudi-cli review     ask for a review (GitLab merge request, GitHub pull request)

A developer can describe the repository in .config/rudi.toml (rudi-cli init).";

#[derive(Subcommand)]
enum Command {
    /// Show the state and what to do next (default).
    Status {
        /// Ask the server for the latest state (git fetch, merge/pull request).
        #[arg(long)]
        online: bool,
    },
    /// List the workflows, or select one (its id, or "standard").
    #[command(name = "workflow", alias = "workflows")]
    SelectWorkflow {
        /// The workflow for this working copy from now on.
        id: Option<String>,
    },
    /// Get the latest version from the server; local changes are set aside.
    #[command(alias = "fetch")]
    Get {
        /// Branch to check out (default: the default branch).
        #[arg(long)]
        branch: Option<String>,
        /// Commit or tag to check out read-only.
        #[arg(long)]
        commit: Option<String>,
        /// Newest version of the submodules instead of the one the project uses.
        #[arg(long)]
        update_submodules: bool,
    },
    /// Save the changed files on the server, in your own branch.
    Save {
        /// Summary of the changes: present tense, not capitalized, no period at the end.
        #[arg(long, short)]
        message: Option<String>,
        /// Further details (the body of the commit message).
        #[arg(long, short, value_name = "TEXT")]
        details: Option<String>,
        /// Kind of change: feat, fix, docs, chore or "" (none).
        #[arg(long)]
        kind: Option<String>,
        /// The changes break something for others: the next version is a major one.
        #[arg(long)]
        breaking: bool,
        /// What breaks (default: the summary); implies --breaking.
        #[arg(long, value_name = "TEXT")]
        breaking_description: Option<String>,
        /// Skip the CI pipeline (--ci-skip=false to run it).
        #[arg(long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL")]
        ci_skip: Option<bool>,
        /// Name of a new branch.
        #[arg(long)]
        branch: Option<String>,
        /// Only these changed files (default: all changed files of the content).
        files: Vec<String>,
    },
    /// Ask for a review: create or update the merge request / pull request.
    #[command(alias = "publish")]
    Review {
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        description: Option<String>,
        /// Target branch.
        #[arg(long)]
        target: Option<String>,
        /// Reviewer (username; GitHub teams: org/team); repeat for several.
        #[arg(long = "reviewer", value_name = "USER")]
        reviewers: Vec<String>,
    },
    /// List the people who can review the changes.
    Reviewers,
    /// Get a repository from the server for the first time (git clone).
    Clone {
        /// Address of the repository (https://… or git@…).
        url: String,
        /// New folder for the working copy.
        target: PathBuf,
    },
    /// Trust a working copy that belongs to another user (git: safe.directory).
    ///
    /// Only do this when you know where the folder comes from: hooks and settings of a trusted
    /// repository can start programs on your computer.
    Trust,
    /// Contact the server by HTTPS instead of SSH from now on (git remote set-url), if that works.
    UseHttps,
    /// Sign in to the server: store an access token (read from stdin, or asked for).
    Login,
    /// Remove the stored access token.
    Logout,
    /// Show the repository, the server and the effective configuration.
    Config,
    /// Create the configuration template .config/rudi.toml (for developers).
    Init,
    /// Run the MCP server on stdin/stdout (for AI agents).
    Mcp,
    /// Call a method of the JSON API directly, e.g. `rudi-cli call status '{"online": true}'`.
    Call {
        method: String,
        /// Parameters as JSON; `dir` defaults to --repo.
        params: Option<String>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rudi-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

impl Cli {
    fn dir(&self) -> String {
        self.repo.clone().or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| PathBuf::from(".")).display().to_string()
    }

    /// Parameters of the methods that only need the working copy.
    fn at(&self, dir: &str) -> api::DirParams {
        api::DirParams { dir: dir.to_string(), workflow: self.workflow.clone() }
    }

    /// Prints the result (or JSON) and the git commands; an error becomes the message for `main`.
    fn finish<T: Serialize>(&self, o: Outcome<T>, print: impl FnOnce(&T)) -> Result<(), String> {
        if self.json {
            let reply = api::Reply::from(o);
            println!("{}", serde_json::to_string_pretty(&reply).unwrap_or_default());
            return reply.error.map_or(Ok(()), |e| Err(e.message));
        }
        if self.verbose {
            for line in &o.log {
                eprintln!("  $ {line}");
            }
        }
        let value = o.result.map_err(message)?;
        print(&value);
        Ok(())
    }
}

fn https_hint(url: &str) -> String {
    format!("The SSH connection failed. To use {url} instead: rudi-cli use-https")
}

/// The message of an error, with the command that helps.
fn message(e: rudi_git::Error) -> String {
    match (e.untrusted_folder(), e.https_url()) {
        (Some(_), _) => format!("{e}\nor with: rudi-cli trust"),
        (_, Some(url)) => format!("{e}\n{}", https_hint(url)),
        _ => e.to_string(),
    }
}

/// Rudi's file names, environment variables and defaults.
static PROFILE: std::sync::LazyLock<Profile> = std::sync::LazyLock::new(Profile::rudi);

fn host() -> NativeHost {
    // Git Credential Manager may show its sign-in window for fetch and push.
    NativeHost::new(true)
}

fn run(cli: &Cli) -> Result<(), String> {
    let dir = cli.dir();
    let workflow = cli.workflow.clone();
    let command = cli.command.as_ref().unwrap_or(&Command::Status { online: false });
    match command {
        Command::Status { online } => cli.finish(block_on(api::status(host(), &PROFILE, api::StatusParams { dir, workflow, online: *online })), print_status),
        Command::SelectWorkflow { id: None } => cli.finish(block_on(api::workflows(host(), &PROFILE, cli.at(&dir))), |items| print_workflows(items)),
        Command::SelectWorkflow { id: Some(id) } => {
            let p = api::SelectWorkflowParams { dir: dir.clone(), id: Some(id.clone()) };
            cli.finish(block_on(api::select_workflow(host(), &PROFILE, p)), |()| println!("Selected workflow: {id}"))?;
            if cli.json { Ok(()) } else { cli.finish(block_on(api::status(host(), &PROFILE, api::StatusParams { dir, ..Default::default() })), print_status) }
        }
        Command::Get { branch, commit, update_submodules } => {
            let p = api::GetLatestParams { dir, workflow, branch: branch.clone(), commit: commit.clone(), update_submodules: *update_submodules };
            cli.finish(block_on(api::get_latest(host(), &PROFILE, p)), |r| {
                if let Some(b) = &r.backup {
                    println!("Local changes were set aside: {b} (git stash list)");
                }
                if let Some(b) = &r.saved_commits {
                    println!("Local commits were kept in {b}");
                }
                println!("Latest version: {} ({})", r.target, r.commit);
                for w in &r.warnings {
                    eprintln!("Warning: {w}");
                }
            })
        }
        Command::Save { message, details, kind, breaking, breaking_description, ci_skip, branch, files } => {
            let p = api::SaveParams {
                dir,
                workflow,
                message: message.clone(),
                details: details.clone(),
                kind: kind.clone(),
                breaking: *breaking,
                breaking_description: breaking_description.clone(),
                ci_skip: *ci_skip,
                branch: branch.clone(),
                files: (!files.is_empty()).then(|| files.iter().map(|f| f.replace('\\', "/")).collect()),
            };
            cli.finish(block_on(api::save(host(), &PROFILE, p)), |r| {
                if r.nothing_to_do {
                    println!("No changes to save.");
                    return;
                }
                if r.created_branch {
                    println!("New branch: {}", r.branch);
                }
                for f in &r.files {
                    println!("  {f}");
                }
                println!("Changes saved on the server ({}): {}", r.branch, r.message.lines().next().unwrap_or_default());
            })
        }
        Command::Review { title, description, target, reviewers } => {
            let p = api::PublishParams {
                dir,
                workflow,
                title: title.clone(),
                description: description.clone(),
                target: target.clone(),
                reviewers: (!reviewers.is_empty()).then(|| reviewers.clone()),
            };
            cli.finish(block_on(api::publish(host(), &PROFILE, p)), |r| {
                let what = if r.created { "created" } else { "updated" };
                println!("Review request {what}: {} {} ({})", r.reference, r.merge_request.title, r.merge_request.url);
                for w in &r.warnings {
                    eprintln!("Warning: {w}");
                }
            })
        }
        Command::Reviewers => cli.finish(block_on(api::reviewers(host(), &PROFILE, cli.at(&dir))), |users| {
            for u in users {
                println!("{}", u.label());
            }
        }),
        Command::Clone { url, target } => {
            let target = std::path::absolute(target).unwrap_or_else(|_| target.clone());
            let p = api::CloneParams { url: url.clone(), target: target.display().to_string() };
            cli.finish(block_on(api::clone(host(), &PROFILE, p)), |path| println!("Repository cloned: {}", path.display()))
        }
        Command::Trust => cli.finish(block_on(api::trust(host(), &PROFILE, cli.at(&dir))), |folder| println!("git trusts the working copy {folder}")),
        Command::UseHttps => cli.finish(block_on(api::use_https(host(), &PROFILE, cli.at(&dir))), |url| println!("New address of the server: {url}")),
        Command::Login => login(cli, dir),
        Command::Logout => cli.finish(block_on(api::logout(host(), &PROFILE, cli.at(&dir))), |()| println!("The stored access token was removed.")),
        Command::Config => config(cli, dir),
        Command::Init => cli.finish(block_on(api::init(host(), &PROFILE, cli.at(&dir))), |path| {
            println!("Created: {}", path.display());
            println!("Adapt it and commit it to the default branch.");
        }),
        Command::Mcp => mcp(cli),
        Command::Call { method, params } => {
            let mut p: serde_json::Value = serde_json::from_str(params.as_deref().unwrap_or("{}")).map_err(|e| format!("Invalid JSON: {e}"))?;
            if let Some(obj) = p.as_object_mut()
                && !obj.contains_key("dir")
            {
                obj.insert("dir".into(), dir.into());
            }
            let reply = block_on(api::call(host(), &PROFILE, method, p));
            println!("{}", serde_json::to_string_pretty(&reply).unwrap_or_default());
            reply.error.map_or(Ok(()), |e| Err(e.message))
        }
    }
}

fn kind_mark(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "new",
        ChangeKind::Modified => "changed",
        ChangeKind::Deleted => "deleted",
        ChangeKind::Renamed => "renamed",
        ChangeKind::Conflict => "CONFLICT",
    }
}

fn print_files(title: &str, files: &[FileChange]) {
    if files.is_empty() {
        return;
    }
    println!("{title}");
    for f in files {
        println!("  {:<9} {}", kind_mark(f.kind), f.path);
    }
}

fn print_workflows(items: &[WorkflowItem]) {
    for w in items {
        let description = if w.description.is_empty() { String::new() } else { format!(" - {}", w.description) };
        println!("{} {:<16} {}{description}", if w.selected { "*" } else { " " }, w.id.as_deref().unwrap_or("standard"), w.label);
    }
}

fn print_status(s: &Status) {
    println!("State:  {}", s.label);
    println!("        {}", s.hint);
    println!("Branch: {} (default branch: {})", s.branch.as_deref().unwrap_or("-"), s.default_branch);
    if s.workflow.id.is_some() || s.next_workflow.is_some() {
        println!("Workflow: {} (base branch: {})", s.workflow.label, s.workflow.base_branch);
    }
    if let Some(next) = &s.next_workflow {
        println!("Selected: {} (base branch: {}) - \"rudi-cli get\" switches to it", next.label, next.base_branch);
    }
    print_files("Changed files (saved by \"rudi-cli save\"):", &s.changed);
    print_files("Other changed files (stay local, set aside by \"rudi-cli get\"):", &s.other_changes);
    if s.unpushed > 0 {
        println!("{} commit(s) not yet on the server", s.unpushed);
    }
    if let Some(mr) = &s.merge_request {
        println!("Review: {} {} ({})", s.reference(mr.iid), mr.title, mr.url);
    }
    for mr in &s.other_requests {
        println!("Note: other open review {} {} ({})", s.reference(mr.iid), mr.title, mr.source_branch);
    }
    for w in &s.warnings {
        eprintln!("Warning: {w}");
    }
    if let Some(url) = &s.https_url {
        eprintln!("{}", https_hint(url));
    }
}

fn login(cli: &Cli, dir: String) -> Result<(), String> {
    let info = block_on(api::repo_info(host(), &PROFILE, cli.at(&dir))).result.map_err(message)?;
    let token = if std::io::stdin().is_terminal() {
        if let Some(page) = &info.token_page {
            eprintln!("Create an access token here: {page}");
        }
        rpassword::prompt_password("Access token (input is hidden): ").map_err(|e| e.to_string())?
    } else {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
        s
    };
    cli.finish(block_on(api::login(host(), &PROFILE, api::LoginParams { dir, workflow: cli.workflow.clone(), token: token.trim().to_string() })), |user| {
        println!("Access token stored, signed in as {}.", user.label());
    })
}

fn config(cli: &Cli, dir: String) -> Result<(), String> {
    let info = block_on(api::repo_info(host(), &PROFILE, cli.at(&dir)));
    if cli.json {
        return cli.finish(info, |_| {});
    }
    let info = info.result.map_err(message)?;
    println!("Working copy:   {}", info.root.display());
    println!("Default branch: {}", info.default_branch);
    match (&info.server_url, &info.project, info.provider) {
        (Some(url), Some(project), Some(p)) => println!("Server:         {url} ({}), project {project}", p.name()),
        _ => println!("Server:         -"),
    }
    if info.provider.is_some() {
        println!("Access token:   {}", if info.has_token { "stored" } else { "missing (rudi-cli login)" });
    }
    for w in &info.warnings {
        eprintln!("Warning: {w}");
    }
    let config = block_on(api::config(host(), &PROFILE, cli.at(&dir))).result.map_err(message)?;
    for f in config.files.all() {
        println!("Configuration:  {}", f.display());
    }
    if !info.configured {
        println!("Configuration:  defaults (a developer can create .config/rudi.toml with \"rudi-cli init\")");
    }
    println!("\n{}", config.toml);
    Ok(())
}

fn mcp(cli: &Cli) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    let repo = cli.repo.clone().map(|r| std::path::absolute(&r).unwrap_or(r));
    rt.block_on(rudi_mcp::serve_stdio(repo)).map_err(|e| e.to_string())
}
