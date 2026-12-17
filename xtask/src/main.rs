//! Project automation: `cargo xtask <command>`.
//!
//! Commands:
//! - `ci`      – rustfmt check, clippy (`-D warnings`) and all tests, as in CI
//! - `fmt`     – format the workspace
//! - `lint`    – clippy for all targets with `-D warnings`
//! - `test`    – run all tests
//! - `wasm`    – checks `rudi-git` and `rudi-wasm` for `wasm32-unknown-unknown`
//!   (`rustup target add wasm32-unknown-unknown`)
//! - `package` – packages the crates published on crates.io (`rudi-git`, `rudi-git-native`) and
//!   builds them from the packages, as `cargo publish` does
//! - `dist`    – release build; copies `rudi` (app), `rudi-cli`, `README.md`, `CHANGELOG.md` and the
//!   licenses to `dist/`
//! - `sbom`    – CycloneDX SBOM (JSON) of the app and the command line for the host platform into
//!   `dist/` (`rudi-gui.cdx.json`, `rudi-git-cli.cdx.json`; requires
//!   `cargo install cargo-cyclonedx --locked`)
//! - `set-version <x.y.z>` – sets the workspace version in `Cargo.toml` (also of the path
//!   dependencies between the crates) and `Cargo.lock` (used by semantic-release)

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

type Result<T = ()> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("ci") => ci(),
        Some("fmt") => cargo(&["fmt", "--all"]),
        Some("lint") => lint(),
        Some("test") => test(),
        Some("wasm") => wasm(),
        Some("package") => package(),
        Some("dist") => dist(),
        Some("sbom") => sbom(),
        Some("set-version") => set_version(args.get(1).map(String::as_str)),
        _ => {
            eprintln!("usage: cargo xtask <ci|fmt|lint|test|wasm|package|dist|sbom|set-version <x.y.z>>");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The workspace root. `cargo run` sets `CARGO_MANIFEST_DIR` at run time as well; that value wins
/// over the compile-time one, so a binary shared via `CARGO_TARGET_DIR` works on its own checkout.
fn root() -> PathBuf {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR").map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from);
    manifest_dir.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
}

fn cargo(args: &[&str]) -> Result {
    cargo_env(args, &[])
}

fn cargo_env(args: &[&str], env: &[(&str, &str)]) -> Result {
    let exe = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    eprintln!("> cargo {}", args.join(" "));
    let status = Command::new(exe).args(args).envs(env.iter().copied()).current_dir(root()).status().map_err(|e| format!("cargo could not be started: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("`cargo {}` failed ({status})", args.join(" "))) }
}

fn lint() -> Result {
    cargo(&["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"])
}

fn test() -> Result {
    cargo(&["test", "--workspace"])
}

fn ci() -> Result {
    cargo(&["fmt", "--all", "--check"])?;
    lint()?;
    test()
}

fn wasm() -> Result {
    // A target directory of its own: the wasm build does not evict the native one.
    let dir = root().join("target").join("wasm-check");
    let dir = dir.to_string_lossy();
    cargo_env(&["check", "-p", "rudi-git", "-p", "rudi-wasm", "--target", "wasm32-unknown-unknown"], &[("CARGO_TARGET_DIR", &dir)])
}

/// The crates published on crates.io, in the order they depend on each other.
const CRATES: [&str; 2] = ["rudi-git", "rudi-git-native"];

fn package() -> Result {
    let mut args = vec!["package", "--locked"];
    for c in CRATES {
        args.extend(["-p", c]);
    }
    cargo(&args)
}

/// The applications shipped in `dist/`: package and executable.
const APPS: [(&str, &str); 2] = [("rudi-gui", "rudi"), ("rudi-git-cli", "rudi-cli")];

fn dist() -> Result {
    let mut args = vec!["build", "--release", "--locked"];
    for (package, _) in APPS {
        args.extend(["-p", package]);
    }
    cargo(&args)?;
    let root = root();
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).map_err(|e| format!("{}: {e}", dist.display()))?;
    for (_, exe) in APPS {
        let file = format!("{exe}{}", std::env::consts::EXE_SUFFIX);
        let from = root.join("target").join("release").join(&file);
        let to = dist.join(&file);
        std::fs::copy(&from, &to).map_err(|e| format!("{} → {}: {e}", from.display(), to.display()))?;
        eprintln!("{}", to.display());
    }
    for file in ["README.md", "CHANGELOG.md", "LICENSE-MIT", "LICENSE-APACHE"] {
        let from = root.join(file);
        if from.exists() {
            std::fs::copy(&from, dist.join(file)).map_err(|e| format!("{}: {e}", from.display()))?;
        }
    }
    Ok(())
}

/// Directories of the workspace members (`members` in Cargo.toml: `crates/*`, `apps/*`, `xtask`).
fn member_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.join("xtask")];
    for group in ["crates", "apps"] {
        let entries = std::fs::read_dir(root.join(group)).into_iter().flatten().flatten();
        dirs.extend(entries.map(|e| e.path()).filter(|p| p.join("Cargo.toml").is_file()));
    }
    dirs
}

