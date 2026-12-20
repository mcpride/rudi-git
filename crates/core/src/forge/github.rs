//! GitHub REST API client for pull requests (github.com, GitHub Enterprise Cloud `*.ghe.com` and
//! GitHub Enterprise Server).
//!
//! Pull requests are the workflow's merge requests. Reviewers are user logins or teams written as
//! `org/team`; the author cannot review their own pull request and is left out. Assignees are
//! users only (teams can only review). GitHub has no per-pull-request settings for squashing (the
//! person who merges chooses it) and deleting the branch (a repository setting), so these draft
//! fields are ignored.

use std::sync::Mutex;

use serde_json::{Value, json};

use super::{Forge, MergeRequest, MergeRequestDraft, MergeRequestQuery, MergeRequestState, Provider, Response, User, encode, send, unexpected};
use crate::host::Host;
use crate::i18n::t;
use crate::tf;
use crate::{Error, Result};

/// REST API version requested with every call.
const API_VERSION: &str = "2022-11-28";

pub struct GitHub<'h, H> {
    host: &'h H,
    /// API base, e.g. `https://api.github.com` or `https://github.example.com/api/v3`.
    api: String,
    owner: String,
    repo: String,
    token: Option<String>,
    /// Login of the token's user (the author of new pull requests), once asked.
    login: Mutex<Option<Option<String>>>,
}

/// REST API base of a GitHub web address: `https://api.github.com` for github.com,
/// `https://api.<name>.ghe.com` for GitHub Enterprise Cloud, `<url>/api/v3` for GitHub Enterprise Server.
pub fn api_base(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
    let host = rest.split('/').next().unwrap_or(rest).to_ascii_lowercase();
    if host == "github.com" || host == "www.github.com" || host == "api.github.com" {
        "https://api.github.com".into()
    } else if host.ends_with(".ghe.com") {
        if host.starts_with("api.") { format!("{scheme}://{host}") } else { format!("{scheme}://api.{host}") }
    } else {
        format!("{url}/api/v3")
    }
}

fn user(v: &Value) -> Option<User> {
    Some(User {
        id: v.get("id")?.as_u64()?,
        username: v.get("login")?.as_str()?.to_string(),
        name: v.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
    })
}

fn is_bot(v: &Value) -> bool {
    v.get("type").and_then(Value::as_str) == Some("Bot") || v.get("login").and_then(Value::as_str).is_some_and(|l| l.ends_with("[bot]"))
}

fn users(v: &Value, key: &str) -> Vec<User> {
    v.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(user).collect()).unwrap_or_default()
}

fn pull_request(v: &Value) -> Option<MergeRequest> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let branch = |k: &str| v.get(k).and_then(|b| b.get("ref")).and_then(Value::as_str).unwrap_or_default().to_string();
    let state = match (v.get("merged_at").is_some_and(|m| !m.is_null()), v.get("state")?.as_str()?) {
        (true, _) => MergeRequestState::Merged,
        (false, "closed") => MergeRequestState::Closed,
        _ => MergeRequestState::Open,
    };
    Some(MergeRequest {
        iid: v.get("number")?.as_u64()?,
        title: s("title"),
        description: s("body"),
        url: s("html_url"),
        state,
        source_branch: branch("head"),
        target_branch: branch("base"),
        author: v.get("user").and_then(user),
        reviewers: users(v, "requested_reviewers"),
        assignees: users(v, "assignees"),
    })
}

/// Team slug of a name written `org/team`.
fn team(name: &str) -> Option<&str> {
    name.trim().trim_start_matches('@').rsplit_once('/').map(|(_, team)| team).filter(|team| !team.is_empty())
}

/// Reviewer names split into user logins and team slugs (`org/team` → `team`).
fn split_reviewers(names: &[String]) -> (Vec<String>, Vec<String>) {
    let mut users = Vec::new();
    let mut teams = Vec::new();
    for n in names.iter().map(|n| n.trim().trim_start_matches('@')).filter(|n| !n.is_empty()) {
        match team(n) {
            Some(team) => teams.push(team.to_string()),
            None => users.push(n.to_string()),
        }
    }
    (users, teams)
}

