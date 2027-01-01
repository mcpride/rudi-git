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
//! out. On top of this standard workflow, named workflows (`[workflows.<id>]`) override some
//! settings ([`Settings`]); the working copy file always has the last word and also keeps the
//! user's choice (`workflow = "<id>"`). Keys the workflow does not know stay readable for the program ([`Config::value`]). No file
//! may contain a secret: the access token is configured as a reference ([`crate::secret::TokenRef`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::commit::BreakingStyle;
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
    /// Name of the standard workflow for the selection box (empty: "Standard").
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Named workflows by their id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub workflows: BTreeMap<String, WorkflowOverrides>,
    /// All merged settings, including keys the workflow does not know (empty for defaults).
    #[serde(skip)]
    pub raw: toml::Table,
}

/// A named workflow: the settings that differ from the standard workflow.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkflowOverrides {
    /// Name for the selection box (empty: the id).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Keeps the workflow without offering it (e.g. after the release).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Settings with the structure of [`Config`], e.g. `git.default_branch`.
    #[serde(flatten)]
    pub settings: toml::Table,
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
    /// Base branch: new branches start here and merge requests go back to it (empty: the remote's
    /// default branch).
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
    /// How a breaking change is marked in the commit message.
    pub breaking_change: BreakingStyle,
    /// Skip the CI pipeline for the push.
    pub ci_skip: bool,
}

impl Default for SaveConfig {
    fn default() -> Self {
        Self { message: "update content".into(), semantic_prefix: "docs".into(), breaking_change: BreakingStyle::default(), ci_skip: false }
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
    /// Combine the commits when merging. GitLab gets it as a setting of the merge request; on
    /// GitHub the person who merges chooses it. Title and description of the merge request are
    /// made from the commits then ([`crate::commit::Squash`]), because the server makes the
    /// remaining commit from them.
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
# Summary: present tense, not capitalized, no period at the end
message = "update content"
semantic_prefix = "docs"   # feat | fix | docs | chore | "" (none)
# footer: "BREAKING CHANGE: ..." at the end (Angular, default of semantic-release)
# header: "feat!: ..." (Conventional Commits; semantic-release needs the preset "conventionalcommits")
breaking_change = "footer"
ci_skip = false

[publish]
title = "Content updates by {user} ({date})"
description = "Changes made with Rudi."
# target_branch = "main"
reviewers = []             # user names (GitHub teams: org/team)
assign_as = "reviewers"    # reviewers | assignees | both (GitHub teams can only review)
offer_committers = true
# true: combine the commits when merging (GitHub: the person who merges chooses it). Title and
# description are then made from the commits. The server must use both for the squash commit:
# GitLab: Settings > Merge requests > Squash commit message template: %{title}, blank line, %{description}
# GitHub: Settings > General > Allow squash merging: "Pull request title and description"
squash = false
remove_source_branch = true

# Named workflows the user can choose, e.g. for a release phase. They contain only the settings
# that differ from the ones above; the base branch is also the target of the merge request.
# [workflows.rc]
# label = "Release 2.4 - fixes only"
# description = "Only fixes for the release."
# hidden = false                       # true: not offered any more
# git.default_branch = "rc/2.4"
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

/// Id of the standard workflow where a workflow is named explicitly (`--workflow standard`).
pub const STANDARD: &str = "standard";

/// Key of the working copy file with the id of the chosen workflow.
pub const SELECTION_KEY: &str = "workflow";

/// The configuration of a working copy: the standard workflow and the named ones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    pub standard: Config,
    pub named: Vec<NamedWorkflow>,
    /// Workflow chosen in the working copy file ([`STANDARD`]: the standard one, chosen on purpose;
    /// `None`: nothing chosen); it may no longer exist.
    pub selected: Option<String>,
    pub files: Files,
}

/// A named workflow with its complete settings.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedWorkflow {
    pub id: String,
    pub label: String,
    pub description: String,
    pub hidden: bool,
    pub config: Config,
}

fn to_config(table: toml::Table) -> Result<Config> {
    let mut config: Config = toml::Value::Table(table.clone()).try_into().map_err(|e: toml::de::Error| Error::Config(e.to_string()))?;
    config.raw = table;
    config.validate()?;
    Ok(config)
}

