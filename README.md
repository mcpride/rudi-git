# Rudi – Repository Updates Done Intuitively

Rudi lets people edit content in a git repository without knowing git: writers, translators,
product managers, anyone who changes Markdown, JSON, images or other files that live next to the
code. A developer prepares the repository once; after that, three plain-language steps are enough:

| Step | What happens in git |
|---|---|
| **1 · Get latest version** | `fetch`, local changes go into a backup (`stash`), the default branch is checked out (or another branch, tag or commit); submodules get the version the project uses, or on request their newest one |
| **2 · Save changes** | the changed content files are committed to a personal branch (`changes/<user>/<date>`, or a name of your choice) and pushed |
| **3 · Ask for review** | a merge request (GitLab) or pull request (GitHub) is created or updated, with reviewers |

Rudi always shows the current state in words ("Changes not saved on the server", "In review", …)
and highlights the next step. The idea comes from the git workflow of
Susi the CAT, generalized to any repository.

## Programs

| Program | For |
|---|---|
| `rudi` | desktop app (Tauri): a window with the state, the three steps and the changed files |
| `rudi-cli` | command line: `rudi-cli status`, `rudi-cli get`, `rudi-cli save`, `rudi-cli review`, `rudi-cli login`, … |
| `rudi-cli mcp` | MCP server on stdio, so that AI agents can save and submit their changes the same way |

```text
rudi-cli status                       # state and what to do next
rudi-cli save -m "correct typos in the FAQ" --kind fix
rudi-cli save -m "rename the export format" --kind feat --details "Why and how." --breaking
rudi-cli review --reviewer bob
rudi --json status                # the answer of the JSON API
rudi-cli call repo_info               # any API method
```

An MCP client starts the server with `rudi-cli mcp --repo <folder>`, e.g. for Claude Code:
`claude mcp add rudi -- rudi-cli mcp --repo C:\path\to\repo`.

## Configuration (optional)

Without configuration Rudi works with defaults: every changed file is content, branches are named
`changes/{user}/{date}`, the server is derived from the `origin` remote. `rudi-cli init` writes
`.config/rudi.toml` with all settings; commit it to the default branch. The most important part
is the content scope:

```toml
[content]
paths = ["docs", "*.md", "/i18n/*.json"]   # files Rudi saves; everything else stays local
exclude = ["docs/drafts"]
```

**Named workflows** override some of these settings, e.g. for a release phase. The user chooses one
in the app or with `rudi-cli workflow rc`; changes start from its base branch and go back to it:

```toml
[workflows.rc]
label = "Release 2.4 – fixes only"
git.default_branch = "rc/2.4"
```

See [docs/concept-named-workflows.md](docs/concept-named-workflows.md) for the details.

**Commit messages** follow the form semantic-release reads: the summary is the header (present
tense, not capitalized, no period at the end), the optional details are the body. *Breaking
change* in the app (`--breaking` on the command line) marks incompatible changes:

```toml
[save]
breaking_change = "footer"   # "BREAKING CHANGE: …" at the end (Angular, the default of semantic-release)
                             # or "header": "feat!: …" (Conventional Commits)
```

Only use `header` when the release tool knows it: the default preset of semantic-release
(`angular`) does not recognize `feat!: …` as a feature or as anything else, so there would be no
release at all. It needs the preset `conventionalcommits`.

**Combining the commits (squash).** With `publish.squash = true` only one commit remains after
merging. The server makes it from the title and the description of the merge request, so Rudi
builds both from the saved commits: the title is the header of the first commit with the most
significant type (`feat` before `fix` before the others), the description lists the different
headers and ends with the breaking changes. Both can be edited before asking for the review; when
later changes no longer fit, Rudi says so. A maintainer sets once that the server uses both:

| Server | Setting |
|---|---|
| GitLab | *Settings › Merge requests › Squash commit message template*: `%{title}`, a blank line, `%{description}`. The default is only `%{title}`: a `BREAKING CHANGE` in the description would be lost (Rudi warns about that) |
| GitHub | *Settings › General › Allow squash merging*: "Pull request title and description". GitHub cannot preset squashing for a pull request; the person who merges chooses *Squash and merge* |

Personal overrides go into `.git/rudi/local.toml`, user defaults into
`%APPDATA%\rudi\config.toml` (Linux: `~/.config/rudi/`, macOS: `~/Library/Application Support/rudi/`).

**No SSH connection?** If the remote uses SSH and the server cannot be reached that way (blocked
port, missing key), the app offers to switch this repository to HTTPS; on the command line:
`rudi-cli use-https`. The address is changed only if the server answers by HTTPS.

**Access tokens** never appear in configuration files. `rudi-cli login` (or *Sign in…* in the app)
stores the token with git's credential helper – on Windows in the Windows Credential Manager.
Alternatively set `RUDI_FORGE_TOKEN`. Tokens need the scope `api` (GitLab) or the repository
permissions *Contents* and *Pull requests* (GitHub, fine-grained token).

## Using the workflow in your own program

`rudi-git` (workflow, no I/O) and `rudi-git-native` (desktop host) can be used as libraries. A
`Profile` sets the names of files, folders, environment variables and credentials, the defaults,
placeholders and a preferred workflow; messages can be translated; the content can be the files of an open project.
See [docs/architecture.md](docs/architecture.md#using-rudi-git-in-another-program).

## Building

Requirements: Rust 1.92 or newer, git on the `PATH`; for the app on Windows the WebView2 runtime
(part of Windows 10/11), on Linux the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```text
cargo build --release                       # target/release/: rudi(.exe) = app, rudi-cli(.exe) = command line
cargo xtask ci                              # rustfmt, clippy and all tests, as in CI
cargo xtask dist                            # dist/: rudi(.exe), rudi-cli(.exe), README, CHANGELOG, licenses
cargo run -p rudi-gui -- <folder>           # start the app (rudi) for a working copy
cargo run -p rudi-git-cli -- -C <folder> status   # run the command line (rudi-cli)
```

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`,
`fix:`, `docs:`, …): on `main` they decide the next version. Releases, the archives of the
programs and the crates on crates.io are made by the CI pipeline, see
[docs/releasing.md](docs/releasing.md).

Installers of the app: `cargo install tauri-cli --version "^2"`, then `cargo tauri build` in
`apps/gui`.

The user interface in `ui/` is plain HTML, CSS and JavaScript modules without a build step.

## Structure

```text
folder          package          program    contents
crates/core     rudi-git                    workflow, configuration, GitLab/GitHub, JSON API – no I/O of its own, also builds for wasm32
crates/native   rudi-git-native             host for desktop programs: git process, HTTP (ureq), files
crates/mcp      rudi-mcp                    MCP server (rmcp), started by rudi-cli mcp
crates/wasm     rudi-wasm                   WebAssembly bindings with a JavaScript host (for a VS Code extension)
apps/gui        rudi-gui         rudi       desktop app (Tauri)
apps/cli        rudi-git-cli     rudi-cli   command line and MCP server
xtask/          xtask                       project automation (cargo xtask ci|dist|sbom|set-version …)
ui/                                         web user interface, shared by the app and a future VS Code webview
docs/                                       architecture, releases, concepts
```

See [docs/architecture.md](docs/architecture.md) and [docs/vscode-extension.md](docs/vscode-extension.md).

## License

MIT or Apache-2.0, at your option.
