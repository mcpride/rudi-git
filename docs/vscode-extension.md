# Concept: Rudi as a VS Code extension

> **Status:** prepared, not implemented. The pieces that exist: `rudi-git` builds for
> `wasm32-unknown-unknown`, `rudi-wasm` exposes it to JavaScript, and `ui/` already contains a
> transport for VS Code webviews.

## Design

```mermaid
flowchart LR
    subgraph vscode["VS Code"]
        webview["Webview<br/>ui/ (unchanged)"]
        subgraph host["Extension host (Node)"]
            ext["extension.ts"]
            wasm["rudi_wasm.wasm<br/>new Rudi(host)"]
        end
    end
    git[("git (process)")]
    server[("GitLab / GitHub")]
    webview <-- "postMessage" --> ext
    ext -- "rudi.call(method, params)" --> wasm
    wasm -- "host.git / host.http / host.readFile" --> ext
    ext --> git
    ext --> server
```

The WebAssembly runs in the extension host, not in the webview, so commands (status bar,
command palette) work without an open panel.

### The host in TypeScript

`rudi-wasm` calls a JavaScript object with these methods (all may return promises):

```ts
import { execFile } from "node:child_process";
import * as vscode from "vscode";
import { Rudi } from "./rudi_wasm";

const host = {
  git: ({ dir, args, input, network }) =>
    new Promise((resolve, reject) => {
      const env = { ...process.env, GIT_TERMINAL_PROMPT: "0", ...(network ? {} : { GCM_INTERACTIVE: "never" }) };
      const child = execFile("git", ["-C", dir, ...args], { env, maxBuffer: 64 << 20 }, (err, stdout, stderr) => {
        if (err && (err as any).code === "ENOENT") return reject({ kind: "git_not_found" });
        resolve({ code: err ? (typeof err.code === "number" ? err.code : 1) : 0, stdout, stderr });
      });
      child.stdin!.end(input ?? ""); // closed stdin: git never waits for input
    }),
  http: async ({ method, url, headers, body }) => {
    const r = await fetch(url, { method, headers, body });
    return { status: r.status, headers: [...r.headers], body: await r.text() };
  },
  readFile: async (path) => {
    try { return await vscode.workspace.fs.readFile(vscode.Uri.file(path)); } catch { return null; }
  },
  writeFile: (path, data) => vscode.workspace.fs.writeFile(vscode.Uri.file(path), data),
  removeFile: async (path) => { try { await vscode.workspace.fs.delete(vscode.Uri.file(path)); } catch {} },
  exists: async (path) => { try { await vscode.workspace.fs.stat(vscode.Uri.file(path)); return true; } catch { return false; } },
  env: (name) => process.env[name],
  now: () => { const d = new Date(); return { year: d.getFullYear(), month: d.getMonth() + 1, day: d.getDate(), hour: d.getHours(), minute: d.getMinutes(), second: d.getSeconds() }; },
  configDir: () => /* e.g. %APPDATA%\rudi */ undefined,
};

const rudi = new Rudi(host);
```

`vscode.workspace.fs.writeFile` creates missing parent folders, as the host contract requires.

### The webview

The webview loads `ui/index.html` (with `webview.asWebviewUri` for the scripts and a CSP). In a
webview `acquireVsCodeApi` exists, so `ui/js/backend.js` switches to messages:

| Webview → extension | Extension → webview |
|---|---|
| `{ type: "ready" }` | `{ type: "openFolder", dir }` – the workspace folder |
| `{ type: "call", id, method, params }` | `{ type: "reply", id, reply }` – the `Reply` of `rudi.call` |
| `{ type: "pickFolder", id, title }` | `{ type: "reply", id, reply: "<folder>" or null }` |
| `{ type: "openUrl", id, url }` | `{ type: "reply", id, reply: null }` |

The CSS uses the webview's theme variables (`--vscode-foreground`, …) where they exist.
The theme choice of the desktop app (`js/theme.js`, `<html data-theme>`) is hidden in VS Code;
load `js/theme.js` in the webview anyway, so `data-theme` follows the light or dark VS Code theme.

### Building

```text
rustup target add wasm32-unknown-unknown
cargo build -p rudi-wasm --target wasm32-unknown-unknown --profile release-wasm
wasm-bindgen --target nodejs --out-dir extension/out target/wasm32-unknown-unknown/release-wasm/rudi_wasm.wasm
```

The version of the `wasm-bindgen` CLI must match the `wasm-bindgen` crate in `Cargo.lock`.

## Why not the CLI as a background process?

Also possible – the extension could run `rudi-cli call <method> <json>` and needs no WebAssembly.
It would need one binary per platform in the extension package, and companies sometimes block
unsigned executables. The WebAssembly package is the same for all platforms. Both options use
the same JSON API, so the webview and the message protocol stay the same either way.

## Limits

- **vscode.dev (browser):** there is no git process. Rudi would need a host that implements the
  git commands with the GitHub/GitLab APIs – out of scope.
- **Git Credential Manager** windows appear for `fetch`/`push` as in the desktop app; the token
  for the REST API could use VS Code's authentication API (`vscode.authentication.getSession`
  for GitHub) instead of `git credential`. That would be a host-side addition to `secret.rs`.
- The VS Code git extension (Source Control view) sees the same working copy and updates itself.