/// Turns an error status into a message with a hint for the user.
fn check(r: Response) -> Result<Value> {
    if r.status < 400 {
        return Ok(r.json);
    }
    let mut detail = r.json.get("message").and_then(Value::as_str).map_or_else(|| r.raw.body.chars().take(200).collect(), str::to_string);
    // Validation errors (422) carry the details in `errors`.
    let errors: Vec<String> = r
        .json
        .get("errors")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|e| e.get("message").and_then(Value::as_str).or_else(|| e.as_str())).map(str::to_string).collect())
        .unwrap_or_default();
    if !errors.is_empty() {
        detail = format!("{detail}: {}", errors.join("; "));
    }
    let rate_limited = matches!(r.status, 403 | 429) && r.raw.header("x-ratelimit-remaining") == Some("0");
    let hint = match r.status {
        _ if rate_limited => t("The GitHub API rate limit is exceeded; try again later."),
        401 => t(
            "The access token is missing, invalid or expired. Sign in again with a fine-grained token with the repository permissions \"Contents\" and \"Pull requests\" (read and write).",
        ),
        403 if r.raw.header("x-github-sso").is_some() => {
            t("The access token is not authorized for the organization's single sign-on (SAML SSO): authorize it in the token settings on GitHub.")
        }
        403 => t("The access token has no permission for this action (repository permissions \"Contents\" and \"Pull requests\": read and write)."),
        404 => t(
            "Repository not found or not accessible with the access token - check forge.url and forge.project in the workflow configuration and the repositories the token may access.",
        ),
        _ => String::new(),
    };
    Err(Error::Forge(format!("GitHub {}: {detail} {hint}", r.status).trim().to_string()))
}

impl<'h, H: Host> GitHub<'h, H> {
    /// `url`: web address (`https://github.com`), `project`: `owner/repo`.
    pub fn new(host: &'h H, url: &str, project: &str, token: Option<String>) -> Self {
        let project = project.trim().trim_matches('/');
        let (owner, repo) = project.split_once('/').unwrap_or((project, ""));
        Self { host, api: api_base(url), owner: owner.to_string(), repo: repo.to_string(), token, login: Mutex::new(None) }
    }

    fn repo_path(&self) -> String {
        format!("/repos/{}/{}", encode(&self.owner), encode(&self.repo))
    }

    async fn raw(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Response> {
        let mut headers =
            vec![("Accept".to_string(), "application/vnd.github+json".to_string()), ("X-GitHub-Api-Version".to_string(), API_VERSION.to_string())];
        if let Some(t) = &self.token {
            headers.push(("Authorization".into(), format!("Bearer {t}")));
        }
        send(self.host, method, &format!("{}{path}", self.api), headers, body, &self.api).await
    }

    async fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        check(self.raw(method, path, body).await?)
    }

    /// All pages of a list (at most 1000 entries).
    async fn list(&self, path: &str) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        let sep = if path.contains('?') { '&' } else { '?' };
        for page in 1..=10 {
            let items = self.send("GET", &format!("{path}{sep}per_page=100&page={page}"), None).await?;
            let items = items.as_array().cloned().unwrap_or_default();
            let n = items.len();
            all.extend(items);
            if n < 100 {
                break;
            }
        }
        Ok(all)
    }

    async fn login(&self) -> Option<String> {
        if let Ok(guard) = self.login.lock()
            && let Some(known) = guard.as_ref()
        {
            return known.clone();
        }
        let login = self.current_user().await.ok().map(|u| u.username);
        if let Ok(mut guard) = self.login.lock() {
            *guard = Some(login.clone());
        }
        login
    }

    /// Checks the people before the pull request is created or changed: teams can only review,
    /// users must be collaborators (when the collaborators can be listed).
    async fn check_people(&self, d: &MergeRequestDraft) -> Result<()> {
        // With assign_as = "both" a team is in both lists: it reviews and is not assigned.
        if let Some(n) = d.assignees.iter().find(|n| team(n).is_some() && !d.reviewers.contains(n)) {
            return Err(Error::Forge(tf!("GitHub can only assign users, not teams (\"{team}\"); teams can only be requested as reviewers.", team = n.trim())));
        }
        let mut users = split_reviewers(&d.reviewers).0;
        users.extend(split_reviewers(&d.assignees).0);
        if users.is_empty() {
            return Ok(());
        }
        let Ok(members) = self.members().await else { return Ok(()) };
        match users.iter().find(|n| !members.iter().any(|m| m.username.eq_ignore_ascii_case(n))) {
            Some(n) if !members.is_empty() => Err(Error::Forge(tf!("Reviewer \"{name}\" not found on the server", name = n))),
            _ => Ok(()),
        }
    }

    /// Requests reviews; returns the updated pull request (`None` without reviewers).
    async fn request_reviewers(&self, number: u64, names: &[String]) -> Result<Option<MergeRequest>> {
        let (mut users, teams) = split_reviewers(names);
        if !users.is_empty()
            && let Some(me) = self.login().await
        {
            users.retain(|u| !u.eq_ignore_ascii_case(&me));
        }
        if users.is_empty() && teams.is_empty() {
            return Ok(None);
        }
        let body = json!({ "reviewers": users, "team_reviewers": teams });
        let v = self.send("POST", &format!("{}/pulls/{number}/requested_reviewers", self.repo_path()), Some(&body)).await?;
        Ok(pull_request(&v))
    }

    /// Assigns the users (teams only review); returns the assignees (`None` without users).
    async fn assign(&self, number: u64, names: &[String]) -> Result<Option<Vec<User>>> {
        let logins = split_reviewers(names).0;
        if logins.is_empty() {
            return Ok(None);
        }
        let body = json!({ "assignees": logins });
        let v = self.send("POST", &format!("{}/issues/{number}/assignees", self.repo_path()), Some(&body)).await?;
        Ok(Some(users(&v, "assignees")))
    }

    /// Requests the reviews and assigns the users of a pull request that was just created or
    /// updated: a failure is reported together with the pull request, which exists in any case.
    async fn with_people(&self, pr: MergeRequest, d: &MergeRequestDraft, created: bool) -> Result<MergeRequest> {
        let reference = Provider::GitHub.reference(pr.iid);
        let mut pr = match self.request_reviewers(pr.iid, &d.reviewers).await {
            Ok(updated) => updated.unwrap_or(pr),
            Err(e) if created => {
                return Err(Error::Forge(tf!("{reference} was created, but the reviewers could not be requested: {error}", reference = reference, error = e)));
            }
            Err(e) => {
                return Err(Error::Forge(tf!("{reference} was updated, but the reviewers could not be requested: {error}", reference = reference, error = e)));
            }
        };
        match self.assign(pr.iid, &d.assignees).await {
            Ok(Some(assignees)) => pr.assignees = assignees,
            Ok(None) => {}
            Err(e) if created => {
                return Err(Error::Forge(tf!("{reference} was created, but the assignees could not be set: {error}", reference = reference, error = e)));
            }
            Err(e) => return Err(Error::Forge(tf!("{reference} was updated, but the assignees could not be set: {error}", reference = reference, error = e))),
        }
        Ok(pr)
    }
}

