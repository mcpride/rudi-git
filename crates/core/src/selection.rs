//! Which workflow applies: the one the user selected, or the one the current branch belongs to.
//!
//! The selection says where "get latest version" goes next. The current branch decides which
//! settings apply until then: changes have to go back to the base branch they started from, so a
//! personal branch keeps its workflow, and so do changes made on the base branch of another
//! workflow.

use serde::{Deserialize, Serialize};

use crate::config::{Config, Settings};
use crate::i18n::t;
use crate::scope::segment_matches;

/// A workflow with its settings; `config.git.default_branch` is its base branch.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Choice {
    /// `None`: the standard workflow.
    pub id: Option<String>,
    pub label: String,
    pub config: Config,
}

/// A workflow for front ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkflowInfo {
    /// `None`: the standard workflow.
    pub id: Option<String>,
    pub label: String,
    /// New branches start here and merge requests go back to it.
    pub base_branch: String,
}

/// An entry of the selection box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkflowItem {
    /// `None`: the standard workflow.
    pub id: Option<String>,
    pub label: String,
    pub description: String,
    /// New branches start here and merge requests go back to it.
    pub base_branch: String,
    /// "Get latest version" uses this workflow: chosen by the user, or preferred by the program.
    pub selected: bool,
}

/// Where a local branch comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Origin {
    pub workflow: Option<String>,
    pub base: String,
}

impl Choice {
    pub fn standard(config: &Config) -> Self {
        let label = if config.label.trim().is_empty() { t("Standard") } else { config.label.trim().to_string() };
        Self { id: None, label, config: config.clone() }
    }

    pub fn base(&self) -> &str {
        self.config.git.default_branch.trim()
    }

    fn with_base(mut self, base: &str) -> Self {
        self.config.git.default_branch = base.to_string();
        self
    }
}

/// All workflows, the standard one first. `default_branch` is the base branch of those without a
/// configured one.
pub(crate) fn choices(settings: &Settings, default_branch: &str) -> Vec<Choice> {
    let named = settings.named.iter().map(|n| Choice { id: Some(n.id.clone()), label: n.label.clone(), config: n.config.clone() });
    std::iter::once(Choice::standard(&settings.standard)).chain(named).map(|c| if c.base().is_empty() { c.with_base(default_branch) } else { c }).collect()
}

/// The workflow a branch was created in, with the base branch of that time. A workflow that is no
/// longer configured has the settings of the standard one.
fn of_origin(choices: &[Choice], origin: &Origin) -> Option<Choice> {
    let known = choices.iter().find(|c| c.id == origin.workflow).cloned();
    let choice = known.or_else(|| {
        let id = origin.workflow.clone()?;
        Some(Choice { label: id.clone(), id: Some(id), config: choices.first()?.config.clone() })
    })?;
    Some(choice.with_base(&origin.base))
}

/// The program's preferred workflow `id`, for a working copy without a choice of the user: `None` if
/// it is not configured or hidden. While its own base branch has an older configuration that does
/// not know it, it still applies there; otherwise "get latest version" would switch back and forth.
pub(crate) fn preferred(settings: &Settings, choices: &[Choice], id: &str, origin: Option<&Origin>) -> Option<String> {
    let applies = match settings.named.iter().find(|n| n.id == id) {
        Some(n) => !n.hidden,
        None => origin.is_some_and(|o| o.workflow.as_deref() == Some(id) && choices.first().is_some_and(|c| c.base() != o.base)),
    };
    applies.then(|| id.to_string())
}

/// The selected workflow. One that is no longer configured is replaced by the standard workflow,
/// except on a branch that still belongs to it (its base branch can have an older configuration).
pub(crate) fn selected(choices: &[Choice], id: Option<&str>, origin: Option<&Origin>) -> Option<Choice> {
    if let Some(c) = choices.iter().find(|c| c.id.as_deref() == id) {
        return Some(c.clone());
    }
    match origin.filter(|o| o.workflow.as_deref() == id) {
        Some(o) => of_origin(choices, o),
        None => choices.first().cloned(),
    }
}

/// The workflow that applies on `branch` (`None`: a fixed version). `requested`: the selection was
/// given for this call, so it also applies to a branch of unknown origin.
pub(crate) fn active(choices: &[Choice], selected: &Choice, branch: Option<&str>, origin: Option<&Origin>, requested: bool) -> Choice {
    let Some(branch) = branch.filter(|b| *b != selected.base()) else { return selected.clone() };
    let known = origin.and_then(|o| of_origin(choices, o)).or_else(|| choices.iter().find(|c| c.base() == branch).cloned());
    if let Some(c) = known {
        return c;
    }
    if requested {
        return selected.clone();
    }
    // The most specific pattern; the standard workflow comes first and wins with equal ones.
    let mut best: Option<(usize, &Choice)> = None;
    for c in choices {
        if let Some(n) = pattern_match(&c.config.git.branch_pattern, branch)
            && best.is_none_or(|(b, _)| n > b)
        {
            best = Some((n, c));
        }
    }
    best.map(|(_, c)| c).or(choices.first()).unwrap_or(selected).clone()
}

