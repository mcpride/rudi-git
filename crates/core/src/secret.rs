//! Secrets are never stored in configuration files, only referenced. The access token of the
//! server is configured with `forge.token`:
//!
//! * `auto` (default): the environment variable of the profile (`RUDI_FORGE_TOKEN`), then the
//!   token stored for the server with git's credential helper (user of the profile, `rudi-token`),
//! * `env:NAME`: environment variable `NAME`,
//! * `credential`: git's credential helper, the credentials used for git itself,
//! * `credential:<user>`: git's credential helper, the entry of `<user>`,
//! * `none`: no token.
//!
//! [`fill`], [`store_as`] and [`forget_as`] keep other secrets the same way (e.g. the API key of a
//! translation service). On Windows git's credential helper (Git Credential Manager) keeps them in
//! the Windows Credential Manager.

use crate::git::Git;
use crate::host::Host;
use crate::i18n::t;
use crate::profile::Profile;
use crate::{Error, Result, tf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenRef {
    Auto,
    Env(String),
    Credential(Option<String>),
    None,
}

impl TokenRef {
    pub fn parse(s: &str) -> Result<TokenRef> {
        let s = s.trim();
        let (kind, arg) = match s.split_once(':') {
            Some((k, a)) => (k.trim().to_ascii_lowercase(), Some(a.trim())),
            None => (s.to_ascii_lowercase(), None),
        };
        match (kind.as_str(), arg) {
            ("auto" | "", None) => Ok(TokenRef::Auto),
            ("none", None) => Ok(TokenRef::None),
            ("env", Some(v)) if !v.is_empty() => Ok(TokenRef::Env(v.to_string())),
            ("credential" | "git-credential", None) => Ok(TokenRef::Credential(None)),
            ("credential" | "git-credential", Some(u)) if !u.is_empty() => Ok(TokenRef::Credential(Some(u.to_string()))),
            _ => {
                let shown: String = if s.chars().count() > 12 { format!("{}…", s.chars().take(6).collect::<String>()) } else { s.to_string() };
                Err(Error::Config(tf!(
                    "Invalid token reference \"{value}\" (allowed: auto, env:NAME, credential, credential:USER, none). Never put the token itself into a configuration file.",
                    value = shown
                )))
            }
        }
    }
}

/// `protocol=…`/`host=…` lines of a server URL for `git credential`.
fn credential_request(url: &str, user: Option<&str>) -> String {
    let (protocol, rest) = url.split_once("://").unwrap_or(("https", url));
    let host = rest.split('/').next().unwrap_or(rest);
    let mut s = format!("protocol={protocol}\nhost={host}\n");
    if let Some(u) = user {
        s.push_str(&format!("username={u}\n"));
    }
    s.push('\n');
    s
}

async fn credential_fill<H: Host>(git: &Git<H>, url: &str, user: Option<&str>) -> Option<String> {
    let out = git.query_input(&["credential", "fill"], &credential_request(url, user)).await.ok()?;
    out.lines().find_map(|l| l.strip_prefix("password=")).map(str::to_string).filter(|p| !p.is_empty())
}

/// The secret stored with git's credential helper for `user` at `url`.
pub async fn fill<H: Host>(git: &Git<H>, url: &str, user: &str) -> Option<String> {
    credential_fill(git, url, Some(user)).await
}

/// Stores `secret` for `user` at `url` with git's credential helper and checks it can be read
/// back; `env` names the environment variable to use instead when git has no credential helper.
pub async fn store_as<H: Host>(git: &Git<H>, url: &str, user: &str, secret: &str, env: &str) -> Result<()> {
    let secret = secret.trim();
    if secret.is_empty() || secret.contains(['\n', '\r']) {
        return Err(Error::Config(t("Invalid access token")));
    }
    let mut req = credential_request(url, Some(user));
    req.pop();
    req.push_str(&format!("password={secret}\n\n"));
    git.query_input(&["credential", "approve"], &req).await?;
    if credential_fill(git, url, Some(user)).await.as_deref() != Some(secret) {
        return Err(Error::Config(tf!(
            "The token could not be stored: git has no credential helper (git config --global credential.helper manager) - alternatively set the environment variable {env}.",
            env = env
        )));
    }
    Ok(())
}

/// Removes the secret stored for `user` at `url`.
pub async fn forget_as<H: Host>(git: &Git<H>, url: &str, user: &str) -> Result<()> {
    git.query_input(&["credential", "reject"], &credential_request(url, Some(user))).await.map(|_| ())
}

/// Resolves a token reference for the server at `url`.
pub async fn resolve<H: Host>(r: &TokenRef, git: &Git<H>, url: &str, profile: &Profile) -> Option<String> {
    let env = |name: &str| git.host().env(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    match r {
        TokenRef::Auto => match env(&profile.token_env) {
            Some(t) => Some(t),
            None => credential_fill(git, url, Some(&profile.credential_user)).await,
        },
        TokenRef::Env(name) => env(name),
        TokenRef::Credential(user) => credential_fill(git, url, user.as_deref()).await,
        TokenRef::None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_references() {
        assert_eq!(TokenRef::parse("auto").unwrap(), TokenRef::Auto);
        assert_eq!(TokenRef::parse("env:GL_TOKEN").unwrap(), TokenRef::Env("GL_TOKEN".into()));
        assert_eq!(TokenRef::parse("credential").unwrap(), TokenRef::Credential(None));
        assert_eq!(TokenRef::parse("credential:bot").unwrap(), TokenRef::Credential(Some("bot".into())));
        assert_eq!(TokenRef::parse("NONE").unwrap(), TokenRef::None);
        let err = TokenRef::parse("glpat-0123456789abcdef").unwrap_err().to_string();
        assert!(!err.contains("0123456789abcdef"), "the secret is not echoed: {err}");
        assert!(TokenRef::parse("env:").is_err());
    }

    #[test]
    fn auto_uses_the_profiles_environment_variable() {
        let host = crate::testing::FakeHost::default();
        host.set_env("RUDI_FORGE_TOKEN", "rudi-secret");
        let git = Git::new(host, "/w");
        let mut susi = Profile::rudi();
        susi.token_env = "SUSI_FORGE_TOKEN".into();
        let resolve = |p: &Profile| pollster::block_on(resolve(&TokenRef::Auto, &git, "https://gitlab.example.com", p));
        assert_eq!(resolve(&Profile::rudi()).as_deref(), Some("rudi-secret"));
        // Not Rudi's variable; the credential helper needs git, which the fake host lacks.
        assert_eq!(resolve(&susi), None);
        git.host().set_env("SUSI_FORGE_TOKEN", "susi-secret");
        assert_eq!(resolve(&susi).as_deref(), Some("susi-secret"));
    }

    #[test]
    fn credential_requests() {
        assert_eq!(credential_request("https://gitlab.example.com:8443/x", Some("u")), "protocol=https\nhost=gitlab.example.com:8443\nusername=u\n\n");
        assert_eq!(credential_request("http://h", None), "protocol=http\nhost=h\n\n");
    }
}
