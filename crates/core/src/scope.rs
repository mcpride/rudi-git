//! Which changed files the workflow saves: the *content*.
//!
//! The content is given by patterns (`[content]` in the configuration) and, optionally, by a list
//! of files that the program determines itself (a translation tool: the files of its project, see
//! [`crate::WorkingCopy::set_content_files`]):
//!
//! * without a list, the content is every file matching `paths` (all files when `paths` is empty);
//! * with a list, the content is the listed files plus the files matching `paths`;
//! * files matching `exclude` and the configuration files (`.config/rudi.toml`) never belong to it.
//!
//! Patterns are relative to the working copy root and use `/`:
//!
//! * `*` matches within one path segment, `?` one character, `**` any number of segments;
//! * a pattern without `/` matches at any depth (`*.md`, `images`), like in `.gitignore`;
//! * a leading `/` anchors a pattern at the root (`/README.md`);
//! * a pattern matching a folder matches everything below it (`docs`, `docs/`).
//!
//! Matching ignores ASCII case, because working copies on Windows and macOS usually do.

use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    /// Configuration files relative to the root (lower case, with `/`).
    config_files: Vec<String>,
    include: Vec<Vec<String>>,
    exclude: Vec<Vec<String>>,
    /// Files given by the program (lower case).
    files: Option<HashSet<String>>,
}

/// Pattern split into lower-case segments (`**/` in front of patterns without `/`).
fn compile(pattern: &str) -> Option<Vec<String>> {
    let p = pattern.trim().replace('\\', "/");
    let anchored = p.starts_with('/');
    let p = p.trim_matches('/');
    if p.is_empty() {
        return None;
    }
    let mut segments: Vec<String> = Vec::new();
    if !anchored && !p.contains('/') {
        segments.push("**".into());
    }
    segments.extend(p.split('/').filter(|s| !s.is_empty() && *s != ".").map(str::to_ascii_lowercase));
    Some(segments)
}

/// One segment with `*` and `?`.
pub(crate) fn segment_matches(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some(b'*'), _) => segment_matches(&pattern[1..], name) || (!name.is_empty() && segment_matches(pattern, &name[1..])),
        (Some(b'?'), Some(_)) => segment_matches(&pattern[1..], &name[1..]),
        (Some(p), Some(n)) if p == n => segment_matches(&pattern[1..], &name[1..]),
        _ => false,
    }
}

fn segments_match(pattern: &[String], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((first, rest)) if first == "**" => (0..=path.len()).any(|skip| segments_match(rest, &path[skip..])),
        Some((first, rest)) => path.split_first().is_some_and(|(name, tail)| segment_matches(first.as_bytes(), name.as_bytes()) && segments_match(rest, tail)),
    }
}

/// The pattern matches the path or one of its folders.
fn matches(pattern: &[String], lower_path: &str) -> bool {
    let parts: Vec<&str> = lower_path.split('/').filter(|s| !s.is_empty()).collect();
    (1..=parts.len()).any(|n| segments_match(pattern, &parts[..n]))
}

impl Scope {
    /// Content given by patterns; `config_files` are the configuration files (`.config/rudi.toml`).
    pub fn new(config_files: &[String], include: &[String], exclude: &[String]) -> Self {
        Self {
            config_files: config_files.iter().map(|f| normalize(f)).filter(|f| !f.is_empty()).collect(),
            include: include.iter().filter_map(|p| compile(p)).collect(),
            exclude: exclude.iter().filter_map(|p| compile(p)).collect(),
            files: None,
        }
    }

    /// Adds files given by the program (working copy paths with `/`): the content is then these
    /// files plus the files matching the patterns.
    pub fn with_files(mut self, files: impl IntoIterator<Item = String>) -> Self {
        self.files = Some(files.into_iter().map(|f| normalize(&f)).collect());
        self
    }

    /// Whether a changed file (working copy path) belongs to the content.
    pub fn contains(&self, path: &str) -> bool {
        let lower = normalize(path);
        if self.config_files.contains(&lower) || self.exclude.iter().any(|p| matches(p, &lower)) {
            return false;
        }
        match &self.files {
            Some(files) => files.contains(&lower) || self.include.iter().any(|p| matches(p, &lower)),
            None => self.include.is_empty() || self.include.iter().any(|p| matches(p, &lower)),
        }
    }

    /// Whether a path is one of the configuration files.
    pub fn is_config(&self, path: &str) -> bool {
        self.config_files.contains(&normalize(path))
    }
}

/// Working copy path in lower case with `/`, without leading or trailing `/`.
fn normalize(path: &str) -> String {
    path.trim().replace('\\', "/").trim_matches('/').to_ascii_lowercase()
}