/// Settings of a named workflow: the shared settings, its overrides, then the working copy file.
fn named_config(shared: &toml::Table, overrides: &WorkflowOverrides, local: &toml::Table) -> Result<Config> {
    let mut merged = shared.clone();
    let has = |section: &str, key: &str| overrides.settings.get(section).and_then(|s| s.get(key)).is_some();
    if has("git", "default_branch")
        && !has("publish", "target_branch")
        && let Some(publish) = merged.get_mut("publish").and_then(toml::Value::as_table_mut)
    {
        // Changes go back to the branch they started from, not to the target of the standard workflow.
        publish.remove("target_branch");
    }
    merge(&mut merged, overrides.settings.clone());
    merge(&mut merged, local.clone());
    to_config(merged)
}

/// Loads and merges the configuration files that exist on top of the profile's defaults.
/// Of the repository files `repo`, the first one that exists is read. Every named workflow is
/// checked, so that a mistake does not wait for the first user who chooses it.
pub async fn load<H: Host>(host: &H, profile: &Profile, user: Option<&Path>, repo: &[PathBuf], local: &Path) -> Result<Settings> {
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
    let mut personal = toml::Table::new();
    if let Some(t) = read_table(host, local).await? {
        files.local = Some(local.to_path_buf());
        personal = t;
    }
    let selected = match personal.remove(SELECTION_KEY) {
        Some(toml::Value::String(id)) => Some(id.trim().to_string()).filter(|id| !id.is_empty()),
        Some(_) => return Err(Error::Config(tf!("{path}: \"workflow\" must be the name of a workflow", path = local.display()))),
        None => None,
    };
    let shared = merged.clone();
    merge(&mut merged, personal.clone());
    let standard = to_config(merged)?;
    let mut named = Vec::new();
    for (id, w) in &standard.workflows {
        let invalid = |e: String| Error::Config(format!("workflows.{id}: {e}"));
        if id.trim().is_empty() || id == STANDARD {
            return Err(invalid(tf!("\"{id}\" is not a possible name for a workflow", id = id)));
        }
        let config = named_config(&shared, w, &personal).map_err(|e| invalid(e.to_string()))?;
        let label = if w.label.trim().is_empty() { id.clone() } else { w.label.trim().to_string() };
        named.push(NamedWorkflow { id: id.clone(), label, description: w.description.trim().to_string(), hidden: w.hidden, config });
    }
    Ok(Settings { standard, named, selected, files })
}

