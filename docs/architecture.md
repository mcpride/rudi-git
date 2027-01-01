# Architecture

## Goals

1. One implementation of the workflow for every front end: desktop app, command line, MCP
   server, and later a VS Code extension.
2. The workflow must be able to run as WebAssembly, where it can neither start processes nor open
   network connections itself.
3. The user interface must be reusable in a VS Code webview.

## Overview

```mermaid
flowchart LR
    subgraph fronts["Front ends"]
        ui["ui/ (HTML, JS)"]
        cli["rudi-cli"]
        mcp["rudi-cli mcp (rmcp)"]
    end
    subgraph core["rudi-git"]
        api["api::call(method, params)"]
        wf["WorkingCopy"]
        forge["GitLab / GitHub"]
    end
    host{{"Host trait"}}
    native["rudi-git-native<br/>git process, ureq, std::fs"]
    wasm["rudi-wasm<br/>JavaScript host"]

    ui -- "Tauri invoke" --> gui["rudi (Tauri)"] --> api
    cli --> api
    mcp --> api
    api --> wf --> forge
    wf --> host
    forge --> host
    host --- native
    host --- wasm
```

### `rudi-git`: no I/O

`rudi-git` does not touch the file system, processes or the network. Everything goes through
the `Host` trait ([host.rs](../crates/core/src/host.rs)):

| Method | Used for |
|---|---|
| `git(GitRequest) -> GitOutput` | every git command (`status`, `commit`, `push`, `credential fill`, …) |
| `http(HttpRequest) -> HttpResponse` | GitLab and GitHub REST APIs |
| `read_file`, `write_file`, `remove_file`, `exists` | configuration, merge request cache |
| `env`, `now`, `config_dir` | token variable, branch names, user defaults |

The methods are `async`, because a JavaScript host can only answer with promises. Native hosts
do the work synchronously, so their futures are ready immediately and `pollster::block_on` is
enough; front ends call it on a worker thread (`spawn_blocking`). The futures are not `Send`,
which keeps the trait implementable for `wasm-bindgen` types.

`cargo check -p rudi-git --target wasm32-unknown-unknown` must always succeed.

### The JSON API

[api.rs](../crates/core/src/api.rs) maps method names and JSON parameters to the workflow:
`repo_info`, `status`, `workflows`, `select_workflow`, `versions`, `get_latest`, `save_defaults`,
`save`, `publish_defaults`, `reviewers`, `publish`, `login`, `logout`, `init`, `config`, `clone`,
`trust`, `use_https`. Every answer is a `Reply`:

```json
{ "result": { "state": "modified", "changed": [ { "path": "docs/faq.md", "kind": "modified" } ], "…": "…" },
  "log": [ "git switch -c changes/anna/2026-12-17", "git push -u origin changes/anna/2026-12-17" ] }
{ "error": { "kind": "forge", "message": "GitLab 401: …" }, "log": [] }
```

`log` holds the git commands that changed something (never credentials), shown in the app's
*Protocol* panel. `error.kind` is stable (`git`, `git_not_found`, `not_a_repository`, `untrusted`, `ssh`, `config`,
`forge`, `workflow`, `io`, `invalid_request`), messages are English.

`untrusted` means that the working copy belongs to another user, so git refuses to work with it;
`error.folder` is the folder. After asking the user, a front end calls `trust`, which adds exactly
this folder to `safe.directory` of the user's git configuration, and repeats the request.

`ssh` means that a command failed to connect by SSH; `error.https_url` (after an online `status`:
`https_url`) is the address with HTTPS. After asking the user, a front end calls `use_https`. It
changes the remote only when the server answers by HTTPS. When the host name is unknown (no
network), HTTPS is not offered.

The API is stateless: every call finds the working copy from `dir` again. That costs a few git
calls but keeps front ends simple and never shows stale configuration.

### Front ends

- **Desktop app** (`apps/gui`): Tauri 2 with the system webview (WebView2 on Windows). It has
  one command, `rudi_call(method, params)`, plus the dialog and opener plugins for choosing
  folders and opening links. The window shows `ui/` unchanged.
- **CLI** (`apps/cli`): typed calls of the API functions with readable output; `--json` prints
  the `Reply`, `rudi-cli call <method> <json>` calls any method.
- **MCP** (`crates/mcp`): tools that forward to the API. There is deliberately no login tool:
  tokens must not pass through an agent. There is no tool for `trust` either: whether a folder of
  another user is safe is the user's decision. The same applies to `use_https`.
- **User interface** (`ui/`): ES modules without a build step. `ui/js/backend.js` is the only
  place that knows the environment (Tauri, VS Code webview); `app.js` only calls
  `backend.call(method, params)`. Texts are in `i18n.js` (English, German). Text from the
  repository is always inserted with `textContent`.

## The workflow