/// CycloneDX SBOM per application with cargo-cyclonedx: the dependencies built for the host
/// platform (the release target in CI) with versions, licenses and checksums; build dependencies
/// are listed with scope "excluded", dev-dependencies not at all.
fn sbom() -> Result {
    let root = root();
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).map_err(|e| format!("{}: {e}", dist.display()))?;
    // Reproducible: the time of the checked-out commit instead of the current time.
    let epoch = std::env::var("SOURCE_DATE_EPOCH").ok().or_else(|| {
        let out = Command::new("git").args(["log", "-1", "--format=%ct"]).current_dir(&root).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    });
    let env: Vec<(&str, &str)> = epoch.iter().map(|e| ("SOURCE_DATE_EPOCH", e.as_str())).collect();
    cargo_env(&["cyclonedx", "--format", "json", "--spec-version", "1.6", "--quiet"], &env)
        .map_err(|e| format!("{e}; cargo-cyclonedx is required: cargo install cargo-cyclonedx --locked"))?;
    // cargo-cyclonedx writes `<package>.cdx.json` next to the manifest of every workspace member.
    let apps: Vec<&str> = APPS.iter().map(|(package, _)| *package).collect();
    for dir in member_dirs(&root) {
        for path in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()) {
            let Some(package) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".cdx.json")) else { continue };
            if apps.contains(&package) {
                let to = dist.join(format!("{package}.cdx.json"));
                std::fs::rename(&path, &to).map_err(|e| format!("{} → {}: {e}", path.display(), to.display()))?;
                eprintln!("{}", to.display());
            } else {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
    }
    match apps.iter().map(|a| dist.join(format!("{a}.cdx.json"))).find(|p| !p.is_file()) {
        Some(missing) => Err(format!("{} was not created", missing.display())),
        None => Ok(()),
    }
}

fn set_version(version: Option<&str>) -> Result {
    let version = version.ok_or("usage: cargo xtask set-version <x.y.z>")?;
    if !is_semver(version) {
        return Err(format!("`{version}` is not a semantic version (x.y.z[-pre][+build])"));
    }
    let root = root();
    for (file, bump) in [("Cargo.toml", bump_manifest as fn(&str, &str) -> Result<String>), ("Cargo.lock", bump_lock)] {
        let path = root.join(file);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::write(&path, bump(&text, version)?).map_err(|e| format!("{}: {e}", path.display()))?;
        eprintln!("{}: {version}", path.display());
    }
    Ok(())
}

fn is_semver(v: &str) -> bool {
    let ident = |s: &str| !s.is_empty() && s.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    let (rest, build) = v.split_once('+').map_or((v, None), |(r, b)| (r, Some(b)));
    let (core, pre) = rest.split_once('-').map_or((rest, None), |(c, p)| (c, Some(p)));
    let numbers: Vec<&str> = core.split('.').collect();
    numbers.len() == 3
        && numbers.iter().all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && (n.len() == 1 || !n.starts_with('0')))
        && pre.is_none_or(ident)
        && build.is_none_or(ident)
}

/// Replaces the value of a `version = "..."` line, keeping indentation and line ending.
fn replace_version_line(line: &str, version: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("version")?.trim_start().strip_prefix('=')?.trim();
    if !rest.starts_with('"') {
        return None;
    }
    let indent = &line[..line.len() - line.trim_start().len()];
    let ending = if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    Some(format!("{indent}version = \"{version}\"{ending}"))
}