/// The working copy file with another chosen workflow ([`STANDARD`]: the standard one, `None`:
/// nothing chosen); everything else in it, also comments, stays as it is.
pub fn with_selection(text: &str, id: Option<&str>) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| Error::Config(e.to_string()))?;
    match id {
        Some(id) => {
            doc.insert(SELECTION_KEY, toml_edit::value(id));
        }
        None => {
            doc.remove(SELECTION_KEY);
        }
    }
    Ok(doc.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;

    fn load_files(host: &FakeHost) -> Result<(Config, Files)> {
        load_settings(host).map(|s| (s.standard, s.files))
    }

    fn load_settings(host: &FakeHost) -> Result<Settings> {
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
        let c = pollster::block_on(load(&host, &profile, None, &[PathBuf::from("/r/.rudi/workflow.toml")], Path::new("/none"))).unwrap().standard;
        assert_eq!(c.git.branch_pattern, "l10n/{user}/{date}", "defaults of the profile");
        assert_eq!(c.git.remote, "origin");
        assert_eq!(c.value("save.build").and_then(toml::Value::as_bool), Some(false), "keys of the program stay readable");
        assert_eq!(c.value("git.paths").and_then(|v| v.as_array()).map(Vec::len), Some(1));
        assert!(c.value("save.nothing").is_none());
        let text = c.to_toml();
        assert!(text.contains("build = false") && text.contains("l10n/{user}/{date}"), "{text}");
    }

    const NAMED: &str = r#"
[git]
default_branch = "develop"
[publish]
reviewers = ["anna"]
target_branch = "integration"
[workflows.rc]
label = "Release 2.4"
description = "Only fixes"
git.default_branch = "rc/2.4"
publish.reviewers = ["bob"]
[workflows.translations]
git.branch_pattern = "l10n/{user}/{date}"
content.paths = ["i18n"]
"#;

    #[test]
    fn named_workflows_override_the_standard_one() {
        let host = FakeHost::default();
        host.put("/r/.config/rudi.toml", NAMED);
        host.put("/r/.git/rudi/local.toml", "workflow = \"rc\"\n[save]\nci_skip = true\n[publish]\nreviewers = [\"me\"]\n");
        let s = load_settings(&host).unwrap();
        assert_eq!(s.selected.as_deref(), Some("rc"));
        assert_eq!((s.standard.git.default_branch.as_str(), s.standard.publish.target_branch.as_str()), ("develop", "integration"));
        let [rc, translations] = s.named.as_slice() else { panic!("{:?}", s.named) };
        assert_eq!((rc.id.as_str(), rc.label.as_str(), rc.description.as_str(), rc.hidden), ("rc", "Release 2.4", "Only fixes", false));
        assert_eq!(rc.config.git.default_branch, "rc/2.4");
        assert_eq!(rc.config.publish.target_branch, "", "back to its own base branch");
        assert_eq!(rc.config.publish.reviewers, ["me"], "personal settings always win");
        assert!(rc.config.save.ci_skip);
        assert_eq!((translations.label.as_str(), translations.config.git.default_branch.as_str()), ("translations", "develop"));
        assert_eq!(translations.config.publish.target_branch, "integration", "same base branch, same target");
        assert_eq!(translations.config.content.paths, ["i18n"]);
    }

    #[test]
    fn named_workflows_of_the_profile_and_mistakes() {
        let mut profile = Profile::rudi();
        let settings = "content.paths = [\"*.xlf\"]\nsave.message = \"Translate\"\n".parse().unwrap();
        profile.defaults.workflows.insert("translations".into(), WorkflowOverrides { label: "Translations".into(), settings, ..Default::default() });
        let host = FakeHost::default();
        host.put("/r/.config/rudi.toml", "[workflows.translations]\nsave.message = \"Localize\"\n[workflows.rc]\nhidden = true\n");
        let s = pollster::block_on(load(&host, &profile, None, &[PathBuf::from("/r/.config/rudi.toml")], Path::new("/none"))).unwrap();
        let t = &s.named[1];
        assert_eq!((t.label.as_str(), t.config.save.message.as_str()), ("Translations", "Localize"), "the repository overrides the program");
        assert_eq!(t.config.content.paths, ["*.xlf"]);
        assert!(s.named[0].hidden);

        let check = |text: &str| {
            let host = FakeHost::default();
            host.put("/r/.config/rudi.toml", text);
            load_settings(&host).unwrap_err().to_string()
        };
        assert!(check("[workflows.rc]\ngit.branch_pattern = \"\"\n").starts_with("workflows.rc: "));
        assert!(check("[workflows.standard]\nhidden = true\n").contains("standard"));
        assert!(check("[workflows.rc]\nforge.token = \"glpat-abc\"\n").contains("workflows.rc.forge.token"));
    }

    #[test]
    fn selection_keeps_the_rest_of_the_file() {
        let file = "# mine\n[save]\nci_skip = true # always\n";
        let chosen = with_selection(file, Some("rc")).unwrap();
        assert!(chosen.contains("workflow = \"rc\"") && chosen.contains("# mine") && chosen.contains("# always"), "{chosen}");
        let table: toml::Table = chosen.parse().unwrap();
        assert_eq!(table["workflow"].as_str(), Some("rc"), "a top-level key: {chosen}");
        let other = with_selection(&chosen, Some("x")).unwrap();
        assert_eq!(other.matches("workflow").count(), 1);
        assert_eq!(with_selection("workflow = \"rc\"\n", None).unwrap().trim(), "");

        let host = FakeHost::default();
        host.put("/r/.git/rudi/local.toml", &with_selection(&chosen, Some(STANDARD)).unwrap());
        assert_eq!(load_settings(&host).unwrap().selected.as_deref(), Some(STANDARD), "chosen on purpose, unlike no choice");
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
        assert!(check("[save]\nbreaking_change = \"header\"\n").is_ok_and(|(c, _)| c.save.breaking_change == BreakingStyle::Header));
        assert!(check("[save]\nbreaking_change = \"!\"\n").is_err());
        assert!(matches!(check("[publish]\nassign_as = \"owners\"\n"), Err(Error::Config(m)) if m.contains("assignees")), "the valid values are named");
    }

    #[test]
    fn template_is_valid_and_matches_defaults() {
        let c: Config = toml::from_str(TEMPLATE).unwrap();
        c.validate().unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn placeholders() {
        assert_eq!(expand("rudi/{user}/{date}", &[("user", "anna"), ("date", "2026-11-05")]), "rudi/anna/2026-11-05");
    }
}
