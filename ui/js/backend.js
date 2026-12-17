// Connection of the user interface to the Rudi workflow.
//
// The interface only talks to an object with this shape, so the same HTML runs in the desktop
// app (Tauri) and in a VS Code webview (messages to the extension host, which runs rudi-wasm):
//
//   call(method, params) -> Promise<{result?, error?: {kind, message}, log: string[]}>
//   pickFolder(title)    -> Promise<string | null>
//   openUrl(url)         -> Promise<void>
//   load(key) / save(key, value)   small persistent settings (recent folders, language, theme)
//   setTheme(theme)      -> Promise<void>   "system", "light" or "dark" for the window frame
//   initialFolder()      -> Promise<string | null>   folder to show at start (command line)
//   onOpenFolder(callback)         the host asks to show a folder (VS Code: the workspace)
//
// See docs/vscode-extension.md for the message protocol of VS Code.

function tauriBackend(tauri) {
  const invoke = tauri.core.invoke;
  return {
    kind: "tauri",
    call: (method, params) => invoke("rudi_call", { method, params }),
    pickFolder: (title) => invoke("plugin:dialog|open", { options: { directory: true, title } }),
    openUrl: (url) => invoke("plugin:opener|open_url", { url }),
    load: (key) => {
      try {
        return JSON.parse(localStorage.getItem("rudi." + key));
      } catch {
        return null;
      }
    },
    save: (key, value) => localStorage.setItem("rudi." + key, JSON.stringify(value)),
    setTheme: (theme) => invoke("plugin:window|set_theme", { label: "main", value: theme === "system" ? null : theme }),
    initialFolder: () => invoke("startup_folder"),
    onOpenFolder: () => {},
  };
}

function vscodeBackend(vscode) {
  let next = 1;
  const pending = new Map();
  let openFolder = () => {};
  window.addEventListener("message", (event) => {
    const msg = event.data || {};
    if (msg.type === "reply" && pending.has(msg.id)) {
      pending.get(msg.id)(msg.reply);
      pending.delete(msg.id);
    } else if (msg.type === "openFolder") {
      openFolder(msg.dir);
    }
  });
  const request = (type, payload) =>
    new Promise((resolve) => {
      const id = next++;
      pending.set(id, resolve);
      vscode.postMessage({ type, id, ...payload });
    });
  const state = () => vscode.getState() || {};
  return {
    kind: "vscode",
    call: (method, params) => request("call", { method, params }),
    pickFolder: (title) => request("pickFolder", { title }),
    openUrl: (url) => request("openUrl", { url }),
    load: (key) => state()[key] ?? null,
    save: (key, value) => vscode.setState({ ...state(), [key]: value }),
    setTheme: async () => {},
    initialFolder: async () => null,
    onOpenFolder: (callback) => {
      openFolder = callback;
      vscode.postMessage({ type: "ready" });
    },
  };
}

function missingBackend() {
  const error = { error: { kind: "no_backend", message: "No Rudi backend: open this page in the Rudi app." }, log: [] };
  return {
    kind: "none",
    call: async () => error,
    pickFolder: async () => null,
    openUrl: async (url) => window.open(url, "_blank"),
    load: () => null,
    save: () => {},
    setTheme: async () => {},
    initialFolder: async () => null,
    onOpenFolder: () => {},
  };
}

export function createBackend() {
  if (window.__TAURI__) return tauriBackend(window.__TAURI__);
  if (typeof acquireVsCodeApi === "function") return vscodeBackend(acquireVsCodeApi());
  return missingBackend();
}
