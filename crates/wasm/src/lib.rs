//! The Rudi workflow as WebAssembly, for a VS Code extension (or any JavaScript program).
//!
//! The JavaScript side supplies the [`Host`]: it runs git, sends HTTP requests and reads files,
//! e.g. with `child_process.execFile`, `fetch` and `vscode.workspace.fs`. All methods may return
//! promises:
//!
//! ```ts
//! interface RudiHost {
//!   git(req: { dir: string; args: string[]; input?: string; network: boolean }): Promise<{ code: number; stdout: string; stderr: string }>;
//!   http(req: { method: string; url: string; headers: [string, string][]; body?: string }): Promise<{ status: number; headers: [string, string][]; body: string }>;
//!   readFile(path: string): Promise<Uint8Array | null>;
//!   writeFile(path: string, data: Uint8Array): Promise<void>;   // creates parent folders
//!   removeFile(path: string): Promise<void>;
//!   exists(path: string): Promise<boolean>;
//!   env(name: string): string | undefined;
//!   now(): { year: number; month: number; day: number; hour: number; minute: number; second: number };
//!   configDir(): string | undefined;
//! }
//! const rudi = new Rudi(host);
//! const reply = await rudi.call("status", { dir: "/path/to/repo" });  // { result?, error?, log }
//! ```
//!
//! A host rejects `git` with `{ kind: "git_not_found" }` when git is not installed. Build:
//! `cargo build -p rudi-wasm --target wasm32-unknown-unknown --profile release-wasm`, then
//! `wasm-bindgen --target nodejs` (see docs/vscode-extension.md).

use std::path::{Path, PathBuf};

use rudi_git::{Error, GitOutput, GitRequest, Host, HttpRequest, HttpResponse, Profile, Result, Timestamp, api};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// The host object of the JavaScript side.
    #[derive(Clone)]
    pub type RudiHost;

    #[wasm_bindgen(method, catch, js_name = git)]
    async fn js_git(this: &RudiHost, request: JsValue) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(method, catch, js_name = http)]
    async fn js_http(this: &RudiHost, request: JsValue) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(method, catch, js_name = readFile)]
    async fn js_read_file(this: &RudiHost, path: String) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(method, catch, js_name = writeFile)]
    async fn js_write_file(this: &RudiHost, path: String, data: Vec<u8>) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(method, catch, js_name = removeFile)]
    async fn js_remove_file(this: &RudiHost, path: String) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(method, catch, js_name = exists)]
    async fn js_exists(this: &RudiHost, path: String) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(method, js_name = env)]
    fn js_env(this: &RudiHost, name: &str) -> Option<String>;
    #[wasm_bindgen(method, js_name = now)]
    fn js_now(this: &RudiHost) -> JsValue;
    #[wasm_bindgen(method, js_name = configDir)]
    fn js_config_dir(this: &RudiHost) -> Option<String>;
}

/// [`Host`] calling the JavaScript object.
struct Bridge(RudiHost);

fn to_js<T: Serialize>(value: &T) -> Result<JsValue> {
    value.serialize(&serde_wasm_bindgen::Serializer::json_compatible()).map_err(|e| Error::Io(e.to_string()))
}

fn from_js<T: DeserializeOwned>(value: JsValue) -> Result<T> {
    serde_wasm_bindgen::from_value(value).map_err(|e| Error::Io(format!("Unexpected answer of the host: {e}")))
}

/// A rejected promise as an error (`{kind: "git_not_found"}` is recognized).
fn js_error(e: JsValue) -> Error {
    let kind = js_sys::Reflect::get(&e, &JsValue::from_str("kind")).ok().and_then(|k| k.as_string());
    if kind.as_deref() == Some("git_not_found") {
        return Error::GitNotFound;
    }
    let message = js_sys::Reflect::get(&e, &JsValue::from_str("message")).ok().and_then(|m| m.as_string()).or_else(|| e.as_string());
    Error::Io(message.unwrap_or_else(|| format!("{e:?}")))
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

impl Host for Bridge {
    async fn git(&self, request: GitRequest) -> Result<GitOutput> {
        from_js(self.0.js_git(to_js(&request)?).await.map_err(js_error)?)
    }

    async fn http(&self, request: HttpRequest) -> Result<HttpResponse> {
        from_js(self.0.js_http(to_js(&request)?).await.map_err(js_error)?)
    }

    async fn read_file(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        let v = self.0.js_read_file(path_string(path)).await.map_err(js_error)?;
        if v.is_null() || v.is_undefined() {
            return Ok(None);
        }
        Ok(Some(js_sys::Uint8Array::new(&v).to_vec()))
    }

    async fn write_file(&self, path: &Path, data: &[u8]) -> Result<()> {
        self.0.js_write_file(path_string(path), data.to_vec()).await.map_err(js_error).map(|_| ())
    }

    async fn remove_file(&self, path: &Path) -> Result<()> {
        self.0.js_remove_file(path_string(path)).await.map_err(js_error).map(|_| ())
    }

    async fn exists(&self, path: &Path) -> Result<bool> {
        self.0.js_exists(path_string(path)).await.map_err(js_error).map(|v| v.is_truthy())
    }

    fn env(&self, name: &str) -> Option<String> {
        self.0.js_env(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    }

    fn now(&self) -> Timestamp {
        serde_wasm_bindgen::from_value(self.0.js_now()).unwrap_or_default()
    }

    fn config_dir(&self) -> Option<PathBuf> {
        self.0.js_config_dir().filter(|d| !d.is_empty()).map(PathBuf::from)
    }
}

/// The workflow for JavaScript: `new Rudi(host).call(method, params)`.
#[wasm_bindgen]
pub struct Rudi {
    host: RudiHost,
}

#[wasm_bindgen]
impl Rudi {
    #[wasm_bindgen(constructor)]
    pub fn new(host: RudiHost) -> Rudi {
        Rudi { host }
    }

    /// Runs a method of the JSON API (see `rudi_git::api`); resolves to `{result?, error?, log}`.
    pub fn call(&self, method: String, params: JsValue) -> js_sys::Promise {
        let host = Bridge(self.host.clone());
        wasm_bindgen_futures::future_to_promise(async move {
            let params: serde_json::Value = if params.is_undefined() || params.is_null() {
                serde_json::Value::Null
            } else {
                from_js(params).map_err(|e| JsValue::from_str(&e.to_string()))?
            };
            let reply = api::call(host, &Profile::rudi(), &method, params).await;
            to_js(&reply).map_err(|e| JsValue::from_str(&e.to_string()))
        })
    }

    /// Names of the methods of [`Rudi::call`].
    pub fn methods() -> Vec<String> {
        api::METHODS.iter().map(|m| m.to_string()).collect()
    }
}
