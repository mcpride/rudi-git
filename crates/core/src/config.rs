//! Workflow configuration.
//!
//! Three TOML files with the same structure are merged (later files override earlier ones):
//!
//! 1. user defaults: `<config dir>/config.toml` (`%APPDATA%\rudi` on Windows),
//! 2. repository: `.config/rudi.toml` (checked in, shared by the team; the profile can name
//!    older places as a fallback),
//! 3. working copy: `<git dir>/rudi/local.toml` (inside `.git`, can never be committed).
//!
//! The names come from the [`Profile`], and so do the defaults for everything the files leave
//! out. Keys the workflow does not know stay readable for the program ([`Config::value`]). No file
//! may contain a secret: the access token is configured as a reference ([`crate::secret::TokenRef`]).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::host::Host;
use crate::profile::Profile;
use crate::secret::TokenRef;
use crate::{Error, Result, tf};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub forge: ForgeConfig,
    pub git: GitConfig,
    pub content: ContentConfig,
    pub save: SaveConfig,
    pub publish: PublishConfig,
    /// All merged settings, including keys the workflow does not know (empty for defaults).
    #[serde(skip)]
    pub raw: toml::Table,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ForgeConfig {
    /// `auto` (GitHub for github.com and `*.ghe.com`, otherwise GitLab), `gitlab`, `github` or
    /// `none` (git only, without merge requests).
    pub provider: String,
    /// Web address of the server, e.g. `https://gitlab.example.com` (empty: derived from the remote URL).
    pub url: String,
    /// Project path on the server, e.g. `group/app` (empty: derived from the remote URL).
    pub project: String,
    /// Reference to the access token: `auto`, `env:NAME`, `credential[:user]` or `none`.
    pub token: String,
}

