//! Commit messages in the form semantic-release reads: a header `type(scope): summary`, an
//! optional body and the footer `BREAKING CHANGE: …`.
//!
//! [`NewCommit`] writes the message of "save changes". [`Squash`] sums up the commits of a branch
//! for the title and the description of a merge request whose commits are combined when merging:
//! the server makes the only commit that remains from these two.

use serde::{Deserialize, Serialize};

/// How a breaking change is marked (`save.breaking_change`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BreakingStyle {
    /// Footer `BREAKING CHANGE: …` (Angular; understood by every preset of semantic-release).
    #[default]
    Footer,
    /// `!` after the type (`feat!: …`, Conventional Commits), and the footer only for a description
    /// of its own. The Angular preset, the default of semantic-release, does not recognize such a
    /// header at all.
    Header,
}

const KEYWORD: &str = "BREAKING CHANGE";

/// Commit types by their weight for the next version, then by their interest for the reader.
const TYPES: [&str; 11] = ["feat", "fix", "perf", "revert", "refactor", "docs", "style", "test", "build", "ci", "chore"];

/// Notes that keep the server from running the pipeline. They are about a single push and must
/// not get into the commit on the target branch: there they would also skip the release.
const SKIP_CI: [&str; 5] = ["[skip ci]", "[ci skip]", "[no ci]", "[skip actions]", "[actions skip]"];

/// The commit "save changes" creates.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewCommit<'a> {
    /// Commit type (`feat`, `fix`, …), empty: none.
    pub kind: &'a str,
    /// The first line becomes the header, further lines belong to the body.
    pub summary: &'a str,
    pub details: &'a str,
    /// Description of the breaking change (empty: the summary), `None`: no breaking change.
    pub breaking: Option<&'a str>,
    pub style: BreakingStyle,
    /// Adds `[skip ci]`, for servers without a push option for it.
    pub skip_ci: bool,
}

impl NewCommit<'_> {
    pub fn message(&self) -> String {
        let kind = self.kind.trim().trim_end_matches(':');
        let (summary, more) = split_header(self.summary);
        let mark = self.breaking.is_some() && self.style == BreakingStyle::Header && !kind.is_empty();
        let mut header = match kind {
            "" => summary.to_string(),
            _ if mark => format!("{}!: {summary}", kind.trim_end_matches('!')),
            _ => format!("{kind}: {summary}"),
        };
        if self.skip_ci {
            header.push_str(" [skip ci]");
        }
        let footer = match self.breaking.map(str::trim) {
            None => String::new(),
            Some("") if mark => String::new(),
            Some("") => footer(summary),
            Some(text) => footer(text),
        };
        paragraphs([header.as_str(), more, self.details, footer.as_str()])
    }
}

fn footer(text: &str) -> String {
    format!("{KEYWORD}: {}", text.trim())
}

/// Joins the texts that are not empty with blank lines.
pub(crate) fn paragraphs<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    let texts: Vec<String> = texts.into_iter().map(|t| t.trim().replace("\r\n", "\n")).filter(|t| !t.is_empty()).collect();
    texts.join("\n\n")
}

fn split_header(message: &str) -> (&str, &str) {
    let message = message.trim();
    let (header, rest) = message.split_once('\n').unwrap_or((message, ""));
    (header.trim(), rest.trim())
}

fn without_skip_ci(message: &str) -> String {
    let mut text = message.to_string();
    for note in SKIP_CI {
        // ASCII lower case keeps the byte positions.
        while let Some(at) = text.to_ascii_lowercase().find(note) {
            text.replace_range(at..at + note.len(), "");
        }
    }
    text
}

/// A header `type(scope)!: subject`.
struct Header<'a> {
    kind: &'a str,
    /// The type with its scope, without `!`.
    prefix: &'a str,
    subject: &'a str,
    breaking: bool,
}

