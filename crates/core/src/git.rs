//! git commands through the [`Host`].
//!
//! Commands that change something are recorded (without input data such as credentials) so that
//! front ends can show what was done.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::host::{GitRequest, Host};
use crate::{Error, Result};

pub struct Git<H> {
    host: H,
    dir: PathBuf,
    log: Mutex<Vec<String>>,
}

/// One changed path of `git status --porcelain=v2`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Two-letter status code (`XY`), e.g. `.M`, `??`, `D.`, `UU`.
    pub code: String,
    /// Path relative to the working copy root (with `/`).
    pub path: String,
    /// A submodule (other commit checked out, or changes in it).
    pub submodule: bool,
}

#[derive(Clone, Copy)]
struct Mode {
    record: bool,
    network: bool,
}

impl<H: Host> Git<H> {
    pub fn new(host: H, dir: impl Into<PathBuf>) -> Self {
        Self { host, dir: dir.into(), log: Mutex::new(Vec::new()) }
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    /// Gives the host back (after probing a folder).
    pub fn into_host(self) -> H {
        self.host
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    async fn exec(&self, args: &[&str], input: Option<&str>, mode: Mode) -> Result<String> {
        let line = args.join(" ");
        if mode.record
            && let Ok(mut l) = self.log.lock()
        {
            l.push(format!("git {line}"));
        }
        let mut full = vec!["-c".to_string(), "core.quotepath=false".to_string()];
        full.extend(args.iter().map(|a| a.to_string()));
        let request = GitRequest { dir: self.dir.clone(), args: full, input: input.map(str::to_string), network: mode.network };
        let out = self.host.git(request).await?;
        if out.code != 0 {
            let stderr = out.stderr.trim();
            let message = if stderr.is_empty() { out.stdout.trim() } else { stderr };
            return Err(Error::Git { command: line, message: message.to_string() });
        }
        Ok(out.stdout.trim_end().to_string())
    }

    /// Runs a command that changes something and records it.
    pub async fn run(&self, args: &[&str]) -> Result<String> {
        self.exec(args, None, Mode { record: true, network: false }).await
    }

    /// Like [`Git::run`] for commands contacting the server.
    pub async fn run_net(&self, args: &[&str]) -> Result<String> {
        self.exec(args, None, Mode { record: true, network: true }).await
    }

    /// Runs a recorded command with data on stdin (e.g. `--pathspec-from-file=-`).
    pub async fn run_input(&self, args: &[&str], input: &str) -> Result<String> {
        self.exec(args, Some(input), Mode { record: true, network: false }).await
    }

    /// Runs a read-only query (not recorded).
    pub async fn query(&self, args: &[&str]) -> Result<String> {
        self.exec(args, None, Mode { record: false, network: false }).await
    }

    /// Read-only query contacting the server (not recorded).
    pub async fn query_net(&self, args: &[&str]) -> Result<String> {
        self.exec(args, None, Mode { record: false, network: true }).await
    }

    /// Read-only query with data on stdin, not recorded (credentials).
    pub async fn query_input(&self, args: &[&str], input: &str) -> Result<String> {
        self.exec(args, Some(input), Mode { record: false, network: false }).await
    }

    /// Query whose failure just means "no value".
    pub async fn try_query(&self, args: &[&str]) -> Option<String> {
        self.query(args).await.ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    /// Recorded commands since the last call.
    pub fn take_log(&self) -> Vec<String> {
        self.log.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default()
    }

    pub async fn ref_exists(&self, name: &str) -> bool {
        self.query(&["rev-parse", "--verify", "--quiet", name]).await.is_ok()
    }

    /// Current branch, `None` when detached.
    pub async fn current_branch(&self) -> Option<String> {
        self.try_query(&["symbolic-ref", "--short", "-q", "HEAD"]).await
    }

    pub async fn count(&self, range: &str) -> usize {
        self.try_query(&["rev-list", "--count", range]).await.and_then(|s| s.parse().ok()).unwrap_or(0)
    }

    /// Branch, upstream and changes (staged, unstaged, untracked) with a single git call.
    pub async fn snapshot(&self) -> Result<Snapshot> {
        let out = self.query(&["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"]).await?;
        Ok(parse_snapshot(&out))
    }

    /// Whether git knows the user's name and e-mail address (needed for commits).
    pub async fn has_identity(&self) -> bool {
        let out = self.try_query(&["config", "--get-regexp", "^user\\.(name|email)$"]).await.unwrap_or_default();
        out.lines().any(|l| l.starts_with("user.name ")) && out.lines().any(|l| l.starts_with("user.email "))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// `None` when detached.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    /// Commits ahead of/behind the upstream; `None` without upstream or when it no longer exists.
    pub ahead_behind: Option<(usize, usize)>,
    pub changes: Vec<Change>,
}

impl Snapshot {
    /// The upstream branch was removed on the server.
    pub fn upstream_gone(&self) -> bool {
        self.upstream.is_some() && self.ahead_behind.is_none()
    }
}

/// Parses `git status --porcelain=v2 --branch -z`; renames yield the new and the old path.
pub fn parse_snapshot(out: &str) -> Snapshot {
    let mut s = Snapshot::default();
    let mut it = out.split('\0').filter(|e| !e.is_empty());
    while let Some(e) = it.next() {
        let field = |n: usize| e.splitn(n + 1, ' ').nth(n).map(str::to_string);
        let code = e.get(2..4).unwrap_or_default().to_string();
        // `N...` or `S<c><m><u>`.
        let submodule = e.get(5..6) == Some("S");
        if let Some(h) = e.strip_prefix("# branch.head ") {
            s.branch = (h != "(detached)").then(|| h.to_string());
        } else if let Some(u) = e.strip_prefix("# branch.upstream ") {
            s.upstream = Some(u.to_string());
        } else if let Some(ab) = e.strip_prefix("# branch.ab ") {
            let n = |p: &str| ab.split(' ').find_map(|x| x.strip_prefix(p)).and_then(|x| x.parse().ok()).unwrap_or(0);
            s.ahead_behind = Some((n("+"), n("-")));
        } else if let Some(p) = e.strip_prefix("? ") {
            s.changes.push(Change { code: "??".into(), path: p.to_string(), submodule: false });
        } else if e.starts_with("1 ") {
            s.changes.extend(field(8).map(|path| Change { code, path, submodule }));
        } else if e.starts_with("2 ") {
            s.changes.extend(field(9).map(|path| Change { code: code.clone(), path, submodule }));
            s.changes.extend(it.next().map(|old| Change { code: "D.".into(), path: old.to_string(), submodule }));
        } else if e.starts_with("u ") {
            s.changes.extend(field(10).map(|path| Change { code, path, submodule }));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_status() {
        let out = "# branch.oid 1234\0# branch.head rudi/anna\0# branch.upstream origin/rudi/anna\0# branch.ab +2 -1\0\
            1 .M N... 100644 100644 100644 aaa bbb docs/my page.md\0? docs/new.md\0\
            2 R. N... 100644 100644 100644 aaa bbb R100 new.md\0old.md\0\
            1 .M SC.. 160000 160000 160000 aaa aaa S lib\0";
        let s = parse_snapshot(out);
        let paths: Vec<&str> = s.changes.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["docs/my page.md", "docs/new.md", "new.md", "old.md", "S lib"]);
        assert_eq!(s.changes.iter().map(|c| c.submodule).collect::<Vec<_>>(), [false, false, false, false, true]);
        let codes: Vec<&str> = s.changes.iter().map(|c| c.code.as_str()).collect();
        assert_eq!(codes, [".M", "??", "R.", "D.", ".M"]);
        assert_eq!((s.branch.as_deref(), s.ahead_behind), (Some("rudi/anna"), Some((2, 1))));
        assert!(!s.upstream_gone());
        let gone = parse_snapshot("# branch.head (detached)\0# branch.upstream origin/x\0");
        assert!(gone.branch.is_none() && gone.upstream_gone());
    }
}