impl<H: Host> Forge for GitHub<'_, H> {
    fn name(&self) -> &'static str {
        "GitHub"
    }

    async fn current_user(&self) -> Result<User> {
        user(&self.send("GET", "/user", None).await?).ok_or_else(unexpected)
    }

    async fn members(&self) -> Result<Vec<User>> {
        // Collaborators need push access to be listed; assignees are visible with read access.
        let collaborators = format!("{}/collaborators", self.repo_path());
        let list = match self.raw("GET", &format!("{collaborators}?per_page=1"), None).await?.status {
            403 => self.list(&format!("{}/assignees", self.repo_path())).await?,
            _ => self.list(&collaborators).await?,
        };
        let mut all: Vec<User> = list.iter().filter(|v| !is_bot(v)).filter_map(user).collect();
        all.sort_by_key(|u| (u.name.to_lowercase(), u.username.to_lowercase()));
        all.dedup_by_key(|u| u.id);
        Ok(all)
    }

    async fn merge_requests(&self, q: &MergeRequestQuery) -> Result<Vec<MergeRequest>> {
        let state = if q.only_open { "open" } else { "all" };
        let mut path = format!("{}/pulls?state={state}&sort=updated&direction=desc&per_page=50", self.repo_path());
        if let Some(s) = &q.source_branch {
            path.push_str(&format!("&head={}", encode(&format!("{}:{s}", self.owner))));
        }
        if let Some(b) = &q.target_branch {
            path.push_str(&format!("&base={}", encode(b)));
        }
        let v = self.send("GET", &path, None).await?;
        Ok(v.as_array().map(|a| a.iter().filter_map(pull_request).collect()).unwrap_or_default())
    }

    async fn create_merge_request(&self, d: &MergeRequestDraft) -> Result<MergeRequest> {
        self.check_people(d).await?;
        let body = json!({ "title": d.title, "body": d.description, "head": d.source_branch, "base": d.target_branch });
        let pr = pull_request(&self.send("POST", &format!("{}/pulls", self.repo_path()), Some(&body)).await?).ok_or_else(unexpected)?;
        self.with_people(pr, d, true).await
    }

    async fn update_merge_request(&self, iid: u64, d: &MergeRequestDraft) -> Result<MergeRequest> {
        self.check_people(d).await?;
        let body = json!({ "title": d.title, "body": d.description, "base": d.target_branch });
        let pr = pull_request(&self.send("PATCH", &format!("{}/pulls/{iid}", self.repo_path()), Some(&body)).await?).ok_or_else(unexpected)?;
        self.with_people(pr, d, false).await
    }

    async fn squash_keeps_description(&self) -> Result<Option<bool>> {
        let repo = self.send("GET", &self.repo_path(), None).await?;
        // Only visible with write access. COMMIT_MESSAGES contains the footers of the commits.
        Ok(repo.get("squash_merge_commit_message").and_then(Value::as_str).map(|m| m != "BLANK"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;

    #[test]
    fn api_addresses() {
        assert_eq!(api_base("https://github.com/"), "https://api.github.com");
        assert_eq!(api_base("https://octocorp.ghe.com"), "https://api.octocorp.ghe.com");
        assert_eq!(api_base("https://github.example.com"), "https://github.example.com/api/v3");
    }

    const PR: &str = r#"{"number": 5, "title": "T", "html_url": "https://github.com/octo/app/pull/5", "state": "open", "merged_at": null,
        "head": {"ref": "rudi/anna/2026-11-15"}, "base": {"ref": "main"}, "user": {"login": "anna", "id": 1},
        "requested_reviewers": [{"login": "bob", "id": 2}], "assignees": [{"login": "anna", "id": 1}]}"#;

    #[test]
    fn parses_pull_requests() {
        let mut v: Value = serde_json::from_str(PR).unwrap();
        let pr = pull_request(&v).unwrap();
        assert_eq!((pr.iid, pr.state, pr.source_branch.as_str(), pr.target_branch.as_str()), (5, MergeRequestState::Open, "rudi/anna/2026-11-15", "main"));
        v["merged_at"] = json!("2026-11-16T10:00:00Z");
        assert_eq!(pull_request(&v).unwrap().state, MergeRequestState::Merged);
        assert_eq!(split_reviewers(&["@bob".into(), "octo/editors".into(), " ".into()]), (vec!["bob".into()], vec!["editors".into()]));
    }

    #[test]
    fn creates_pull_requests_and_requests_reviews() {
        let host = FakeHost::default();
        let api = "https://api.github.com/repos/octo/app";
        host.answer(
            &format!("GET {api}/collaborators"),
            200,
            r#"[{"login": "bob", "id": 2, "type": "User"}, {"login": "anna", "id": 1}, {"login": "dependabot[bot]", "id": 9, "type": "Bot"}]"#,
        );
        host.answer("GET https://api.github.com/user", 200, r#"{"login": "anna", "id": 1, "name": "Anna"}"#);
        host.answer(&format!("POST {api}/pulls"), 201, PR);
        let gh = GitHub::new(&host, "https://github.com", "octo/app", Some("secret".into()));
        let d = MergeRequestDraft {
            source_branch: "rudi/anna/2026-11-15".into(),
            target_branch: "main".into(),
            title: "T".into(),
            description: "D".into(),
            // The author is left out; teams are written org/team.
            reviewers: vec!["bob".into(), "Anna".into(), "octo/editors".into()],
            ..Default::default()
        };
        let pr = pollster::block_on(gh.create_merge_request(&d)).unwrap();
        assert_eq!(pr.iid, 5);
        let seen = host.requests();
        let lines: Vec<String> = seen.iter().map(|r| format!("{} {}", r.method, r.url)).collect();
        assert_eq!(
            lines,
            [
                format!("GET {api}/collaborators?per_page=1"),
                format!("GET {api}/collaborators?per_page=100&page=1"),
                format!("POST {api}/pulls"),
                "GET https://api.github.com/user".to_string(),
                format!("POST {api}/pulls/5/requested_reviewers"),
            ]
        );
        let body = |i: usize| serde_json::from_str::<Value>(seen[i].body.as_deref().unwrap()).unwrap();
        assert_eq!(body(2), json!({"title": "T", "body": "D", "head": "rudi/anna/2026-11-15", "base": "main"}));
        assert_eq!(body(4), json!({"reviewers": ["bob"], "team_reviewers": ["editors"]}));
    }

    #[test]
    fn squash_setting() {
        let keeps = |repo: &str| {
            let host = FakeHost::default();
            host.answer("GET https://api.github.com/repos/octo/app", 200, repo);
            pollster::block_on(GitHub::new(&host, "https://github.com", "octo/app", None).squash_keeps_description()).unwrap()
        };
        assert_eq!(keeps(r#"{"squash_merge_commit_message": "PR_BODY"}"#), Some(true));
        assert_eq!(keeps(r#"{"squash_merge_commit_message": "BLANK"}"#), Some(false));
        assert_eq!(keeps("{}"), None);
    }

    #[test]
    fn explains_errors() {
        let host = FakeHost::default();
        host.answer("GET https://api.github.com/user", 401, r#"{"message": "Bad credentials"}"#);
        host.answer_with_header(
            "GET https://api.github.com/repos/octo/app/pulls",
            403,
            ("X-RateLimit-Remaining", "0"),
            r#"{"message": "API rate limit exceeded"}"#,
        );
        let gh = GitHub::new(&host, "https://github.com", "octo/app", None);
        let e = pollster::block_on(gh.current_user()).unwrap_err().to_string();
        assert!(e.contains("Bad credentials") && e.contains("Sign in again"), "{e}");
        let e = pollster::block_on(gh.merge_requests(&MergeRequestQuery::default())).unwrap_err().to_string();
        assert!(e.contains("rate limit is exceeded"), "{e}");
    }
}
