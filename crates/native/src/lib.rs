//! [`Host`] for desktop programs: git runs as a process (`git` must be on the `PATH`), HTTP goes
//! through ureq with the operating system's certificate store, files through `std::fs`.
//!
//! The work is done synchronously inside the `async` methods, so the futures of the workflow are
//! ready at once: run them with [`block_on`] on a thread that may block (not on a UI thread).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use chrono::{Datelike, Timelike};
use rudi_git::{Error, GitOutput, GitRequest, Host, HttpRequest, HttpResponse, Result, Timestamp};

/// Runs a future of the workflow to completion on the current thread.
pub use pollster::block_on;

#[derive(Clone)]
pub struct NativeHost {
    /// git may show the sign-in window of Git Credential Manager for commands contacting the server.
    interactive: bool,
    config_dir: Option<PathBuf>,
    agent: ureq::Agent,
}

impl NativeHost {
    /// `interactive`: allow the sign-in window of Git Credential Manager (GUI, command line), not
    /// for servers without a user in front of the screen.
    pub fn new(interactive: bool) -> Self {
        let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .tls_config(tls)
            .user_agent(concat!("rudi/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Self { interactive, config_dir: default_config_dir(), agent }
    }

    /// Uses another directory for the user's settings (tests).
    pub fn with_config_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.config_dir = dir;
        self
    }
}

/// `%APPDATA%\rudi`, `~/Library/Application Support/rudi` or `$XDG_CONFIG_HOME/rudi` (`~/.config/rudi`).
fn default_config_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library").join("Application Support"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
    };
    base.map(|b| b.join("rudi"))
}

fn io_error(path: &Path, e: std::io::Error) -> Error {
    Error::Io(format!("{}: {e}", path.display()))
}

impl Host for NativeHost {
    async fn git(&self, request: GitRequest) -> Result<GitOutput> {
        let mut c = Command::new("git");
        c.arg("-C").arg(&request.dir).args(&request.args);
        c.env("GIT_TERMINAL_PROMPT", "0");
        if !(self.interactive && request.network) {
            c.env("GCM_INTERACTIVE", "never");
        }
        c.stdin(if request.input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: no console window flashing up when called from the GUI.
            c.creation_flags(0x0800_0000);
        }
        let line = request.args.join(" ");
        let failed = |e: std::io::Error| Error::Git { command: line.clone(), message: e.to_string() };
        let mut child = c.spawn().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { Error::GitNotFound } else { failed(e) })?;
        if let (Some(data), Some(mut stdin)) = (request.input.as_deref(), child.stdin.take()) {
            stdin.write_all(data.as_bytes()).map_err(failed)?;
        }
        let out = child.wait_with_output().map_err(failed)?;
        Ok(GitOutput {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    async fn http(&self, request: HttpRequest) -> Result<HttpResponse> {
        macro_rules! with_headers {
            ($r:expr) => {{
                let mut r = $r;
                for (k, v) in &request.headers {
                    r = r.header(k.as_str(), v.as_str());
                }
                r
            }};
        }
        let body = request.body.clone().unwrap_or_default();
        let url = request.url.as_str();
        let result = match request.method.to_ascii_uppercase().as_str() {
            "GET" => with_headers!(self.agent.get(url)).call(),
            "DELETE" => with_headers!(self.agent.delete(url)).call(),
            "PUT" => with_headers!(self.agent.put(url)).send(body),
            "PATCH" => with_headers!(self.agent.patch(url)).send(body),
            _ => with_headers!(self.agent.post(url)).send(body),
        };
        let mut resp = result.map_err(|e| Error::Io(e.to_string()))?;
        let status = resp.status().as_u16();
        let headers = resp.headers().iter().filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), v.to_string()))).collect();
        let body = resp.body_mut().read_to_string().map_err(|e| Error::Io(e.to_string()))?;
        Ok(HttpResponse { status, headers, body })
    }

    async fn read_file(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        match std::fs::read(path) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error(path, e)),
        }
    }

    async fn write_file(&self, path: &Path, data: &[u8]) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
        }
        std::fs::write(path, data).map_err(|e| io_error(path, e))
    }

    async fn remove_file(&self, path: &Path) -> Result<()> {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io_error(path, e)),
            _ => Ok(()),
        }
    }

    async fn exists(&self, path: &Path) -> Result<bool> {
        path.try_exists().map_err(|e| io_error(path, e))
    }

    fn env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    }

    fn now(&self) -> Timestamp {
        let n = chrono::Local::now();
        Timestamp { year: n.year(), month: n.month(), day: n.day(), hour: n.hour(), minute: n.minute(), second: n.second() }
    }

    fn config_dir(&self) -> Option<PathBuf> {
        self.config_dir.clone()
    }
}
