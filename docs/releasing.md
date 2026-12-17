# Releases

Releases are made by the CI pipeline ([.github/workflows/ci.yml](../.github/workflows/ci.yml)),
the same way as for Susi the CAT:

1. Every push and pull request runs `cargo xtask ci` (rustfmt, clippy, tests) on Windows and
   Linux (macOS is switched off for now, see below), checks the WebAssembly build
   (`cargo xtask wasm`) and packages the crates for crates.io (`cargo xtask package`).
2. On `main`, [semantic-release](https://semantic-release.gitbook.io/) derives the next version
   from the commit messages since the last `v*` tag
   ([Conventional Commits](https://www.conventionalcommits.org/)): `fix:` gives a patch version,
   `feat:` a minor version, `feat!:` or `BREAKING CHANGE:` a major version. `chore:`, `docs:`,
   `test:` and `ci:` make no release. It updates `CHANGELOG.md`, `Cargo.toml` and `Cargo.lock`
   (`cargo xtask set-version`), commits them as `chore(release): x.y.z [skip ci]`, tags `vx.y.z`
   and creates a draft GitHub release.
3. The tagged commit is built for Windows x64 and Linux x64 (`cargo xtask dist`,
   `cargo xtask sbom`). The archives `rudi-x.y.z-<target>` contain `rudi` (desktop app) and
   `rudi-cli` (command line and MCP server); each one gets a SHA-256 file and a CycloneDX SBOM per
   program.
4. Once all archives are attached, the GitHub release is published, and then `rudi-git` and
   `rudi-git-native` are published on crates.io in the same version.

**macOS** is commented out in the test and build matrix of `ci.yml`, because the macOS
runners were often unavailable or cancelled. To switch it back on, remove the `#` in front of
the two `macos` entries.

Everything runs locally as well: `cargo xtask ci`, `cargo xtask dist`, and
`npm ci && npx semantic-release --dry-run --no-ci` to see the next version.

## Setting up the repository

- **Settings › Actions › General › Workflow permissions:** "Read and write permissions". The
  release job commits and tags with `GITHUB_TOKEN`. If `main` is protected, GitHub Actions must
  be allowed to push to it.
- **The first version:** without a `v*` tag, semantic-release starts at 1.0.0. To start at 0.x
  instead, tag the first commit with `v0.1.0` and push the tag. The first `feat:` commit then
  becomes 0.2.0, and a `fix:` commit 0.1.1.
- `Cargo.toml` › `[workspace.package]` › `repository` is the address of the repository
  (crates.io links to it).

## crates.io

The pipeline publishes with **Trusted Publishing**: GitHub Actions identifies itself to crates.io
and gets a short-lived token, so no token is stored in the repository. crates.io only offers this
for crates that already exist, so the first version is published once with an API token.

1. **Account:** sign in at <https://crates.io> with GitHub and verify the e-mail address under
   *Account Settings*. Without a verified address, crates.io refuses to publish.
2. **Token for the first version:** under *Account Settings › API Tokens › New Token*, choose a
   short expiry (e.g. 7 days), the scopes `publish-new` and `publish-update`, and the crates
   `rudi-git` and `rudi-git-native`. In the GitHub repository, store it under
   *Settings › Secrets and variables › Actions* as the secret **`CARGO_REGISTRY_TOKEN`**.
3. **First release:** push a `feat:` or `fix:` commit to `main`. The job "publish crates" uses
   the secret and creates both crates.
4. **Switch to Trusted Publishing:** on crates.io, open each crate (`rudi-git`,
   `rudi-git-native`), go to *Settings › Trusted Publishing › Add* and enter GitHub, the owner and
   name of the repository, the workflow `ci.yml` and the environment `crates-io`. Then delete the
   secret `CARGO_REGISTRY_TOKEN` in GitHub and revoke the token on crates.io. From now on the job
   gets its token from crates.io itself.

The job runs in the GitHub environment `crates-io`. Under *Settings › Environments* you can, for
example, require an approval before anything is published. Published versions cannot be deleted,
only *yanked* (`cargo yank`). A re-run of the job skips crates whose version is already on
crates.io.

Instead of steps 2–3, the first version can also be published from your own computer:
`cargo login`, then `cargo publish -p rudi-git -p rudi-git-native` on the checked-out release
tag.