impl Default for ForgeConfig {
    fn default() -> Self {
        Self { provider: "auto".into(), url: String::new(), project: String::new(), token: "auto".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitConfig {
    pub remote: String,
    /// Empty: the remote's default branch.
    pub default_branch: String,
    /// Name of new branches; placeholders `{user}`, `{date}`, `{time}`, `{repo}` and those of the program.
    pub branch_pattern: String,
    /// Value of `{user}` (empty: git `user.name`).
    pub user: String,
}

impl Default for GitConfig {
    fn default() -> Self {
        Self { remote: "origin".into(), default_branch: String::new(), branch_pattern: "changes/{user}/{date}".into(), user: String::new() }
    }
}

/// The files Rudi saves (see [`crate::scope`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContentConfig {
    /// Patterns of the files that belong to the content (empty: all files).
    pub paths: Vec<String>,
    /// Patterns of files that never belong to the content.
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SaveConfig {
    /// Commit message; placeholders `{user}`, `{date}`, `{time}`, `{repo}`.
    pub message: String,
    /// Conventional commit type put in front of the message (`feat`, `fix`, `docs`, `chore`; empty: none).
    pub semantic_prefix: String,
    /// Skip the CI pipeline for the push.
    pub ci_skip: bool,
}

impl Default for SaveConfig {
    fn default() -> Self {
        Self { message: "Update content".into(), semantic_prefix: "docs".into(), ci_skip: false }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PublishConfig {
    /// Merge request title; placeholders as for the commit message plus `{branch}`.
    pub title: String,
    pub description: String,
    /// Empty: the default branch.
    pub target_branch: String,
    /// Usernames proposed as reviewers.
    pub reviewers: Vec<String>,
    /// How the chosen people are entered in the merge request.
    pub assign_as: AssignAs,
    /// Offer previous committers of the changed files first as reviewers.
    pub offer_committers: bool,
    pub squash: bool,
    pub remove_source_branch: bool,
}

impl Default for PublishConfig {
    fn default() -> Self {
        Self {
            title: "Content updates by {user} ({date})".into(),
            description: "Changes made with Rudi.".into(),
            target_branch: String::new(),
            reviewers: Vec::new(),
            assign_as: AssignAs::default(),
            offer_committers: true,
            squash: false,
            remove_source_branch: true,
        }
    }
}

/// Role of the people chosen when publishing (`publish.assign_as`): some teams work with
/// reviewers, others with assignees.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssignAs {
    /// Reviewers of the merge request (GitHub: requested reviews).
    #[default]
    Reviewers,
    /// Assignees of the merge request.
    Assignees,
    /// Reviewers and assignees.
    Both,
}

impl AssignAs {
    pub fn reviewers(self) -> bool {
        matches!(self, AssignAs::Reviewers | AssignAs::Both)
    }

    pub fn assignees(self) -> bool {
        matches!(self, AssignAs::Assignees | AssignAs::Both)
    }
}

/// Configuration files found for a working copy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Files {
    pub user: Option<PathBuf>,
    pub repo: Option<PathBuf>,
    pub local: Option<PathBuf>,
}

impl Files {
    pub fn all(&self) -> impl Iterator<Item = &PathBuf> {
        self.user.iter().chain(&self.repo).chain(&self.local)
    }
}

/// Template for `.config/rudi.toml` (written by `rudi-cli init`).
pub const TEMPLATE: &str = r#"# Rudi workflow (Repository Updates Done Intuitively).
# Checked in with the repository - never put secrets here, only references to them.
# Personal overrides: .git/rudi/local.toml; user defaults: %APPDATA%\rudi\config.toml

[forge]
provider = "auto"          # auto (github.com: github, otherwise gitlab) | gitlab | github | none (git only)
# url = "https://gitlab.example.com"   # default: derived from the remote URL
# project = "group/app"                # default: derived from the remote URL (GitHub: owner/repo)
token = "auto"             # auto | env:VARIABLE | credential | credential:<user> | none

[git]
remote = "origin"
# default_branch = "main"              # default: the remote's default branch
branch_pattern = "changes/{user}/{date}"

[content]
# Files saved by Rudi; everything else stays local. Empty: all files.
# "docs" = the folder docs, "*.md" = Markdown files anywhere, "/content/**/*.json" = anchored at the root
paths = []
exclude = []

[save]
message = "Update content"
semantic_prefix = "docs"   # feat | fix | docs | chore | "" (none)
ci_skip = false

[publish]
title = "Content updates by {user} ({date})"
description = "Changes made with Rudi."
# target_branch = "main"
reviewers = []             # user names (GitHub teams: org/team)
assign_as = "reviewers"    # reviewers | assignees | both (GitHub teams can only review)
offer_committers = true
squash = false             # GitLab only (GitHub: repository settings)
remove_source_branch = true
"#;

async fn read_table<H: Host>(host: &H, path: &Path) -> Result<Option<toml::Table>> {
    let Some(bytes) = host.read_file(path).await? else { return Ok(None) };
    let text = String::from_utf8_lossy(&bytes);
    let table: toml::Table = text.parse().map_err(|e| Error::Config(format!("{}: {e}", path.display())))?;
    if let Some(key) = find_secret(&table, "") {
        return Err(Error::Config(tf!(
            "{path}: \"{key}\" looks like an access token. Configuration files must not contain secrets; use a reference such as token = \"credential\" or token = \"env:NAME\".",
            path = path.display(),
            key = key
        )));
    }
    Ok(Some(table))
}

/// Key of the first value that looks like a token of a known forge.
fn find_secret(table: &toml::Table, prefix: &str) -> Option<String> {
    const TOKEN_PREFIXES: [&str; 6] = ["glpat-", "gloas-", "gldt-", "ghp_", "gho_", "github_pat_"];
    table.iter().find_map(|(k, v)| {
        let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        match v {
            toml::Value::String(s) if TOKEN_PREFIXES.iter().any(|p| s.trim().starts_with(p)) => Some(key),
            toml::Value::Table(t) => find_secret(t, &key),
            _ => None,
        }
    })
}

fn merge(base: &mut toml::Table, over: toml::Table) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

/// Loads and merges the configuration files that exist on top of the profile's defaults.
/// Of the repository files `repo`, the first one that exists is read.
pub async fn load<H: Host>(host: &H, profile: &Profile, user: Option<&Path>, repo: &[PathBuf], local: &Path) -> Result<(Config, Files)> {
    let mut files = Files::default();
    let mut merged = toml::Table::try_from(&profile.defaults).map_err(|e| Error::Config(e.to_string()))?;
    if let Some(u) = user
        && let Some(t) = read_table(host, u).await?
    {
        files.user = Some(u.to_path_buf());
        merge(&mut merged, t);
    }
    for r in repo {
        if let Some(t) = read_table(host, r).await? {
            files.repo = Some(r.clone());
            merge(&mut merged, t);
            break;
        }
    }
    if let Some(t) = read_table(host, local).await? {
        files.local = Some(local.to_path_buf());
        merge(&mut merged, t);
    }
    let mut config: Config = toml::Value::Table(merged.clone()).try_into().map_err(|e: toml::de::Error| Error::Config(e.to_string()))?;
    config.raw = merged;
    config.validate()?;
    Ok((config, files))
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        TokenRef::parse(&self.forge.token)?;
        match self.forge.provider.trim().to_ascii_lowercase().as_str() {
            "auto" | "gitlab" | "github" | "none" | "" => {}
            other => return Err(Error::Config(tf!("Unknown provider \"{provider}\" (supported: auto, gitlab, github, none)", provider = other))),
        }
        if self.git.remote.trim().is_empty() {
            return Err(Error::Config(crate::i18n::t("The git remote must not be empty")));
        }
        if self.git.branch_pattern.trim().is_empty() {
            return Err(Error::Config(crate::i18n::t("The branch pattern must not be empty")));
        }
        Ok(())
    }

    pub fn has_forge(&self) -> bool {
        !matches!(self.forge.provider.trim().to_ascii_lowercase().as_str(), "none" | "")
    }

    /// The effective configuration as TOML, including keys the workflow does not know.
    pub fn to_toml(&self) -> String {
        let mut all = self.raw.clone();
        if let Ok(known) = toml::Table::try_from(self) {
            merge(&mut all, known);
        }
        toml::to_string_pretty(&all).unwrap_or_default()
    }

    /// A setting by its dotted name (`save.build`), also one the workflow does not know.
    pub fn value(&self, key: &str) -> Option<&toml::Value> {
        let mut parts = key.split('.');
        let mut value = self.raw.get(parts.next()?)?;
        for part in parts {
            value = value.as_table()?.get(part)?;
        }
        Some(value)
    }
}

/// Replaces `{name}` placeholders.
pub fn expand(template: &str, vars: &[(&str, &str)]) -> String {
    let mut s = template.to_string();
    for (k, v) in vars {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// Conventional commit message: `prefix: message` (and `[skip ci]` when the server has no push option for it).
pub fn commit_message(prefix: &str, message: &str, skip_ci_in_message: bool) -> String {
    let prefix = prefix.trim().trim_end_matches(':');
    let message = message.trim();
    let mut s = if prefix.is_empty() { message.to_string() } else { format!("{prefix}: {message}") };
    if skip_ci_in_message {
        s.push_str(" [skip ci]");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;

    fn load_files(host: &FakeHost) -> Result<(Config, Files)> {
        pollster::block_on(load(
            host,
            &Profile::rudi(),
            Some(Path::new("/u/config.toml")),
            &[PathBuf::from("/r/.config/rudi.toml"), PathBuf::from("/r/.old/workflow.toml")],
            Path::new("/r/.git/rudi/local.toml"),
        ))
    }

    #[test]
    fn merges_user_repo_and_local_files() {
        let host = FakeHost::default();
        host.put("/u/config.toml", "[publish]\nreviewers = [\"lead\"]\n[save]\nci_skip = true\n");
        host.put("/r/.config/rudi.toml", "[git]\nbranch_pattern = \"edit/{user}\"\n[save]\nsemantic_prefix = \"chore\"\n[content]\npaths = [\"docs\"]\n");
        host.put("/r/.git/rudi/local.toml", "[save]\nsemantic_prefix = \"\"\n");
        let (c, files) = load_files(&host).unwrap();
        assert_eq!(c.git.branch_pattern, "edit/{user}");
        assert_eq!(c.git.remote, "origin", "defaults fill missing keys");
        assert_eq!(c.publish.reviewers, ["lead"]);
        assert_eq!(c.content.paths, ["docs"]);
        assert!(c.save.ci_skip);
        assert_eq!(c.save.semantic_prefix, "", "working copy overrides the repository");
        assert_eq!(files.all().count(), 3);
    }

    #[test]
    fn fallback_only_without_the_configuration_file() {
        let host = FakeHost::default();
        host.put("/r/.old/workflow.toml", "[git]\nremote = \"old\"\n");
        let (c, files) = load_files(&host).unwrap();
        assert_eq!((c.git.remote.as_str(), files.repo), ("old", Some(PathBuf::from("/r/.old/workflow.toml"))));
        host.put("/r/.config/rudi.toml", "[save]\nci_skip = true\n");
        let (c, files) = load_files(&host).unwrap();
        assert_eq!((c.git.remote.as_str(), files.repo), ("origin", Some(PathBuf::from("/r/.config/rudi.toml"))), "never merged");
    }

    #[test]
    fn works_without_files() {
        let (c, files) = load_files(&FakeHost::default()).unwrap();
        assert_eq!(Config { raw: toml::Table::new(), ..c }, Config::default());
        assert_eq!(files.all().count(), 0);
    }

    #[test]
    fn profile_defaults_and_unknown_keys() {
        let host = FakeHost::default();
        host.put("/r/.rudi/workflow.toml", "[save]\nbuild = false\n[git]\npaths = [\"docs/i18n\"]\n");
        let mut profile = Profile::rudi();
        profile.defaults.git.branch_pattern = "l10n/{user}/{date}".into();
        profile.defaults.save.message = "Update translations ({project})".into();
        let (c, _) = pollster::block_on(load(&host, &profile, None, &[PathBuf::from("/r/.rudi/workflow.toml")], Path::new("/none"))).unwrap();
        assert_eq!(c.git.branch_pattern, "l10n/{user}/{date}", "defaults of the profile");
        assert_eq!(c.git.remote, "origin");
        assert_eq!(c.value("save.build").and_then(toml::Value::as_bool), Some(false), "keys of the program stay readable");
        assert_eq!(c.value("git.paths").and_then(|v| v.as_array()).map(Vec::len), Some(1));
        assert!(c.value("save.nothing").is_none());
        let text = c.to_toml();
        assert!(text.contains("build = false") && text.contains("l10n/{user}/{date}"), "{text}");
    }

    #[test]
    fn rejects_secrets_and_invalid_values() {
        let check = |text: &str| {
            let host = FakeHost::default();
            host.put("/r/.config/rudi.toml", text);
            load_files(&host)
        };
        assert!(matches!(check("[forge]\ntoken = \"glpat-abcdef123456\"\n"), Err(Error::Config(m)) if m.contains("forge.token")));
        assert!(check("[forge]\ntoken = \"s3cr3t\"\n").is_err(), "plain values are not a token reference");
        assert!(check("[forge]\nprovider = \"bitbucket\"\n").is_err());
        assert!(check("[forge]\ntoken = \"env:MY_TOKEN\"\n").is_ok());
        assert!(check("[forge]\nprovider = \"GitHub\"\n").is_ok());
        assert!(check("[x]\ny = \"github_pat_11ABCDEF\"\n").is_err(), "GitHub tokens are recognized anywhere");
        assert!(matches!(check("[publish]\nassign_as = \"owners\"\n"), Err(Error::Config(m)) if m.contains("assignees")), "the valid values are named");
    }

    #[test]
    fn template_is_valid_and_matches_defaults() {
        let c: Config = toml::from_str(TEMPLATE).unwrap();
        c.validate().unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn messages() {
        assert_eq!(commit_message("fix", "Update", false), "fix: Update");
        assert_eq!(commit_message("", "Update", true), "Update [skip ci]");
        assert_eq!(expand("rudi/{user}/{date}", &[("user", "anna"), ("date", "2026-11-05")]), "rudi/anna/2026-11-05");
    }
}
