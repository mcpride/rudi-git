//! Server ("forge") abstraction: merge requests and users. Implementations: GitLab
//! ([`gitlab`], merge requests) and GitHub ([`github`], pull requests); the workflow calls both
//! "merge requests".

pub mod github;
pub mod gitlab;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host::{Host, HttpRequest, HttpResponse};
use crate::{Error, Result};

/// Kind of server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    GitLab,
    GitHub,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::GitLab => "GitLab",
            Provider::GitHub => "GitHub",
        }
    }

    /// Server kind of a web address for `provider = "auto"`: GitHub for github.com and GitHub
    /// Enterprise Cloud (`*.ghe.com`), otherwise GitLab. GitHub Enterprise Server needs
    /// `provider = "github"`.
    pub fn detect(url: &str) -> Provider {
        let host = url.split_once("://").map_or(url, |(_, r)| r).split(['/', ':']).next().unwrap_or("").to_ascii_lowercase();
        if host == "github.com" || host == "www.github.com" || host.ends_with(".ghe.com") { Provider::GitHub } else { Provider::GitLab }
    }

    /// How the server writes a request number: `!12` (GitLab), `#12` (GitHub).
    pub fn reference(self, iid: u64) -> String {
        match self {
            Provider::GitLab => format!("!{iid}"),
            Provider::GitHub => format!("#{iid}"),
        }
    }

    /// Page on the server where the user creates an access token for Rudi.
    pub fn token_page(self, url: &str) -> String {
        let url = url.trim_end_matches('/');
        match self {
            Provider::GitLab => format!("{url}/-/user_settings/personal_access_tokens?name=Rudi&scopes=api"),
            Provider::GitHub => format!("{url}/settings/personal-access-tokens/new"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: u64,
    pub username: String,
    pub name: String,
}

impl User {
    /// `Full Name (@username)`.
    pub fn label(&self) -> String {
        if self.name.is_empty() { format!("@{}", self.username) } else { format!("{} (@{})", self.name, self.username) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MergeRequestState {
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeRequest {
    /// Project-local number (`!12`, `#12`).
    pub iid: u64,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub url: String,
    pub state: MergeRequestState,
    pub source_branch: String,
    pub target_branch: String,
    pub author: Option<User>,
    #[serde(default)]
    pub reviewers: Vec<User>,
    #[serde(default)]
    pub assignees: Vec<User>,
}

/// Content of a merge request to create or update.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeRequestDraft {
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
    pub description: String,
    /// Usernames; empty on update keeps the current reviewers.
    pub reviewers: Vec<String>,
    /// Usernames; empty on update keeps the current assignees.
    pub assignees: Vec<String>,
    pub squash: bool,
    pub remove_source_branch: bool,
}

/// Filter for [`Forge::merge_requests`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeRequestQuery {
    pub source_branch: Option<String>,
    pub target_branch: Option<String>,
    pub only_open: bool,
}

#[allow(async_fn_in_trait)]
pub trait Forge {
    /// Short name for messages ("GitLab").
    fn name(&self) -> &'static str;
    /// User owning the access token.
    async fn current_user(&self) -> Result<User>;
    /// Project members (candidates for reviewers).
    async fn members(&self) -> Result<Vec<User>>;
    /// Merge requests, most recently updated first.
    async fn merge_requests(&self, query: &MergeRequestQuery) -> Result<Vec<MergeRequest>>;
    async fn create_merge_request(&self, draft: &MergeRequestDraft) -> Result<MergeRequest>;
    async fn update_merge_request(&self, iid: u64, draft: &MergeRequestDraft) -> Result<MergeRequest>;
    /// Whether the commit of a squash merge contains the description of the merge request or the
    /// messages of its commits, not just the title (`None`: the server does not tell).
    async fn squash_keeps_description(&self) -> Result<Option<bool>> {
        Ok(None)
    }
}

/// The server of a working copy: GitLab or GitHub.
pub enum ForgeClient<'h, H> {
    GitLab(gitlab::GitLab<'h, H>),
    GitHub(github::GitHub<'h, H>),
}

impl<H: Host> Forge for ForgeClient<'_, H> {
    fn name(&self) -> &'static str {
        match self {
            ForgeClient::GitLab(f) => f.name(),
            ForgeClient::GitHub(f) => f.name(),
        }
    }

    async fn current_user(&self) -> Result<User> {
        match self {
            ForgeClient::GitLab(f) => f.current_user().await,
            ForgeClient::GitHub(f) => f.current_user().await,
        }
    }

    async fn members(&self) -> Result<Vec<User>> {
        match self {
            ForgeClient::GitLab(f) => f.members().await,
            ForgeClient::GitHub(f) => f.members().await,
        }
    }

    async fn merge_requests(&self, query: &MergeRequestQuery) -> Result<Vec<MergeRequest>> {
        match self {
            ForgeClient::GitLab(f) => f.merge_requests(query).await,
            ForgeClient::GitHub(f) => f.merge_requests(query).await,
        }
    }

    async fn create_merge_request(&self, draft: &MergeRequestDraft) -> Result<MergeRequest> {
        match self {
            ForgeClient::GitLab(f) => f.create_merge_request(draft).await,
            ForgeClient::GitHub(f) => f.create_merge_request(draft).await,
        }
    }

    async fn update_merge_request(&self, iid: u64, draft: &MergeRequestDraft) -> Result<MergeRequest> {
        match self {
            ForgeClient::GitLab(f) => f.update_merge_request(iid, draft).await,
            ForgeClient::GitHub(f) => f.update_merge_request(iid, draft).await,
        }
    }

    async fn squash_keeps_description(&self) -> Result<Option<bool>> {
        match self {
            ForgeClient::GitLab(f) => f.squash_keeps_description().await,
            ForgeClient::GitHub(f) => f.squash_keeps_description().await,
        }
    }
}

/// Answer of the REST API with the body parsed as JSON (`Null` for an empty body, a string for
/// other text).
pub(crate) struct Response {
    pub status: u16,
    pub json: Value,
    pub raw: HttpResponse,
}

/// Sends a JSON request; `server` names the server in connection errors.
pub(crate) async fn send<H: Host>(host: &H, method: &str, url: &str, headers: Vec<(String, String)>, body: Option<&Value>, server: &str) -> Result<Response> {
    let mut headers = headers;
    if body.is_some() {
        headers.push(("Content-Type".into(), "application/json".into()));
    }
    let request = HttpRequest { method: method.into(), url: url.into(), headers, body: body.map(Value::to_string) };
    let raw = host.http(request).await.map_err(|e| Error::Forge(crate::tf!("Connection to {server} failed: {error}", server = server, error = e)))?;
    let json = if raw.body.trim().is_empty() { Value::Null } else { serde_json::from_str(&raw.body).unwrap_or_else(|_| Value::String(raw.body.clone())) };
    Ok(Response { status: raw.status, json, raw })
}

/// URL query component encoding (RFC 3986 unreserved characters stay).
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn unexpected() -> Error {
    Error::Forge(crate::i18n::t("Unexpected answer from the server"))
}

/// Web address and project path from a git remote URL (`https://host/group/app.git`,
/// `git@host:group/app.git`, `ssh://git@host:2222/group/app.git`). SSH remotes map to `https://host`.
pub fn parse_remote(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let (base, path) = if let Some((scheme, rest)) = url.split_once("://") {
        let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| if r.contains('/') { r } else { rest });
        let (host, path) = rest.split_once('/')?;
        match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" => (format!("{}://{host}", scheme.to_ascii_lowercase()), path),
            "ssh" | "git" => (format!("https://{}", host.split(':').next().unwrap_or(host)), path),
            _ => return None,
        }
    } else {
        // scp-like syntax: [user@]host:path
        let (host, path) = url.split_once(':')?;
        if host.len() == 1 || host.contains(['/', '\\']) {
            return None; // Windows drive letter or local path
        }
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
        (format!("https://{host}"), path)
    };
    // SSH on port 443 has its own host names.
    let base = match base.as_str() {
        "https://ssh.github.com" => "https://github.com".to_string(),
        "https://altssh.gitlab.com" => "https://gitlab.com".to_string(),
        _ => base,
    };
    let path = path.trim_matches('/').trim_end_matches(".git").trim_matches('/');
    (!path.is_empty()).then(|| (base, path.to_string()))
}

/// Whether a git remote URL uses SSH (`ssh://…` or `git@host:path`).
pub fn is_ssh(url: &str) -> bool {
    let url = url.trim();
    match url.split_once("://") {
        Some((scheme, _)) => scheme.eq_ignore_ascii_case("ssh"),
        None => parse_remote(url).is_some(),
    }
}

/// Whether an error message of git says that the SSH connection failed. Without a network (the
/// host name is unknown) another protocol does not help either.
pub fn is_ssh_failure(message: &str) -> bool {
    const FAILURES: [&str; 6] = [
        "kex_exchange_identification",
        "ssh_exchange_identification",
        "ssh: ",
        "permission denied (",
        "host key verification failed",
        "could not read from remote repository",
    ];
    let message = message.to_lowercase();
    FAILURES.iter().any(|f| message.contains(f)) && !message.contains("could not resolve host")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_remote_urls() {
        let want = Some(("https://gitlab.example.com".to_string(), "group/sub/app".to_string()));
        assert_eq!(parse_remote("https://gitlab.example.com/group/sub/app.git"), want);
        assert_eq!(parse_remote("https://user:pw@gitlab.example.com/group/sub/app"), want);
        assert_eq!(parse_remote("git@gitlab.example.com:group/sub/app.git"), want);
        assert_eq!(parse_remote("ssh://git@gitlab.example.com:2222/group/sub/app.git"), want);
        assert_eq!(parse_remote("http://localhost:8080/a/b.git"), Some(("http://localhost:8080".into(), "a/b".into())));
        assert_eq!(parse_remote("C:/repos/app.git"), None);
        assert_eq!(parse_remote("/srv/git/app.git"), None);
        assert_eq!(parse_remote("file:///srv/git/app.git"), None);
        assert_eq!(parse_remote("git@github.com:octo/app.git"), Some(("https://github.com".into(), "octo/app".into())));
        assert_eq!(parse_remote("ssh://git@ssh.github.com:443/octo/app.git"), Some(("https://github.com".into(), "octo/app".into())));
    }

    #[test]
    fn recognizes_ssh() {
        assert!(is_ssh("git@gitlab.example.com:group/app.git") && is_ssh("ssh://git@gitlab.example.com:2222/group/app.git"));
        assert!(!is_ssh("https://gitlab.example.com/group/app.git") && !is_ssh("C:/repos/app.git") && !is_ssh("/srv/git/app.git"));
        let closed = "kex_exchange_identification: Connection closed by remote host\nConnection closed by 100.64.1.12 port 22\nfatal: Could not read from remote repository.";
        assert!(is_ssh_failure(closed));
        assert!(is_ssh_failure("git@github.com: Permission denied (publickey).\nfatal: Konnte nicht vom Remote-Repository lesen."));
        assert!(is_ssh_failure("ssh: connect to host gitlab.example.com port 22: Connection timed out"));
        assert!(!is_ssh_failure(
            "ssh: Could not resolve hostname gitlab.example.com: Name or service not known\nfatal: Could not read from remote repository."
        ));
        assert!(!is_ssh_failure("! [rejected] main -> main (non-fast-forward)"));
    }

    #[test]
    fn detects_providers() {
        assert_eq!(Provider::detect("https://github.com"), Provider::GitHub);
        assert_eq!(Provider::detect("https://octocorp.ghe.com"), Provider::GitHub);
        assert_eq!(Provider::detect("https://gitlab.example.com"), Provider::GitLab);
        assert_eq!(Provider::detect("https://github.example.com:8443"), Provider::GitLab, "Enterprise Server is configured explicitly");
        assert_eq!((Provider::GitLab.reference(7), Provider::GitHub.reference(7)), ("!7".to_string(), "#7".to_string()));
    }

    #[test]
    fn encodes_query_components() {
        assert_eq!(encode("group/sub app"), "group%2Fsub%20app");
    }
}
