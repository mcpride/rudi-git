# Concept: named workflows

Status: implemented ([selection.rs](../crates/core/src/selection.rs),
[config.rs](../crates/core/src/config.rs)). The VS Code extension does not exist yet.

## Idea

For a person who is not a developer, every workflow is the same: **create a branch for the
changes, then merge it back into the branch it started from.** Only that base branch changes
with the phase of the project, e.g. `develop` during development and a release candidate branch
like `rc/2.4` during the release phase (git-flow). Sometimes other details differ as well: the
branch pattern, the reviewers or the content.

So the configuration stays as it is: it is the **standard workflow**, without a name, and it
always applies. Named workflows can be added; each one **overrides only some settings** of the
standard workflow. The user picks one in a selection box, and Rudi uses the standard
configuration with these settings on top.

## File format

```toml
# The standard workflow: today's configuration, unchanged.
[forge]
provider = "gitlab"

[git]
default_branch = "develop"
branch_pattern = "changes/{user}/{date}"

[content]
paths = ["docs", "i18n"]

[publish]
reviewers = ["anna"]

# Named workflows: only what differs from the standard workflow.
[workflows.rc]
label = "Release 2.4 – fixes only"
description = "Only fixes for the release. New content goes into the standard workflow."
git.default_branch = "rc/2.4"
publish.reviewers = ["group/release-team"]

[workflows.translations]
label = "Translations"
git.branch_pattern = "l10n/{user}/{date}"
content.paths = ["i18n"]
```

- The base branch (`git.default_branch`) is both the starting point and the target of the merge
  request: `publish.target_branch` is empty by default and therefore follows it. So for the
  git-flow phases a named workflow usually contains just one line. If the standard workflow has a
  `publish.target_branch`, a named workflow with its own base branch does not inherit it.
- `standard` is reserved: it names the standard workflow on the command line.
- `label` and `description` are for the selection box; `hidden = true` keeps a workflow in the
  file without offering it (e.g. after the release).
- Files without `[workflows]` work as before; the selection box only appears when there is at
  least one named workflow. The standard workflow is shown as "Standard" (translatable), or
  under a top-level `label`.
- Every named workflow is validated when the configuration is loaded, so a mistake shows up
  right away, not only once someone selects that workflow.

## Order of the settings

1. The profile's defaults, the user's file, the repository file: merged as today. This is the
   standard workflow.
2. The selected named workflow from these files, on top of it (same deep merge).
3. The working copy file `.git/rudi/local.toml`. Personal settings always win.

## Selecting a workflow

- **Per working copy.** The selection is stored in the working copy file
  (`workflow = "rc"`). Without a selection, the standard workflow applies, or the one the program
  prefers (see [below](#for-programs-that-use-the-library-susi)); Rudi prefers none.
- **The branch tells the workflow.** On a personal branch, the merge request has to go back to
  the base branch the branch was created from. The workflow is therefore remembered with the
  branch (in the git directory, like the merge request cache) and shown with the status, even
  if another one is selected in the meantime. Without that information, a workflow whose branch
  pattern matches the branch is used, and otherwise the standard workflow.
- **A base branch tells the workflow, too.** Someone edits files on `develop`, selects the
  release workflow and saves: these changes started from `develop`, so they still belong to the
  standard workflow. Otherwise all new commits of `develop` would end up in the release. The
  status names both workflows until the next "get latest version".
- **Switching keeps everything.** Switching only changes settings. The current branch and
  unsaved changes stay. The next "get latest version" checks out the new base branch with the
  usual backups (stash, backup refs).
- **Changing phases for everyone.** A release manager either adds a named workflow for the
  release (everyone chooses it themselves) or changes the base branch of the standard workflow
  on the main branch (everyone follows with their next "get latest version").
- **A workflow that disappears.** If the selected workflow is no longer in the file, the
  standard workflow applies and the status shows a warning.
- **A base branch that does not know the workflow.** The configuration is read from the branch that
  is checked out. If `[workflows.rc]` was only added to `develop` after `rc/2.4` was created, the
  settings of the standard workflow apply on `rc/2.4`, with a warning; the base branch is
  remembered and stays the target. To get the other settings too, add the workflow to the
  configuration of the release branch as well.

## API and front ends

- New method `workflows` → `[{ id, label, description, base_branch, selected }]` (the standard workflow
  with `id: null`), and `select_workflow { dir, id }` (`null` = back to the standard workflow).
- The other methods take an optional `workflow` parameter that overrides the selection for one
  call (CLI: `rudi-cli --workflow rc get`). Saving and asking for a review are refused when the
  current branch belongs to another workflow.
- The command line lists and selects workflows with `rudi-cli workflow [<id>]`, the MCP server has
  the tools `workflows` and `select_workflow`.
- `RepoInfo` and `Status` include the active workflow (`id`, `label`) and its base branch, `Status`
  also the selected one (`next_workflow`) when "get latest version" will switch to it.
- GUI: the selection box sits in the header next to the repository. The VS Code extension shows
  it in the status bar.
- Naming in the code: the type for a working copy with its settings is `WorkingCopy` (formerly
  `Workflow`), so "workflow" only means the settings.

## For programs that use the library (Susi)

A `Profile` can bring named workflows in its defaults (e.g. "Translations"). The repository can
override them or add more. Placeholders of the program (`{project}`) work in every workflow.

`Profile::preferred_workflow` names the workflow that applies until the user chooses one (Susi:
`translations`). So the order is:

1. the workflow the user chose for this working copy,
2. the preferred workflow, if it is configured and not hidden,
3. the standard workflow.

- With a preferred workflow, choosing the standard one is a choice, too. It is stored as
  `workflow = "standard"`; without the key, nothing was chosen.
- A preferred workflow that is missing or hidden is no mistake: there is no warning.
- It only replaces a missing selection. Branches keep their workflow as described above, so changes
  that started in the standard workflow can still be saved.
- On its own base branch it also applies when the configuration there does not know it yet.
  Otherwise "get latest version" would switch back and forth between the two base branches.

## Decisions

- **No commits to a base branch.** Creating a personal branch remains the default behaviour. It
  also applies to the base branches of all other workflows: they are never treated as a personal
  branch.
- **No expiry date** (`until = "…"`): a release workflow is set to `hidden` by hand.
- **A missing base branch is reported.** The status warns when the configured base branch of the
  current or the selected workflow does not exist on the server (any more).