/// Whether a branch name can come from a pattern (`l10n/{user}/{date}`): the number of fixed
/// characters that match.
fn pattern_match(pattern: &str, branch: &str) -> Option<usize> {
    let parts = |s: &str| s.split('/').filter(|p| !p.is_empty()).map(str::to_lowercase).collect::<Vec<_>>();
    let (pattern, branch) = (parts(pattern), parts(branch));
    if pattern.len() != branch.len() {
        return None;
    }
    let last = pattern.len().checked_sub(1)?;
    let mut fixed = 0;
    for (i, (p, b)) in pattern.iter().zip(&branch).enumerate() {
        let mut glob = String::new();
        let mut rest = p.as_str();
        while let Some((before, after)) = rest.split_once('{') {
            let Some((_, after)) = after.split_once('}') else { break };
            glob.push_str(before);
            glob.push('*');
            rest = after;
        }
        glob.push_str(rest);
        fixed += glob.chars().filter(|c| *c != '*').count();
        // A number makes the name unique: `changes/anna/2026-12-18-2`.
        let numbered = || b.rsplit_once('-').is_some_and(|(b, n)| n.parse::<u32>().is_ok() && segment_matches(glob.as_bytes(), b.as_bytes()));
        if !segment_matches(glob.as_bytes(), b.as_bytes()) && !(i == last && numbered()) {
            return None;
        }
    }
    Some(fixed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: Option<&str>, base: &str, pattern: &str) -> Choice {
        let mut config = Config::default();
        config.git.default_branch = base.into();
        config.git.branch_pattern = pattern.into();
        Choice { id: id.map(Into::into), label: id.unwrap_or("Standard").into(), config }
    }

    fn all() -> Vec<Choice> {
        vec![
            choice(None, "develop", "changes/{user}/{date}"),
            choice(Some("rc"), "rc/2.4", "changes/{user}/{date}"),
            choice(Some("l10n"), "develop", "l10n/{user}/{date}"),
        ]
    }

    /// Id and base branch of the workflow that applies.
    fn applies(select: Option<&str>, branch: Option<&str>, origin: Option<(Option<&str>, &str)>, requested: bool) -> (Option<String>, String) {
        let all = all();
        let origin = origin.map(|(w, b)| Origin { workflow: w.map(Into::into), base: b.into() });
        let s = selected(&all, select, origin.as_ref()).unwrap();
        let a = active(&all, &s, branch, origin.as_ref(), requested);
        (a.id.clone(), a.base().to_string())
    }

    fn is(id: Option<&str>, base: &str) -> (Option<String>, String) {
        (id.map(Into::into), base.into())
    }

    #[test]
    fn base_branches() {
        assert_eq!(applies(Some("rc"), Some("rc/2.4"), None, false), is(Some("rc"), "rc/2.4"));
        assert_eq!(applies(Some("l10n"), Some("develop"), None, false), is(Some("l10n"), "develop"), "a shared base branch");
        assert_eq!(applies(Some("rc"), None, None, false), is(Some("rc"), "rc/2.4"), "a fixed version");
        // Selected, but not fetched yet: develop must not end up in the release, nor count as a personal branch.
        assert_eq!(applies(Some("rc"), Some("develop"), None, false), is(None, "develop"));
        assert_eq!(applies(Some("rc"), Some("develop"), None, true), is(None, "develop"));
        assert_eq!(applies(None, Some("rc/2.4"), None, false), is(Some("rc"), "rc/2.4"));
    }

    #[test]
    fn personal_branches() {
        let mine = Some("changes/anna/2026-12-18");
        assert_eq!(applies(None, mine, Some((Some("rc"), "rc/2.4")), false), is(Some("rc"), "rc/2.4"), "remembered");
        assert_eq!(applies(None, mine, Some((Some("rc"), "rc/2.3")), false), is(Some("rc"), "rc/2.3"), "back to where it started");
        assert_eq!(applies(Some("rc"), mine, Some((None, "develop")), true), is(None, "develop"));
        assert_eq!(applies(Some("rc"), mine, None, false), is(None, "develop"), "equal patterns: standard");
        assert_eq!(applies(Some("rc"), mine, None, true), is(Some("rc"), "rc/2.4"), "unknown origin, but requested");
        assert_eq!(applies(None, Some("l10n/anna/2026-12-18-2"), None, false), is(Some("l10n"), "develop"));
        assert_eq!(applies(Some("rc"), Some("topic"), None, false), is(None, "develop"));
    }

    #[test]
    fn workflows_that_disappeared() {
        assert_eq!(applies(Some("old"), Some("develop"), None, false), is(None, "develop"));
        // The base branch of the workflow does not know it: never treat it as a personal branch.
        assert_eq!(applies(Some("old"), Some("rc/1"), Some((Some("old"), "rc/1")), false), is(Some("old"), "rc/1"));
        assert_eq!(applies(None, Some("changes/a/b"), Some((Some("old"), "rc/1")), false), is(Some("old"), "rc/1"));
    }

    #[test]
    fn patterns() {
        assert_eq!(pattern_match("l10n/{user}/{date}", "l10n/anna/2026-12-18"), Some(4));
        assert_eq!(pattern_match("Edit/{user}-x", "edit/anna-x-2"), Some(6));
        assert_eq!(pattern_match("l10n/{user}", "l10n/anna/x"), None);
        assert_eq!(pattern_match("a/{user}", "b/anna"), None);
    }
}
