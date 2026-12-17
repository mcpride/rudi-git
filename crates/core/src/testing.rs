//! In-memory [`Host`] for unit tests: files, canned HTTP answers, no git.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::host::{GitOutput, GitRequest, Host, HttpRequest, HttpResponse, Timestamp};
use crate::{Error, Result};

#[derive(Default)]
pub struct FakeHost {
    files: Mutex<HashMap<PathBuf, Vec<u8>>>,
    /// `METHOD url-prefix` → answer; the longest matching prefix wins.
    answers: Mutex<Vec<(String, HttpResponse)>>,
    requests: Mutex<Vec<HttpRequest>>,
    env: Mutex<HashMap<String, String>>,
}

impl FakeHost {
    pub fn put(&self, path: &str, text: &str) {
        self.files.lock().unwrap().insert(PathBuf::from(path), text.as_bytes().to_vec());
    }

    pub fn answer(&self, prefix: &str, status: u16, body: &str) {
        self.answers.lock().unwrap().push((prefix.to_string(), HttpResponse { status, headers: Vec::new(), body: body.to_string() }));
    }

    pub fn answer_with_header(&self, prefix: &str, status: u16, header: (&str, &str), body: &str) {
        let headers = vec![(header.0.to_string(), header.1.to_string())];
        self.answers.lock().unwrap().push((prefix.to_string(), HttpResponse { status, headers, body: body.to_string() }));
    }

    pub fn set_env(&self, name: &str, value: &str) {
        self.env.lock().unwrap().insert(name.to_string(), value.to_string());
    }

    pub fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Host for FakeHost {
    async fn git(&self, _request: GitRequest) -> Result<GitOutput> {
        Err(Error::GitNotFound)
    }

    async fn http(&self, request: HttpRequest) -> Result<HttpResponse> {
        let line = format!("{} {}", request.method, request.url);
        self.requests.lock().unwrap().push(request);
        let answers = self.answers.lock().unwrap();
        let best = answers.iter().filter(|(p, _)| line.starts_with(p.as_str())).max_by_key(|(p, _)| p.len());
        Ok(best.map(|(_, r)| r.clone()).unwrap_or(HttpResponse { status: 404, headers: Vec::new(), body: String::new() }))
    }

    async fn read_file(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        Ok(self.files.lock().unwrap().get(path).cloned())
    }

    async fn write_file(&self, path: &Path, data: &[u8]) -> Result<()> {
        self.files.lock().unwrap().insert(path.to_path_buf(), data.to_vec());
        Ok(())
    }

    async fn remove_file(&self, path: &Path) -> Result<()> {
        self.files.lock().unwrap().remove(path);
        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool> {
        Ok(self.files.lock().unwrap().keys().any(|f| f.starts_with(path)))
    }

    fn env(&self, name: &str) -> Option<String> {
        self.env.lock().unwrap().get(name).cloned()
    }

    fn now(&self) -> Timestamp {
        Timestamp { year: 2026, month: 12, day: 17, hour: 9, minute: 30, second: 12 }
    }

    fn config_dir(&self) -> Option<PathBuf> {
        None
    }
}