/// `path` as a working copy path (relative to `root`, with `/`), lexically, with `.` and `..`
/// resolved; `None` outside of the working copy. Compares ASCII case-insensitively and ignores
/// the `\\?\` prefix of Windows paths.
pub fn relative_path(path: &Path, root: &Path) -> Option<String> {
    fn parts(p: &Path) -> Option<Vec<String>> {
        let s = p.to_string_lossy().replace('\\', "/");
        let s = match s.strip_prefix("//?/") {
            Some(rest) => rest.strip_prefix("UNC/").map_or_else(|| rest.to_string(), |unc| format!("//{unc}")),
            None => s,
        };
        let mut out: Vec<String> = Vec::new();
        for (i, part) in s.split('/').enumerate() {
            match part {
                "" if i > 0 => {}
                "." => {}
                ".." => {
                    out.pop()?;
                }
                p => out.push(p.to_string()),
            }
        }
        Some(out)
    }
    let (path, root) = (parts(path)?, parts(root)?);
    if path.len() <= root.len() || !root.iter().zip(&path).all(|(a, b)| a.eq_ignore_ascii_case(b)) {
        return None;
    }
    Some(path[root.len()..].join("/"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn scope(include: &[&str], exclude: &[&str]) -> Scope {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        Scope::new(&[".config/rudi.toml".into()], &s(include), &s(exclude))
    }

    #[test]
    fn everything_without_patterns() {
        let s = scope(&[], &[]);
        assert!(s.contains("README.md") && s.contains("src/main.rs"));
        assert!(!s.contains(".config/rudi.toml") && !s.contains(".Config\\Rudi.toml"), "the configuration is never content");
        assert!(s.contains(".config/other.toml") && s.contains(".config/rudi.toml.bak"), "other files in .config are");
    }

    #[test]
    fn folders_and_wildcards() {
        let s = scope(&["docs", "/content/**/*.md", "*.png"], &["docs/drafts/", "**/*.tmp"]);
        assert!(s.contains("docs/index.md") && s.contains("Docs/Sub/x.txt"));
        assert!(s.contains("content/a.md") && s.contains("content/x/y/b.md"));
        assert!(!s.contains("content/a.txt") && !s.contains("other/content/a.md"), "anchored at the root");
        assert!(s.contains("img/deep/logo.PNG"), "without / at any depth, case ignored");
        assert!(!s.contains("docs/drafts/x.md") && !s.contains("docs/a.tmp"));
        assert!(!s.contains("documents/x.md"));
        assert!(!s.contains("src/main.rs"));
    }

    #[test]
    fn single_segment_wildcards() {
        let s = scope(&["i18n/*.json", "data/?/x"], &[]);
        assert!(s.contains("i18n/de.json") && !s.contains("i18n/sub/de.json"));
        assert!(s.contains("data/a/x") && !s.contains("data/ab/x"));
    }

    #[test]
    fn files_of_the_program() {
        let s = Scope::new(&[".susi/workflow.toml".into()], &["docs/i18n".into()], &[]).with_files(["l10n/app.slp".to_string(), "src/Res.de.resx".to_string()]);
        assert!(s.contains("l10n/app.slp") && s.contains("SRC/res.de.resx"));
        assert!(s.contains("docs/i18n/x.md"), "patterns add to the files");
        assert!(!s.contains("README.md"));
        assert!(!s.contains(".susi/workflow.toml") && s.is_config(".susi/workflow.toml"));
        assert!(!Scope::new(&[".susi/workflow.toml".into()], &[], &[]).with_files(Vec::new()).contains("x"), "with files, an empty pattern list adds nothing");
    }

    #[test]
    fn working_copy_paths() {
        let root = Path::new("C:/repo");
        assert_eq!(relative_path(Path::new("C:\\Repo\\l10n\\..\\src\\a.resx"), root).as_deref(), Some("src/a.resx"));
        assert_eq!(relative_path(Path::new("C:/repo/app.slp"), Path::new("C:/repo/")).as_deref(), Some("app.slp"));
        assert_eq!(relative_path(Path::new("C:/other/app.slp"), root), None);
        assert_eq!(relative_path(Path::new("C:/repo"), root), None);
        assert_eq!(relative_path(Path::new("/srv/repo/docs/a.md"), Path::new("/srv/repo")).as_deref(), Some("docs/a.md"));
        assert_eq!(relative_path(Path::new("\\\\?\\C:\\repo\\a.md"), root).as_deref(), Some("a.md"));
        assert_eq!(relative_path(Path::new("\\\\?\\UNC\\srv\\share\\a.md"), Path::new("//srv/share")).as_deref(), Some("a.md"));
    }
}
