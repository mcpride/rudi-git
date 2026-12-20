//! GitLab REST API (v4) client for merge requests.

use serde_json::{Value, json};

use super::{Forge, MergeRequest, MergeRequestDraft, MergeRequestQuery, MergeRequestState, Response, User, encode, send, unexpected};
use crate::host::Host;
use crate::i18n::t;
use crate::tf;
use crate::{Error, Result};

pub struct GitLab<'h, H> {
    host: &'h H,
    /// API base, e.g. `https://gitlab.example.com/api/v4`.
    api: String,
    /// URL-encoded project path (`group%2Fapp`).
    project: String,
    token: Option<String>,
}

fn user(v: &Value) -> Option<User> {
    Some(User {
        id: v.get("id")?.as_u64()?,
        username: v.get("username")?.as_str()?.to_string(),
        name: v.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
    })
}

fn merge_request(v: &Value) -> Option<MergeRequest> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let users = |k: &str| v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(user).collect()).unwrap_or_default();
    let state = match v.get("state")?.as_str()? {
        "merged" => MergeRequestState::Merged,
        "closed" => MergeRequestState::Closed,
        _ => MergeRequestState::Open,
    };
    Some(MergeRequest {
        iid: v.get("iid")?.as_u64()?,
        title: s("title"),
        description: s("description"),
        url: s("web_url"),
        state,
        source_branch: s("source_branch"),
        target_branch: s("target_branch"),
        author: v.get("author").and_then(user),
        reviewers: users("reviewers"),
        assignees: users("assignees"),
    })
}

/// Turns an error status into a message with a hint for the user.
fn check(r: Response) -> Result<Value> {
    if r.status < 400 {
        return Ok(r.json);
    }
    let detail = match r.json.get("message").or_else(|| r.json.get("error")) {
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => r.raw.body.chars().take(200).collect(),
    };
    let hint = match r.status {
        401 => t("The access token is missing, invalid or expired. Sign in again with a token with the scope \"api\"."),
        403 => t("The access token has no permission for this action (scope \"api\" and at least the role Developer are required)."),
        404 => t("Project not found - check forge.url and forge.project in the workflow configuration."),
        _ => String::new(),
    };
    Err(Error::Forge(format!("GitLab {}: {detail} {hint}", r.status).trim().to_string()))
}

impl<'h, H: Host> GitLab<'h, H> {
    /// `url`: web address of the server (`https://gitlab.example.com`), `project`: `group/app`.
    pub fn new(host: &'h H, url: &str, project: &str, token: Option<String>) -> Self {
        Self { host, api: format!("{}/api/v4", url.trim_end_matches('/')), project: encode(project.trim_matches('/')), token }
    }

    async fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let headers = self.token.iter().map(|t| ("Authorization".to_string(), format!("Bearer {t}"))).collect();
        check(send(self.host, method, &format!("{}{path}", self.api), headers, body, &self.api).await?)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        self.send("GET", path, None).await
    }

    /// User ids of reviewers or assignees.
    async fn user_ids(&self, names: &[String]) -> Result<Vec<u64>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let members = self.members().await.unwrap_or_default();
        let mut ids = Vec::new();
        for n in names {
            let n = n.trim().trim_start_matches('@');
            if let Some(u) = members.iter().find(|u| u.username.eq_ignore_ascii_case(n)) {
                ids.push(u.id);
                continue;
            }
            let found = self.get(&format!("/users?username={}", encode(n))).await?;
            match found.as_array().and_then(|a| a.first()).and_then(user) {
                Some(u) => ids.push(u.id),
                None => return Err(Error::Forge(tf!("Reviewer \"{name}\" not found on the server", name = n))),
            }
        }
        Ok(ids)
    }

    async fn body(&self, d: &MergeRequestDraft, create: bool) -> Result<Value> {
        let mut b = json!({
            "title": d.title,
            "description": d.description,
            "target_branch": d.target_branch,
            "squash": d.squash,
            "remove_source_branch": d.remove_source_branch,
        });
        if create {
            b["source_branch"] = json!(d.source_branch);
        }
        // Empty lists keep the current people of an existing merge request.
        let reviewers = self.user_ids(&d.reviewers).await?;
        if !reviewers.is_empty() {
            b["reviewer_ids"] = json!(reviewers);
        }
        let assignees = if d.assignees == d.reviewers { reviewers } else { self.user_ids(&d.assignees).await? };
        if !assignees.is_empty() {
            b["assignee_ids"] = json!(assignees);
        }
        Ok(b)
    }
}