impl<'a> Header<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let (before, subject) = line.trim().split_once(": ")?;
        let prefix = before.strip_suffix('!').unwrap_or(before);
        let kind = match prefix.strip_suffix(')') {
            Some(p) => p.split_once('(')?.0,
            None => prefix,
        };
        let word = !kind.is_empty() && kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let subject = subject.trim();
        (word && !subject.is_empty()).then_some(Self { kind, prefix, subject, breaking: before.ends_with('!') })
    }

    /// Of a merge request title, also while it is a draft.
    fn of_title(title: &'a str) -> Option<Self> {
        Self::parse(title.strip_prefix(DRAFT).unwrap_or(title))
    }

    /// Smaller is more significant.
    fn rank(&self) -> usize {
        TYPES.iter().position(|t| t.eq_ignore_ascii_case(self.kind)).unwrap_or(TYPES.len())
    }
}

/// The text after `BREAKING CHANGE` at the start of a line, found as semantic-release does it
/// (any case, after `*`), so that the same commits count as breaking.
fn breaking_note(line: &str) -> Option<&str> {
    let line = line.trim_start_matches(|c: char| c.is_whitespace() || c == '*' || c == '|');
    let (word, rest) = line.split_at_checked(KEYWORD.len())?;
    let found = word.eq_ignore_ascii_case(KEYWORD) || word.eq_ignore_ascii_case("BREAKING-CHANGE");
    let text = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ':');
    (found && text.len() < rest.len()).then_some(text)
}