The state machine and the git commands come from Susi's workflow, which is now built on `rudi-git`
itself (see [below](#using-rudi-git-in-another-program)):

| State | Condition | Next step |
|---|---|---|
| `up_to_date` | default branch, nothing changed, nothing new | edit, then save |
| `update_available` | default branch behind the server | get latest version |
| `modified` | changed content files or unpushed commits | save changes, or ask for review (see below) |
| `saved` | own branch on the server, no merge request | ask for review |
| `in_review` | open merge request | wait, or save more |
| `published` | merged, or the branch was deleted on the server | get latest version |
| `detached` | a fixed commit is checked out | get latest version |

Changed files never block a review, because the user may want to keep them local (backups,
generated files): `can_review` of the status is true as soon as all commits of the own branch are on
the server and it is not merged yet, also in the state `modified`. Saving stays possible while the
merge request is open; the new commits become part of it.

Commit messages and squashing are in [commit.rs](../crates/core/src/commit.rs). The message a
squash merge creates can only be given to GitLab and GitHub at the moment of merging
(`squash_commit_message`, `commit_message`), and Rudi never merges. So `publish_defaults` puts it
into the title and the description, from which the servers make the commit. An existing title stays
as long as its type fits the commits. `[skip ci]` is removed, because on the target branch it would
skip the release. `status` warns when commits saved later are missing there, `publish` when the
server ignores the description (`Forge::squash_keeps_description`).

Submodules: `git switch` leaves them at the old version. They would be listed as changes, and saving
them would undo the update for everyone. So `get_latest` also runs `git submodule update` for those
that are checked out; with `update_submodules` it adds `--remote`, and newer versions are changes to
save. A submodule with commits that are not on its server is left alone, with a warning.

Named workflows (e.g. for a release phase) override some settings. The selected one is stored in
`.git/rudi/local.toml`; which one applies depends on the current branch
([selection.rs](../crates/core/src/selection.rs)), whose origin is remembered in
`.git/rudi/branches.json`. See [concept-named-workflows.md](concept-named-workflows.md).

Differences to Susi's original workflow:

- **Content scope instead of project files.** Susi saved the files of a translation project;
  Rudi saves the files matched by `[content] paths` (gitignore-like patterns, see
  [scope.rs](../crates/core/src/scope.rs)). Other changes are listed as "other changed files"
  and stay local. The user can also deselect single files before saving.
- **Works without configuration**, with defaults.
- **Clone** is part of the workflow, so nobody needs a git command to get started.
- **Interactive sign-in for git:** for commands that contact the server, the app and the CLI
  allow the sign-in window of Git Credential Manager (`GCM_INTERACTIVE`); the MCP server does
  not. Terminal prompts are always off.
- A token that the server rejects is removed again right after signing in.

Safety rules kept from Susi: nothing is ever lost on *get latest version* (changes go into
`git stash` with the message `rudi backup <time> (<branch>)`, local commits into
`refs/rudi/backup/…`); an uncommitted `.config/rudi.toml` survives; saving to a branch that was
already merged is refused; configuration files are checked for tokens.

## Using `rudi-git` in another program

The workflow is not tied to Rudi's names. A program such as Susi the CAT keeps its existing
repositories, stored tokens and branch names working with these hooks:

| Need | API |
|---|---|
| Configuration in the same file as Rudi (`.config/rudi.toml`), older places as a fallback | `Profile::config_file`, `Profile::fallback_config_files` |
| Own file and folder names, environment variable, credential user, backup names, defaults and `init` template | `Profile` ([profile.rs](../crates/core/src/profile.rs)), passed to `WorkingCopy::detect` and every `api` function |
| A named workflow that applies until the user chooses one, e.g. `translations` | `Profile::preferred_workflow` (see [concept-named-workflows.md](concept-named-workflows.md#for-programs-that-use-the-library-susi)) |
| Settings of the program in the same file (`[review] build = true`) | unknown keys are kept: `Config::value("review.build")`, `Config::to_toml()` |
| Content = the files of the open project | `WorkingCopy::set_content_files(paths)` (plus the `content.paths` patterns), `WorkingCopy::content_path(file)` turns a file path into a working copy path |
| Own placeholders (`{project}`) in branch pattern, commit message, title | `WorkingCopy::set_var("project", …)` |
| Messages in the user's language | `i18n::set_translator(|english| …)`: every message is an English template with named placeholders, filled in after translation |
| Workflow only where a developer prepared it | `WorkingCopy::detect_configured` returns `None` without configuration, without running git |
| Other secrets kept like the access token (API keys) | `secret::fill`, `secret::store_as`, `secret::forget_as` |

```rust
let mut profile = Profile::rudi();
// Reads .config/rudi.toml, and the old .susi/workflow.toml when that does not exist.
profile.fallback_config_files = vec![".susi/workflow.toml".into()];
profile.git_dir_name = "susi".into();
profile.local_file = "workflow.local.toml".into();
profile.token_env = "SUSI_FORGE_TOKEN".into();
profile.credential_user = "susi-token".into();
profile.preferred_workflow = Some("translations".into());
profile.defaults.git.branch_pattern = "l10n/{project}/{user}".into();

if let Some(mut wf) = block_on(WorkingCopy::detect_configured(NativeHost::new(true), &project_dir, &profile))? {
    wf.set_var("project", &project_name);
    let files: Vec<String> = project_files.iter().filter_map(|f| wf.content_path(f)).collect();
    wf.set_content_files(files);
    let status = block_on(wf.status(StatusOptions::default()))?;
}
```

`crates/native/tests/flow.rs` (`profile_of_another_program`) runs this with real git.

A complete example is the crate `crates/workflow` of
[Susi the CAT](https://github.com/mcpride/susi-the-cat): a facade without `async` that opens the
working copy again for every action, with Susi's profile, wording and project files.

## Tests

- Unit tests in `rudi-git` use `testing::FakeHost` (files and canned HTTP answers in memory).
- `crates/native/tests/flow.rs` runs the whole cycle with real git: a bare repository as server,
  a developer clone and an editor clone, a fake forge for the merge requests.

## Possible next steps

- Restore a backup from the app (list `rudi backup` stashes, apply one).
- Show a diff of a changed file; open files in the system's editor.
- Update the personal branch from the default branch when the server has moved on (today the
  reviewer resolves conflicts).
- Installers and signing (`cargo tauri build`), CI for Windows, macOS and Linux.
