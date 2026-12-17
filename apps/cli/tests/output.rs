//! The command line as a program.

use std::process::{Command, Stdio};

/// `rudi-cli config | head -1`: the reader stops early. The program must end quietly instead of
/// panicking. The read end of the pipe is closed before the start, so every write fails.
#[test]
fn closed_output_ends_quietly() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(env!("CARGO_BIN_EXE_rudi-cli"))
        .args(["-C", env!("CARGO_MANIFEST_DIR"), "config"])
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(out.status.success(), "{:?}: {stderr}", out.status);
}