/// `Signed-off-by: …`, `Refs: …`: ends the description of a breaking change.
fn is_trailer(line: &str) -> bool {
    let Some((token, _)) = line.split_once(": ") else { return false };
    let known = ["refs", "closes", "fixes"].iter().any(|t| t.eq_ignore_ascii_case(token));
    known || (token.contains('-') && token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

/// The body without the breaking changes, and their descriptions.
fn split_notes(text: &str) -> (String, Vec<String>) {
    let mut body = Vec::new();
    let mut notes: Vec<Vec<&str>> = Vec::new();
    let mut in_note = false;
    for line in text.lines() {
        if let Some(note) = breaking_note(line) {
            notes.push(vec![note]);
            in_note = true;
            continue;
        }
        in_note = in_note && !is_trailer(line);
        match notes.last_mut() {
            Some(note) if in_note => note.push(line),
            _ => body.push(line),
        }
    }
    let notes = notes.into_iter().map(|n| n.join("\n").trim().to_string()).collect();
    (body.join("\n").trim().to_string(), notes)
}

fn push_unique(list: &mut Vec<String>, text: &str) {
    if !text.is_empty() && !list.iter().any(|known| known.eq_ignore_ascii_case(text)) {
        list.push(text.to_string());
    }
}

/// The commits of a branch, summed up for the one commit that remains after a squash merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Squash {
    /// Header of the first commit with the most significant type; `None` without any type.
    title: Option<String>,
    rank: usize,
    breaking: bool,
    /// `!` in the title marks the breaking change.
    marked: bool,
    /// The different headers (for a single one: its details), then the breaking changes.
    pub description: String,
}

impl Squash {
    /// Sums up commit messages, the oldest first; `None` without commits.
    pub fn of<'a>(messages: impl IntoIterator<Item = &'a str>, style: BreakingStyle) -> Option<Self> {
        let messages: Vec<String> = messages.into_iter().map(without_skip_ci).filter(|m| !m.trim().is_empty()).collect();
        let commits: Vec<(&str, &str)> = messages.iter().map(|m| split_header(m)).collect();
        let parsed: Vec<Option<Header>> = commits.iter().map(|(header, _)| Header::parse(header)).collect();
        let best = parsed.iter().flatten().min_by_key(|h| h.rank());
        let (mut headers, mut bodies, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        let mut breaking = false;
        for (&(header, rest), parsed) in commits.iter().zip(&parsed) {
            let subject = parsed.as_ref().map_or(header, |h| h.subject);
            let marked = parsed.as_ref().is_some_and(|h| h.breaking);
            let (body, found) = split_notes(rest);
            push_unique(&mut headers, header);
            push_unique(&mut bodies, &body);
            breaking |= marked || !found.is_empty();
            if marked && found.is_empty() && style == BreakingStyle::Footer {
                push_unique(&mut notes, subject);
            }
            for note in &found {
                push_unique(&mut notes, if note.is_empty() { subject } else { note });
            }
        }
        if headers.is_empty() {
            return None;
        }
        let marked = breaking && style == BreakingStyle::Header && best.is_some();
        let list = if headers.len() > 1 { headers.iter().map(|h| format!("- {h}")).collect::<Vec<_>>().join("\n") } else { bodies.join("\n\n") };
        // The breaking changes come last: their description reaches to the end of the message.
        let footers = notes.iter().map(|n| footer(n)).collect::<Vec<_>>().join("\n\n");
        Some(Self {
            title: best.map(|h| format!("{}{}: {}", h.prefix, if marked { "!" } else { "" }, h.subject)),
            rank: best.map_or(usize::MAX, Header::rank),
            breaking,
            marked,
            description: paragraphs([list.as_str(), footers.as_str()]),
        })
    }

    /// Title of the merge request. The `current` one stays (the user may have changed it) as long as
    /// its type still fits the commits. `None`: the commits have no type, any title is right.
    pub fn title(&self, current: Option<&str>) -> Option<String> {
        match (current, &self.title) {
            (Some(current), _) if self.fits(current) => Some(current.to_string()),
            (Some(current), Some(title)) if current.starts_with(DRAFT) => Some(format!("{DRAFT}{title}")),
            (_, title) => title.clone(),
        }
    }

    fn fits(&self, title: &str) -> bool {
        self.title.is_none() || Header::of_title(title).is_some_and(|h| h.rank() <= self.rank && (h.breaking || !self.marked))
    }

    /// Whether a merge request with this title and description tells less than its commits: a less
    /// significant type, or no breaking change. A release tool would choose the wrong version.
    pub fn is_outdated(&self, title: &str, description: &str) -> bool {
        !self.fits(title) || (self.breaking && !marks_breaking(title) && !has_breaking_note(description))
    }
}

/// Prefix of GitLab for a merge request that is not ready yet.
const DRAFT: &str = "Draft: ";

fn marks_breaking(title: &str) -> bool {
    Header::of_title(title).is_some_and(|h| h.breaking)
}

fn has_breaking_note(description: &str) -> bool {
    description.lines().any(|l| breaking_note(l).is_some())
}

/// Whether the breaking change is lost when the server takes only the title for the commit.
pub(crate) fn breaking_only_in_description(title: &str, description: &str) -> bool {
    has_breaking_note(description) && !marks_breaking(title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use BreakingStyle::{Footer, Header as Mark};

    fn squash(messages: &[&str], style: BreakingStyle) -> (String, String) {
        let s = Squash::of(messages.iter().copied(), style).unwrap();
        (s.title(None).unwrap_or_default(), s.description)
    }

    #[test]
    fn messages() {
        let c = NewCommit { kind: "fix", summary: "update", ..Default::default() };
        assert_eq!(c.message(), "fix: update");
        assert_eq!(NewCommit { kind: "", skip_ci: true, ..c }.message(), "update [skip ci]");
        let c = NewCommit { details: "\r\nmore\r\ntext\r\n", ..c };
        assert_eq!(c.message(), "fix: update\n\nmore\ntext");
        assert_eq!(NewCommit { summary: "update\nfurther line", ..c }.message(), "fix: update\n\nfurther line\n\nmore\ntext", "a header is one line");
    }

    #[test]
    fn breaking_changes_in_the_footer_or_header() {
        let c = NewCommit { kind: "feat", summary: "drop v1", breaking: Some(""), ..Default::default() };
        assert_eq!(c.message(), "feat: drop v1\n\nBREAKING CHANGE: drop v1");
        assert_eq!(NewCommit { details: "Details", breaking: Some("use v2"), ..c }.message(), "feat: drop v1\n\nDetails\n\nBREAKING CHANGE: use v2");
        let c = NewCommit { style: Mark, ..c };
        assert_eq!(c.message(), "feat!: drop v1");
        assert_eq!(NewCommit { kind: "feat(api)", breaking: Some("use v2"), ..c }.message(), "feat(api)!: drop v1\n\nBREAKING CHANGE: use v2");
        assert_eq!(NewCommit { kind: "", ..c }.message(), "drop v1\n\nBREAKING CHANGE: drop v1", "without a type there is no place for the mark");
    }

    #[test]
    fn squash_takes_the_most_significant_type() {
        let commits = ["docs: update content", "fix: correct link [skip ci]", "feat(faq): add chapter", "Docs: Update content", "feat: b"];
        let (title, description) = squash(&commits, Footer);
        assert_eq!(title, "feat(faq): add chapter");
        assert_eq!(description, "- docs: update content\n- fix: correct link\n- feat(faq): add chapter\n- feat: b");
        assert_eq!(squash(&["custom: a", "plain text", "chore: b"], Footer).0, "chore: b", "unknown types count less");
        assert_eq!(squash(&["plain", "Merge: "], Footer).0, "", "no type: the configured title stays");
        assert!(Squash::of([" \n"], Footer).is_none());
    }

    #[test]
    fn squash_of_a_single_header_keeps_the_details() {
        assert_eq!(squash(&["fix: a\n\nWhy.\n\nSigned-off-by: Anna"], Footer), ("fix: a".into(), "Why.\n\nSigned-off-by: Anna".into()));
        assert_eq!(squash(&["fix: a\n\nOne", "fix: a", "fix: a\n\nTwo"], Footer).1, "One\n\nTwo");
        assert_eq!(squash(&["fix: a"], Footer).1, "");
    }

    #[test]
    fn squash_keeps_breaking_changes() {
        let commits = ["fix!: remove x", "feat: add y\n\nText\n\nBREAKING CHANGE: use y\nnot x\nRefs: #12"];
        let (title, description) = squash(&commits, Footer);
        assert_eq!(title, "feat: add y");
        assert_eq!(description, "- fix!: remove x\n- feat: add y\n\nBREAKING CHANGE: remove x\n\nBREAKING CHANGE: use y\nnot x");
        let (title, description) = squash(&commits, Mark);
        assert_eq!(title, "feat!: add y");
        assert_eq!(description, "- fix!: remove x\n- feat: add y\n\nBREAKING CHANGE: use y\nnot x", "the list and the title tell the other one");
        assert_eq!(squash(&["fix!: remove x"], Mark), ("fix!: remove x".into(), String::new()));
        assert_eq!(squash(&["no type\n\nBREAKING CHANGE: z"], Mark).1, "BREAKING CHANGE: z");
    }

    #[test]
    fn title_of_an_existing_merge_request() {
        let s = Squash::of(["fix: a", "feat: b"], Footer).unwrap();
        assert_eq!(s.title(Some("feat: my own title")).as_deref(), Some("feat: my own title"));
        assert_eq!(s.title(Some("Draft: feat: mine")).as_deref(), Some("Draft: feat: mine"));
        assert_eq!(s.title(Some("Draft: fix: a")).as_deref(), Some("Draft: feat: b"));
        assert_eq!(s.title(Some("Content updates")).as_deref(), Some("feat: b"));
        assert!(s.is_outdated("fix: a", "") && !s.is_outdated("feat: c", ""));
        let untyped = Squash::of(["a", "b"], Footer).unwrap();
        assert_eq!(untyped.title(Some("Content updates")).as_deref(), Some("Content updates"));

        let breaking = ["feat: b\n\nBREAKING CHANGE: c"];
        let s = Squash::of(breaking, Footer).unwrap();
        assert!(s.is_outdated("feat: b", "Text") && !s.is_outdated("feat: b", "BREAKING CHANGE: other words") && !s.is_outdated("feat!: b", ""));
        let s = Squash::of(breaking, Mark).unwrap();
        assert_eq!(s.title(Some("feat: b")).as_deref(), Some("feat!: b"));
        assert!(breaking_only_in_description("feat: b", "Text\n\nBREAKING CHANGE: c"));
        assert!(!breaking_only_in_description("feat!: b", "BREAKING CHANGE: c") && !breaking_only_in_description("feat: b", "no breaking changes"));
    }
}
