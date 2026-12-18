# rudi-git

The workflow of Rudi (Repository Updates Done Intuitively) as a library: a git
workflow for people who edit content in a repository without knowing git.

- **Get latest version**: sets local changes aside (nothing is lost) and checks out the latest
  version of the default branch.
- **Save changes**: commits the changed content files to a personal branch and pushes it.
- **Ask for review**: creates or updates a GitLab merge request or GitHub pull request.

The crate does no I/O itself: git, HTTP, files and the clock are reached through the `Host`
trait, so it also runs as WebAssembly. Use `rudi-git-native` for desktop programs.

```rust,ignore
use rudi_git::{Profile, StatusOptions, WorkingCopy};
use rudi_git_native::{NativeHost, block_on};

let wf = block_on(WorkingCopy::detect(NativeHost::new(true), dir, &Profile::rudi()))?;
let status = block_on(wf.status(StatusOptions::default()))?;
println!("{}: {}", status.label, status.hint);
```

A `Profile` sets the names of files, folders, environment variables and credentials and the
defaults, so another program can use the workflow under its own names; messages can be
translated with `i18n::set_translator`.

License: MIT OR Apache-2.0