/// Replaces `version = "..."` inside the inline table of a path dependency
/// (`rudi-git = { path = "crates/core", version = "0.1.0" }`).
fn replace_inline_version(line: &str, version: &str) -> Option<String> {
    if !line.contains("path = ") {
        return None;
    }
    let start = line.find("version = \"")? + "version = \"".len();
    let end = start + line[start..].find('"')?;
    Some(format!("{}{version}{}", &line[..start], &line[end..]))
}

/// Sets `version` in the `[workspace.package]` table of the workspace manifest and in the path
/// dependencies of `[workspace.dependencies]` (needed to publish crates that depend on each other).
fn bump_manifest(text: &str, version: &str) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let (mut table, mut done) = (String::new(), false);
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            table = trimmed.to_string();
        }
        let new = match table.as_str() {
            "[workspace.package]" if !done => replace_version_line(line, version).inspect(|_| done = true),
            "[workspace.dependencies]" => replace_inline_version(line, version),
            _ => None,
        };
        out.push_str(new.as_deref().unwrap_or(line));
    }
    if done { Ok(out) } else { Err("Cargo.toml: no `version` in [workspace.package]".into()) }
}

/// Sets the version of every local package in `Cargo.lock`: the workspace members are the
/// `[[package]]` entries without a `source`.
fn bump_lock(text: &str, version: &str) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut count = 0;
    let blocks = text.split_inclusive('\n').fold(Vec::<Vec<&str>>::new(), |mut blocks, line| {
        if line.trim() == "[[package]]" || blocks.is_empty() {
            blocks.push(Vec::new());
        }
        if let Some(block) = blocks.last_mut() {
            block.push(line);
        }
        blocks
    });
    for block in blocks {
        let local = block.first().is_some_and(|l| l.trim() == "[[package]]") && !block.iter().any(|l| l.starts_with("source = "));
        for line in block {
            match replace_version_line(line, version).filter(|_| local && line.starts_with("version")) {
                Some(new) => {
                    out.push_str(&new);
                    count += 1;
                }
                None => out.push_str(line),
            }
        }
    }
    if count > 0 { Ok(out) } else { Err("Cargo.lock: no workspace packages found".into()) }
}

#[cfg(test)]
mod tests {
    use super::{bump_lock, bump_manifest, is_semver};

    #[test]
    fn semver_validation() {
        for ok in ["0.2.0", "1.10.3", "1.0.0-rc.1", "1.0.0-alpha-2+build.5"] {
            assert!(is_semver(ok), "{ok}");
        }
        for bad in ["", "1.0", "1.0.0.0", "01.0.0", "1.0.x", "v1.0.0", "1.0.0-", "1.0.0-a..b", "1.0.0 "] {
            assert!(!is_semver(bad), "{bad}");
        }
    }

    #[test]
    fn manifest_bump_touches_the_workspace_version_and_path_dependencies() {
        let text = "[workspace]\r\nmembers = []\r\n\r\n[workspace.package]\r\nversion = \"0.2.0\"\r\nedition = \"2024\"\r\n\r\n[workspace.dependencies]\r\nrudi-git = { path = \"crates/core\", version = \"0.2.0\" }\r\nrudi-mcp = { path = \"crates/mcp\" }\r\nfoo = { version = \"1\" }\r\n";
        let out = bump_manifest(text, "0.3.0").unwrap();
        assert_eq!(out, text.replace("\"0.2.0\"", "\"0.3.0\""));
        assert!(bump_manifest("[package]\nversion = \"1.0.0\"\n", "2.0.0").is_err());
    }

    #[test]
    fn lock_bump_only_touches_local_packages() {
        let text = "version = 4\n\n[[package]]\nname = \"anyhow\"\nversion = \"0.2.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n[[package]]\nname = \"rudi-git\"\nversion = \"0.2.0\"\ndependencies = [\n \"anyhow\",\n]\n";
        let out = bump_lock(text, "1.0.0").unwrap();
        assert!(out.starts_with("version = 4\n"));
        assert!(out.contains("name = \"anyhow\"\nversion = \"0.2.0\"\n"));
        assert!(out.contains("name = \"rudi-git\"\nversion = \"1.0.0\"\n"));
        assert_eq!(out.len(), text.len());
    }
}
