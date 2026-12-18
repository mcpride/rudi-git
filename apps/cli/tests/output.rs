//! The command line as a program.

use std::path::Path;
use std::process::{Command, Output, Stdio};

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

/// A working copy of another user: the error names the folder, `trust` allows exactly this one.
/// git pretends the other owner, the user's own git configuration is not touched.
/// The system configuration is ignored: CI runners trust every folder there (`safe.directory = *`).
#[test]
fn trusts_a_working_copy_of_another_user() {
    let tmp = tempfile::tempdir().unwrap();
    let global = tmp.path().join("gitconfig");
    std::fs::write(&global, "").unwrap();
    let repo = tmp.path().join("it's a repo");
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    let run = |program: &str, dir: &Path, args: &[&str]| -> Output {
        let mut c = Command::new(program);
        c.arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", &global)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1")
            .env_remove("RUDI_REPO");
        c.stdin(Stdio::null()).output().unwrap()
    };
    assert!(run("git", &repo, &["init", "-q", "-b", "main"]).status.success());
    let rudi = |args: &[&str]| run(env!("CARGO_BIN_EXE_rudi-cli"), &repo.join("docs"), args);

    let reply: serde_json::Value = serde_json::from_slice(&rudi(&["--json", "config"]).stdout).unwrap();
    assert_eq!(reply["error"]["kind"], "untrusted", "{reply}");
    let folder = reply["error"]["folder"].as_str().unwrap().to_string();
    assert!(folder.ends_with("/it's a repo"), "the root, not the opened folder: {folder}");
    assert!(String::from_utf8_lossy(&rudi(&["config"]).stderr).contains("rudi-cli trust"));
    assert_eq!(std::fs::read_to_string(&global).unwrap(), "", "nothing is trusted without being asked");

    for _ in 0..2 {
        let out = rudi(&["trust"]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let trusted = run("git", tmp.path(), &["config", "--global", "--get-all", "safe.directory"]);
    assert_eq!(String::from_utf8_lossy(&trusted.stdout).trim(), folder, "added once");
    assert!(rudi(&["config"]).status.success());
}
