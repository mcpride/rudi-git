# rudi-git-native

Host of the `rudi-git` workflow for desktop programs: git as a process,
HTTP with `ureq` (rustls with the platform's certificates), files with `std::fs`.

```rust,ignore
use rudi_git::{Profile, StatusOptions, WorkingCopy};
use rudi_git_native::{NativeHost, block_on};

// `true`: git may show the sign-in window of Git Credential Manager for fetch and push.
let wf = block_on(WorkingCopy::detect(NativeHost::new(true), dir, &Profile::rudi()))?;
let status = block_on(wf.status(StatusOptions::default()))?;
```

The host is synchronous: call `block_on` on a worker thread in GUI programs.

License: MIT OR Apache-2.0