impl<H: Host> Forge for GitLab<'_, H> {
    fn name(&self) -> &'static str {
        "GitLab"
    }

    async fn current_user(&self) -> Result<User> {
        user(&self.get("/user").await?).ok_or_else(unexpected)
    }

    async fn members(&self) -> Result<Vec<User>> {
        let mut all = Vec::new();
        for page in 1..=10 {
            let v = self.get(&format!("/projects/{}/members/all?per_page=100&page={page}", self.project)).await?;
            let users: Vec<User> = v.as_array().map(|a| a.iter().filter_map(user).collect()).unwrap_or_default();
            let n = users.len();
            all.extend(users.into_iter().filter(|u| !u.username.contains("_bot_")));
            if n < 100 {
                break;
            }
        }
        all.sort_by_key(|u| u.name.to_lowercase());
        all.dedup_by_key(|u| u.id);
        Ok(all)
    }

    async fn merge_requests(&self, q: &MergeRequestQuery) -> Result<Vec<MergeRequest>> {
        let mut path = format!("/projects/{}/merge_requests?order_by=updated_at&sort=desc&per_page=50", self.project);
        if let Some(s) = &q.source_branch {
            path.push_str(&format!("&source_branch={}", encode(s)));
        }
        if let Some(t) = &q.target_branch {
            path.push_str(&format!("&target_branch={}", encode(t)));
        }
        if q.only_open {
            path.push_str("&state=opened");
        }
        let v = self.get(&path).await?;
        Ok(v.as_array().map(|a| a.iter().filter_map(merge_request).collect()).unwrap_or_default())
    }

    async fn create_merge_request(&self, d: &MergeRequestDraft) -> Result<MergeRequest> {
        let body = self.body(d, true).await?;
        merge_request(&self.send("POST", &format!("/projects/{}/merge_requests", self.project), Some(&body)).await?).ok_or_else(unexpected)
    }

    async fn update_merge_request(&self, iid: u64, d: &MergeRequestDraft) -> Result<MergeRequest> {
        let body = self.body(d, false).await?;
        merge_request(&self.send("PUT", &format!("/projects/{}/merge_requests/{iid}", self.project), Some(&body)).await?).ok_or_else(unexpected)
    }

    async fn squash_keeps_description(&self) -> Result<Option<bool>> {
        let project = self.get(&format!("/projects/{}", self.project)).await?;
        // Without a template of its own (null) the project uses "%{title}".
        Ok(project.get("squash_commit_template").map(|t| {
            let template = t.as_str().unwrap_or_default();
            template.contains("%{description}") || template.contains("%{all_commits}")
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;

    #[test]
    fn parses_merge_requests() {
        let v = json!({"iid": 7, "title": "T", "web_url": "https://g/x/-/merge_requests/7", "state": "merged",
            "source_branch": "rudi/a", "target_branch": "main", "author": {"id": 1, "username": "anna", "name": "Anna"},
            "reviewers": [{"id": 2, "username": "bob", "name": "Bob"}]});
        let mr = merge_request(&v).unwrap();
        assert_eq!((mr.iid, mr.state, mr.reviewers[0].username.as_str()), (7, MergeRequestState::Merged, "bob"));
    }

    #[test]
    fn creates_merge_requests_with_reviewers() {
        let host = FakeHost::default();
        host.answer(
            "GET https://g.example/api/v4/projects/group%2Fapp/members/all",
            200,
            r#"[{"id": 2, "username": "bob", "name": "Bob"}, {"id": 9, "username": "project_1_bot_x", "name": "Bot"}]"#,
        );
        host.answer(
            "POST https://g.example/api/v4/projects/group%2Fapp/merge_requests",
            201,
            r#"{"iid": 3, "title": "T", "web_url": "u", "state": "opened", "source_branch": "rudi/a", "target_branch": "main"}"#,
        );
        let gl = GitLab::new(&host, "https://g.example", "group/app", Some("secret".into()));
        let d = MergeRequestDraft {
            source_branch: "rudi/a".into(),
            target_branch: "main".into(),
            title: "T".into(),
            reviewers: vec!["bob".into()],
            ..Default::default()
        };
        let mr = pollster::block_on(gl.create_merge_request(&d)).unwrap();
        assert_eq!((mr.iid, mr.state), (3, MergeRequestState::Open));
        let seen = host.requests();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].headers.iter().any(|(k, v)| k == "Authorization" && v == "Bearer secret"));
        let body: Value = serde_json::from_str(seen[1].body.as_deref().unwrap()).unwrap();
        assert_eq!(body["reviewer_ids"], json!([2]));
        assert!(body.get("assignee_ids").is_none(), "{body}");
        assert_eq!(body["source_branch"], json!("rudi/a"));
    }

    #[test]
    fn squash_template() {
        let keeps = |project: &str| {
            let host = FakeHost::default();
            host.answer("GET https://g.example/api/v4/projects/group%2Fapp", 200, project);
            pollster::block_on(GitLab::new(&host, "https://g.example", "group/app", None).squash_keeps_description()).unwrap()
        };
        assert_eq!(keeps(r#"{"squash_commit_template": null}"#), Some(false));
        assert_eq!(keeps(r#"{"squash_commit_template": "%{title}\n\n%{description}"}"#), Some(true));
        assert_eq!(keeps("{}"), None);
    }

    #[test]
    fn reports_authentication_errors() {
        let host = FakeHost::default();
        host.answer("GET https://g.example/api/v4/user", 401, r#"{"message": "401 Unauthorized"}"#);
        let err = pollster::block_on(GitLab::new(&host, "https://g.example", "group/app", None).current_user()).unwrap_err().to_string();
        assert!(err.contains("401 Unauthorized") && err.contains("Sign in again"), "{err}");
    }
}
