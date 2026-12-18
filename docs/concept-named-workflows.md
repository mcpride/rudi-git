# Concept: named workflows

Status: idea for a later version, not implemented.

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
  git-flow phases a named workflow usually contains just one line.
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
  (`workflow = "rc"`). Without a selection, the standard workflow applies.
- **The branch tells the workflow.** On a personal branch, the merge request has to go back to
  the base branch the branch was created from. The workflow is therefore remembered with the
  branch (in the git directory, like the merge request cache) and shown with the status, even
  if another one is selected in the meantime. Without that information, a workflow whose branch
  pattern matches the branch is used, and otherwise the standard workflow.
- **Switching keeps everything.** Switching only changes settings. The current branch and
  unsaved changes stay. The next "get latest version" checks out the new base branch with the
  usual backups (stash, backup refs).
- **Changing phases for everyone.** A release manager either adds a named workflow for the
  release (everyone chooses it themselves) or changes the base branch of the standard workflow
  on the main branch (everyone follows with their next "get latest version").
- **A workflow that disappears.** If the selected workflow is no longer in the file, the
  standard workflow applies and the status shows a warning.

## API and front ends

- New method `workflows` → `[{ id, label, description, selected }]` (the standard workflow with
  `id: null`), and `select_workflow { dir, id }` (`null` = back to the standard workflow).
- The other methods take an optional `workflow` parameter that overrides the selection for one
  call (CLI and MCP: `rudi --workflow rc save …`).
- `RepoInfo` and `Status` include the active workflow (`id`, `label`) and its base branch.
- GUI: the selection box sits in the header next to the repository. The VS Code extension shows
  it in the status bar.
- Naming in the code: today the type `Workflow` stands for a working copy with its settings.
  With named workflows it should become `WorkingCopy`, so that "workflow" only means the
  settings.

## For programs that use the library (Susi)

A `Profile` can bring named workflows in its defaults (e.g. "Translations"). The repository can
override them or add more. Placeholders of the program (`{project}`) work in every workflow.

## Open questions

- Should a workflow be able to keep content editors away from its base branch even locally
  (e.g. `main`)? Today the personal branch is created anyway, so nobody commits to the base
  branch directly.
- Should a release workflow expire on its own (`until = "2027-03-31"`) instead of being set to
  `hidden` by hand?
- Should the status warn when the base branch of a workflow no longer exists on the server
  (e.g. after the release)?
