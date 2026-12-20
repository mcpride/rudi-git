// Rudi user interface: one working copy, its state and the three steps.
//
// All texts from the repository (file names, titles, messages) are inserted as text, never as HTML.

import { createBackend } from "./backend.js";
import { defaultLanguage, language, languages, setLanguage, t } from "./i18n.js";

const backend = createBackend();
const MAX_RECENT = 20;

const app = {
  dir: null,
  info: null,
  status: null,
  log: [],
  selected: new Set(),
};

// ---------------------------------------------------------------- DOM helpers

const $ = (id) => document.getElementById(id);

/** Element with attributes (`on*` are listeners) and children (strings become text). */
function h(tag, attrs = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === false || v === null || v === undefined) continue;
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "class") el.className = v;
    else if (v === true) el.setAttribute(k, "");
    else el.setAttribute(k, v);
  }
  for (const c of children.flat()) {
    if (c === null || c === undefined || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return el;
}

/** Replaces the children of `el`, leaving out `null`, `undefined` and `false`. */
function fill(el, ...children) {
  el.replaceChildren(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
}

function applyStaticTexts() {
  for (const el of document.querySelectorAll("[data-t]")) el.textContent = t(el.dataset.t);
}

function toast(text, kind = "info") {
  const el = h("div", { class: `toast toast-${kind}` }, text);
  $("toasts").append(el);
  setTimeout(() => el.remove(), kind === "error" ? 12000 : 6000);
}

/** Shows an error; `dir` is the folder it is about. */
function showError(error, dir) {
  if (error.kind === "untrusted" && dir) return trustDialog(error, dir);
  if (error.https_url && dir) return httpsDialog(error, dir);
  openDialog(t("error.title"), [h("p", { class: "error-text" }, error.message || String(error))], [
    h("button", { type: "button", class: "primary", onclick: closeDialog }, t("close")),
  ]);
}

// ---------------------------------------------------------------- backend calls

/** Calls the workflow with a busy indicator; returns the result or null after showing the error. */
async function call(method, params, busyKey) {
  const busy = $("busy");
  if (busyKey) {
    $("busy-text").textContent = t(busyKey);
    busy.hidden = false;
  }
  try {
    const reply = await backend.call(method, params);
    addLog(reply.log || []);
    if (reply.error) {
      showError(reply.error, params.dir);
      return null;
    }
    return reply.result;
  } catch (e) {
    showError(e);
    return null;
  } finally {
    busy.hidden = true;
  }
}

/** Like `call` without showing errors (background refresh). */
async function quietCall(method, params) {
  try {
    const reply = await backend.call(method, params);
    addLog(reply.log || []);
    return reply;
  } catch (e) {
    return { error: { kind: "internal", message: String(e) } };
  }
}

function addLog(lines) {
  if (!lines.length) return;
  const time = new Date().toLocaleTimeString();
  for (const l of lines) app.log.push(`${time}  $ ${l}`);
  app.log = app.log.slice(-500);
  renderLog();
}

function renderLog() {
  $("log").textContent = app.log.length ? app.log.join("\n") : t("log.empty");
  $("log").scrollTop = $("log").scrollHeight;
}

// ---------------------------------------------------------------- recent folders

function recent() {
  return backend.load("recent") || [];
}

function remember(dir) {
  backend.save("recent", [dir, ...recent().filter((d) => d !== dir)].slice(0, MAX_RECENT));
}

function forget(dir) {
  backend.save("recent", recent().filter((d) => d !== dir));
}

function folderName(dir) {
  return dir.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || dir;
}

// ---------------------------------------------------------------- opening a working copy

async function openRepo(dir, quiet = false) {
  const reply = await quietCall("repo_info", { dir });
  if (reply.error) {
    if (reply.error.kind === "not_a_repository") forget(dir);
    if (!quiet) showError(reply.error, dir);
    if (!app.info) renderWelcome();
    return;
  }
  app.dir = dir;
  app.info = reply.result;
  app.status = null;
  app.selected = new Set();
  remember(dir);
  backend.save("last", dir);
  renderHeader();
  renderFooter();
  await refresh(false);
  refresh(true); // the server's view follows in the background
}

async function chooseFolder() {
  closeMenu();
  const dir = await backend.pickFolder(t("pick.repo"));
  if (dir) await openRepo(dir);
}

async function refresh(online) {
  if (!app.dir) return;
  const dir = app.dir;
  const reply = await quietCall("status", { dir, online });
  if (dir !== app.dir) return;
  if (reply.error) {
    if (online) toast(reply.error.message, "error");
    else showError(reply.error, dir);
    return;
  }
  const old = app.status;
  app.status = reply.result;
  // Only an online check can find out; keep the offer until the next one.
  if (!online) app.status.https_url = old?.https_url;
  // New files are selected, deselected files stay deselected.
  const paths = new Set(app.status.changed.map((c) => c.path));
  const known = new Set((old?.changed || []).map((c) => c.path));
  for (const p of [...app.selected]) if (!paths.has(p)) app.selected.delete(p);
  for (const p of paths) if (!known.has(p)) app.selected.add(p);
  renderRepo();
}

// ---------------------------------------------------------------- header and footer

function renderHeader() {
  const button = $("repo-button");
  button.hidden = !app.info;
  if (app.info) {
    $("repo-name").textContent = app.info.name;
    $("repo-path").textContent = app.info.root;
  }
  renderWorkflowChoice();
}

/** The selection box of the workflows; only shown when the repository has named ones. */
function renderWorkflowChoice() {
  const items = app.info?.workflows || [];
  const select = $("workflow");
  select.hidden = items.length < 2;
  select.setAttribute("aria-label", t("workflow.label"));
  select.title = items.find((w) => w.selected)?.description || t("workflow.label");
  select.replaceChildren(...items.map((w) => h("option", { value: w.id || "", selected: w.selected, title: w.description || null }, w.label)));
}

async function selectWorkflow() {
  await call("select_workflow", { dir: app.dir, id: $("workflow").value || null }, "busy.status");
  await reloadInfo();
  await refresh(false);
}

/** Another branch can have another configuration. */
async function reloadInfo() {
  const dir = app.dir;
  const reply = await quietCall("repo_info", { dir });
  if (reply.error || dir !== app.dir) return;
  app.info = reply.result;
  renderHeader();
  renderFooter();
}

function closeMenu() {
  $("repo-menu").hidden = true;
  $("repo-button").setAttribute("aria-expanded", "false");
}

function toggleMenu() {
  const menu = $("repo-menu");
  if (!menu.hidden) return closeMenu();
  menu.replaceChildren(
    h(
      "div",
      { class: "menu-list", role: "group" },
      ...recent().map((dir) =>
        h(
          "button",
          { type: "button", role: "menuitem", class: dir === app.dir ? "current" : "", onclick: () => (closeMenu(), openRepo(dir)) },
          h("span", { class: "menu-name" }, folderName(dir)),
          h("span", { class: "menu-path" }, dir),
        ),
      ),
    ),
    h("hr"),
    h("button", { type: "button", role: "menuitem", onclick: chooseFolder }, t("repo.choose")),
    h("button", { type: "button", role: "menuitem", onclick: () => (closeMenu(), cloneDialog()) }, t("repo.clone")),
  );
  menu.hidden = false;
  menu.querySelector(".current")?.scrollIntoView({ block: "nearest" });
  $("repo-button").setAttribute("aria-expanded", "true");
}

function serverName() {
  const i = app.info;
  if (!i?.server_url) return "";
  return i.server_url.replace(/^https?:\/\//, "");
}

function renderFooter() {
  const footer = $("footer");
  footer.hidden = !app.info;
  if (!app.info) return;
  const i = app.info;
  const parts = [];
  if (i.provider && i.server_url) {
    parts.push(h("span", { class: `dot ${i.has_token ? "dot-ok" : "dot-warn"}` }));
    parts.push(t(i.has_token ? "footer.signed_in" : "footer.signed_out", { server: serverName() }));
    parts.push(
      i.has_token
        ? h("button", { type: "button", class: "link-button", onclick: logout }, t("footer.sign_out"))
        : h("button", { type: "button", class: "link-button", onclick: loginDialog }, t("footer.sign_in")),
    );
  } else {
    parts.push(t("meta.git_only"));
  }
  if (!i.configured) parts.push(h("span", { class: "muted" }, "· " + t("footer.not_configured")));
  $("footer-server").replaceChildren(...parts);
}

// ---------------------------------------------------------------- welcome

function renderWelcome() {
  $("repo").hidden = true;
  $("footer").hidden = true;
  const list = recent();
  fill($("welcome"),
    h("img", { class: "welcome-logo", src: "img/rudi.svg", alt: "", width: 96, height: 96 }),
    h("h1", {}, t("welcome.title")),
    h("p", { class: "lead" }, t("welcome.text")),
    h(
      "div",
      { class: "welcome-actions" },
      h("button", { type: "button", class: "primary big", onclick: chooseFolder }, t("welcome.open")),
      h("button", { type: "button", class: "big", onclick: cloneDialog }, t("welcome.clone")),
    ),
    list.length
      ? h(
          "div",
          { class: "recent" },
          h("h2", {}, t("welcome.recent")),
          h(
            "ul",
            {},
            list.map((dir) =>
              h(
                "li",
                {},
                h("button", { type: "button", class: "recent-item", onclick: () => openRepo(dir) }, h("strong", {}, folderName(dir)), h("span", {}, dir)),
                h("button", { type: "button", class: "icon-button", title: t("repo.forget"), "aria-label": t("repo.forget"), onclick: () => (forget(dir), renderWelcome()) }, "×"),
              ),
            ),
          ),
        )
      : null,
  );
  $("welcome").hidden = false;
}

// ---------------------------------------------------------------- the working copy

/** The step recommended in a state (1 get, 2 save, 3 review). */
function recommendedStep(state) {
  return { update_available: 1, published: 1, detached: 1, modified: 2, saved: 3 }[state] || 0;
}

function renderRepo() {
  const s = app.status;
  const i = app.info;
  if (!s || !i) return;
  $("welcome").hidden = true;
  // Saved changes that did not reach the server can be sent without selecting any file.
  const canSave = s.unpushed > 0 || app.selected.size > 0;
  // Files that are not saved do not prevent a review: the user may want to keep them local.
  const canReview = s.can_review;
  const inReview = s.merge_request?.state === "open";
  let hint = `hint.${s.state}`;
  if (s.state === "modified" && canReview) hint = inReview ? "hint.modified_in_review" : "hint.modified_can_review";
  if (s.state === "update_available" && s.next_workflow) hint = "hint.switch_workflow";
  const recommended = recommendedStep(s.state);
  const reviewRef = s.merge_request ? `${i.provider === "github" ? "#" : "!"}${s.merge_request.iid}` : null;

  const meta = [h("span", {}, h("span", { class: "muted" }, t("meta.branch") + ": "), s.branch || "–")];
  if (s.merge_request)
    meta.push(
      h(
        "span",
        {},
        h("span", { class: "muted" }, t("meta.review") + ": "),
        h("a", { href: "#", onclick: (e) => (e.preventDefault(), backend.openUrl(s.merge_request.url)) }, `${reviewRef} ${s.merge_request.title}`),
      ),
    );

  const step = (n, key, enabled, onclick) =>
    h(
      "div",
      { class: `step ${recommended === n ? "recommended" : ""}` },
      h("div", { class: "step-number" }, String(n)),
      h("h3", {}, t(`${key}.title`)),
      h("p", {}, t(`${key}.text`)),
      h("button", { type: "button", class: recommended === n ? "primary" : "", disabled: !enabled, onclick }, t(`${key}.title`)),
    );

  if (i.workflows.length > 1) meta.push(h("span", {}, h("span", { class: "muted" }, t("workflow.label") + ": "), s.workflow.label));

  const notes = [];
  if (s.next_workflow) notes.push(h("div", { class: "note" }, t("workflow.next", { next: s.next_workflow.label, current: s.workflow.label })));
  if (s.unpushed > 0) notes.push(h("div", { class: "note" }, t("unpushed", { n: s.unpushed })));
  if (s.other_requests.length)
    notes.push(h("div", { class: "note" }, t("other_requests", { list: s.other_requests.map((m) => m.title).join(", ") })));
  for (const w of new Set([...i.warnings, ...s.warnings])) notes.push(h("div", { class: "note note-warn" }, w));

  if (s.https_url) {
    const open = () => httpsDialog({ https_url: s.https_url }, app.dir);
    notes.push(h("div", { class: "note note-warn note-action" }, h("span", {}, t("https.offer")), h("button", { type: "button", onclick: open }, t("https.ok") + "…")));
  }

  fill($("repo"),
    h(
      "div",
      { class: `state-card state-${s.state}` },
      h(
        "div",
        { class: "state-main" },
        h("span", { class: "badge" }, t(`state.${s.state}`)),
        h("p", { class: "hint" }, t(hint)),
        h("div", { class: "meta" }, meta),
      ),
      h("button", { type: "button", class: "refresh", title: t("refresh.title"), onclick: () => refresh(true) }, "↻ " + t("refresh")),
    ),
    notes.length ? h("div", { class: "notes" }, notes) : null,
    h(
      "div",
      { class: "steps" },
      step(1, "step1", true, getLatestDialog),
      step(2, "step2", canSave, saveDialog),
      step(3, "step3", canReview, publishDialog),
    ),
    renderFiles(s),
  );
  $("repo").hidden = false;
}

function kindBadge(kind) {
  return h("span", { class: `kind kind-${kind}` }, t(`kind.${kind}`));
}

function renderFiles(s) {
  const all = s.changed.length > 0 && s.changed.every((c) => app.selected.has(c.path));
  const toggleAll = () => {
    if (all) app.selected.clear();
    else s.changed.forEach((c) => app.selected.add(c.path));
    renderRepo();
  };
  const rows = s.changed.map((c) =>
    h(
      "li",
      {},
      h(
        "label",
        {},
        h("input", {
          type: "checkbox",
          checked: app.selected.has(c.path),
          onchange: (e) => {
            if (e.target.checked) app.selected.add(c.path);
            else app.selected.delete(c.path);
            renderRepo();
          },
        }),
        kindBadge(c.kind),
        h("span", { class: "path" }, c.path),
      ),
    ),
  );
  return h(
    "section",
    { class: "files" },
    h(
      "div",
      { class: "files-head" },
      h("h2", {}, t("files.title")),
      s.changed.length
        ? h("label", { class: "select-all" }, h("input", { type: "checkbox", checked: all, onchange: toggleAll }), t("files.all"))
        : null,
    ),
    s.changed.length ? h("ul", { class: "file-list" }, rows) : h("p", { class: "muted" }, t("files.none")),
    s.other_changes.length
      ? h(
          "details",
          { class: "other-files" },
          h("summary", {}, `${t("files.other")} (${s.other_changes.length})`),
          h("p", { class: "muted" }, t("files.other_text")),
          h("ul", { class: "file-list" }, s.other_changes.map((c) => h("li", {}, kindBadge(c.kind), h("span", { class: "path" }, c.path)))),
        )
      : null,
  );
}

// ---------------------------------------------------------------- dialogs

function openDialog(title, body, buttons) {
  const d = $("dialog");
  fill(
    d,
    h("form", { method: "dialog", onsubmit: (e) => e.preventDefault() }, h("h2", {}, title), h("div", { class: "dialog-body" }, body), h("div", { class: "dialog-buttons" }, buttons)),
  );
  if (!d.open) d.showModal();
  const first = d.querySelector("textarea, input:not([type=checkbox]), select");
  if (first) first.focus();
}

function closeDialog() {
  $("dialog").close();
}

const cancelButton = () => h("button", { type: "button", onclick: closeDialog }, t("cancel"));

function field(label, input, hint) {
  return h("label", { class: "field" }, h("span", {}, label), input, hint && h("small", { class: "muted" }, hint));
}

/** git refuses folders of other users: explain it and let the user decide. */
function trustDialog(error, dir) {
  const run = async () => {
    closeDialog();
    if (await call("trust", { dir }, "busy.trust")) await openRepo(dir);
  };
  openDialog(
    t("trust.title"),
    [
      h("p", {}, t("trust.text")),
      h("p", {}, h("strong", { class: "path" }, error.folder || dir)),
      h("p", { class: "warning" }, t("trust.warning")),
    ],
    [cancelButton(), h("button", { type: "button", class: "primary", onclick: run }, t("trust.ok"))],
  );
}

/** The SSH connection failed (blocked port, missing key): offer HTTPS for this repository. */
function httpsDialog(error, dir) {
  const run = async () => {
    closeDialog();
    const url = await call("use_https", { dir }, "busy.https");
    if (!url) return;
    toast(t("done.https", { url }), "ok");
    await reloadInfo();
    await refresh(true);
  };
  openDialog(
    t("https.title"),
    [
      h("p", {}, t("https.text")),
      h("p", {}, h("strong", { class: "path" }, error.https_url)),
      h("p", { class: "muted" }, t("https.check")),
      error.message ? h("details", { class: "advanced" }, h("summary", {}, t("https.details")), h("p", { class: "error-text" }, error.message)) : null,
    ],
    [cancelButton(), h("button", { type: "button", class: "primary", onclick: run }, t("https.ok"))],
  );
}

function getLatestDialog() {
  const s = app.status;
  const files = (changes) => changes.filter((c) => !c.submodule);
  const list = (changes) => h("ul", { class: "file-list compact" }, changes.map((c) => h("li", {}, h("span", { class: "path" }, c.path))));
  const pending = files(s.changed).length > 0 || s.unpushed > 0;
  const other = files(s.other_changes);
  const submodules = [...s.changed, ...s.other_changes].filter((c) => c.submodule);
  const newest = h("input", { type: "checkbox" });
  const body = [h("p", {}, t("step1.text"))];
  const base = (s.next_workflow || s.workflow).base_branch;
  const branch = h("select", {}, h("option", { value: base }, base));
  const tags = h("datalist", { id: "tags" });
  const version = h("input", { type: "text", list: "tags", autocomplete: "off", spellcheck: "false", placeholder: t("get.version_hint") });
  version.addEventListener("input", () => (branch.disabled = !!version.value.trim()));
  quietCall("versions", { dir: app.dir }).then(({ result }) => {
    if (!result) return;
    const chosen = branch.value;
    branch.replaceChildren(...result.branches.map((b) => h("option", { value: b, selected: b === chosen }, b)));
    tags.replaceChildren(...result.tags.map((v) => h("option", { value: v })));
  });
  if (pending) body.push(h("p", { class: "warning" }, t("get.warning")));
  if (other.length) body.push(h("p", {}, t("get.other")), list(other));
  if (submodules.length) body.push(h("p", {}, t("get.submodules")), list(submodules));
  if (app.info?.submodules.length)
    body.push(h("label", { class: "check" }, newest, t("get.update_submodules")), h("p", { class: "muted" }, t("get.update_submodules_hint")));
  body.push(h("details", { class: "advanced" }, h("summary", {}, t("get.other_version")), field(t("get.branch"), branch), field(t("get.version"), version), tags));
  const run = async () => {
    closeDialog();
    const commit = version.value.trim() || null;
    const otherBranch = !commit && branch.value !== base ? branch.value : null;
    const r = await call("get_latest", { dir: app.dir, branch: otherBranch, commit, update_submodules: newest.checked }, "busy.get_latest");
    if (r) {
      toast(t("done.get_latest", { target: r.target }), "ok");
      if (r.backup) toast(t("done.backup", { backup: r.backup }), "info");
      for (const w of r.warnings) toast(w, "error");
      await reloadInfo();
    }
    await refresh(false);
  };
  openDialog(t("get.title"), body, [
    cancelButton(),
    h("button", { type: "button", class: pending || other.length ? "danger" : "primary", onclick: run }, t(pending || other.length ? "get.ok_anyway" : "get.ok")),
  ]);
}

/** The rules of `git check-ref-format`, so that the dialog can stay open; git has the last word. */
function validBranchName(name) {
  return !/[\x00-\x20\x7f~^:?*[\\]|\.\.|@\{|\/\/|^[-/]|(^|\/)\.|[./]$|\.lock(\/|$)|^@$/.test(name);
}

async function saveDialog() {
  const defaults = await call("save_defaults", { dir: app.dir });
  if (!defaults) return;
  const files = app.status.changed.filter((c) => app.selected.has(c.path));
  const kinds = ["docs", "feat", "fix", "chore", ""];
  const kind = h(
    "select",
    {},
    kinds.map((k) => h("option", { value: k, selected: k === defaults.prefix }, t(`save.kind.${k || "none"}`))),
  );
  if (!kinds.includes(defaults.prefix)) kind.prepend(h("option", { value: defaults.prefix, selected: true }, defaults.prefix));
  const message = h("input", { type: "text", required: true, value: defaults.message, autocomplete: "off" });
  const details = h("textarea", { rows: 3 });
  const breaking = h("input", { type: "checkbox" });
  const breakingText = h("textarea", { rows: 2, disabled: true });
  const breakingMark = h("strong", {});
  breaking.addEventListener("change", () => {
    breakingText.disabled = !breaking.checked;
    // Also visible while the section is closed.
    breakingMark.textContent = breaking.checked ? ": " + t("yes") : "";
  });
  const breakingBox = h(
    "details",
    { class: "advanced" },
    h("summary", {}, t("save.breaking"), breakingMark),
    h("label", { class: "check" }, breaking, t("save.breaking_check")),
    field(t("save.breaking_text"), breakingText, t("save.breaking_hint")),
  );
  const ciSkip = h("input", { type: "checkbox", checked: defaults.ci_skip });
  const branch = h("input", { type: "text", value: defaults.branch, autocomplete: "off", spellcheck: "false" });
  const branchName = h("span", { class: "path" }, defaults.branch);
  const branchBox = h(
    "details",
    { class: "advanced" },
    h("summary", {}, t("meta.branch") + ": ", branchName),
    field(t("save.branch"), branch),
    h("p", { class: "muted" }, t(app.status.branch === defaults.branch ? "save.branch_current" : "save.branch_new")),
  );
  // Spaces are not allowed in branch names; an empty field means the proposed name.
  const chosenBranch = () => branch.value.trim().replace(/\s+/g, "-") || defaults.branch;
  branch.addEventListener("input", () => {
    branch.setCustomValidity("");
    branchName.textContent = chosenBranch();
  });
  const run = async () => {
    if (!message.value.trim()) return message.focus();
    const name = chosenBranch();
    if (!validBranchName(name)) {
      branchBox.open = true;
      branch.setCustomValidity(t("save.branch_invalid"));
      return branch.reportValidity();
    }
    closeDialog();
    const all = files.length === app.status.changed.length;
    const r = await call(
      "save",
      {
        dir: app.dir,
        message: message.value.trim(),
        details: details.value.trim(),
        kind: kind.value,
        breaking: breaking.checked,
        breaking_description: breaking.checked ? breakingText.value.trim() : "",
        ci_skip: ciSkip.checked,
        branch: name === defaults.branch ? null : name,
        files: all ? null : files.map((f) => f.path),
      },
      "busy.save",
    );
    if (r) toast(r.nothing_to_do ? t("done.nothing") : t("done.save", { branch: r.branch }), "ok");
    await refresh(false);
  };
  openDialog(
    t("save.title"),
    [
      field(t("save.message"), message, t("save.message_hint")),
      field(t("save.details"), details, t("save.details_hint")),
      field(t("save.kind"), kind),
      files.length
        ? h("div", { class: "field" }, h("span", {}, t("save.files", { n: files.length })), h("ul", { class: "file-list compact" }, files.map((c) => h("li", {}, kindBadge(c.kind), h("span", { class: "path" }, c.path)))))
        : null,
      h("label", { class: "check" }, ciSkip, t("save.ci_skip")),
      breakingBox,
      branchBox,
    ],
    [cancelButton(), h("button", { type: "button", class: "primary", onclick: run }, t("save.ok"))],
  );
}

async function publishDialog() {
  if (!app.info.has_token) return loginDialog(publishDialog);
  const defaults = await call("publish_defaults", { dir: app.dir });
  if (!defaults) return;
  const mr = app.status.merge_request;
  const unsaved = app.status.changed.length;
  // With squash the defaults already consider the title of the open request.
  const title = h("input", { type: "text", value: mr && mr.state === "open" && !defaults.squash ? mr.title : defaults.title });
  const description = h("textarea", { rows: defaults.squash ? 8 : 4 }, defaults.description);
  const chosen = new Set(defaults.reviewers.map((r) => r.replace(/^@/, "")));
  const people = h("div", { class: "people" }, h("p", { class: "muted" }, t("publish.loading")));
  const filter = h("input", { type: "search", placeholder: t("publish.filter") });
  const extra = h("input", { type: "text", placeholder: t("publish.add") });
  let candidates = [];
  const renderPeople = () => {
    const q = filter.value.trim().toLowerCase();
    const shown = candidates.filter((u) => !q || u.username.toLowerCase().includes(q) || u.name.toLowerCase().includes(q) || chosen.has(u.username));
    people.replaceChildren(
      ...shown.slice(0, 50).map((u) =>
        h(
          "label",
          { class: "check person" },
          h("input", { type: "checkbox", checked: chosen.has(u.username), onchange: (e) => (e.target.checked ? chosen.add(u.username) : chosen.delete(u.username)) }),
          h("span", {}, u.name || u.username),
          h("span", { class: "muted" }, "@" + u.username),
        ),
      ),
    );
  };
  filter.addEventListener("input", renderPeople);
  quietCall("reviewers", { dir: app.dir }).then((r) => {
    if (r.error) people.replaceChildren(h("p", { class: "note note-warn" }, r.error.message));
    else {
      candidates = r.result;
      renderPeople();
    }
  });
  const run = async () => {
    if (!title.value.trim()) return title.focus();
    const reviewers = [...chosen, ...extra.value.split(/[\s,;]+/).map((x) => x.replace(/^@/, "")).filter(Boolean)];
    closeDialog();
    const r = await call("publish", { dir: app.dir, title: title.value.trim(), description: description.value, reviewers }, "busy.publish");
    if (r) {
      toast(t(r.created ? "done.publish_created" : "done.publish_updated", { ref: `${r.reference} ${r.merge_request.title}` }), "ok");
      for (const w of r.warnings) toast(w, "error");
    }
    await refresh(false);
  };
  openDialog(
    t("publish.title"),
    [
      unsaved ? h("p", { class: "note" }, t("publish.unsaved", { n: unsaved })) : null,
      defaults.squash ? h("p", { class: "muted" }, t("publish.squash")) : null,
      field(t("publish.request_title"), title),
      field(t("publish.description"), description),
      h("div", { class: "field" }, h("span", {}, t("publish.reviewers")), filter, people, extra),
    ],
    [cancelButton(), h("button", { type: "button", class: "primary", onclick: run }, t("publish.ok"))],
  );
}

function loginDialog(then) {
  const i = app.info;
  const token = h("input", { type: "password", autocomplete: "off", spellcheck: "false" });
  const run = async () => {
    if (!token.value.trim()) return token.focus();
    const value = token.value.trim();
    closeDialog();
    const user = await call("login", { dir: app.dir, token: value }, "busy.login");
    if (!user) return;
    toast(t("done.login", { user: user.name || user.username }), "ok");
    app.info = await call("repo_info", { dir: app.dir });
    renderFooter();
    if (typeof then === "function") then();
  };
  openDialog(
    t("login.title"),
    [
      h("p", {}, t("login.text", { server: serverName() })),
      h("p", {}, t(i.provider === "github" ? "login.github" : "login.gitlab")),
      i.token_page ? h("p", {}, h("button", { type: "button", onclick: () => backend.openUrl(i.token_page) }, t("login.open") + " ↗")) : null,
      field(t("login.token"), token),
      h("p", { class: "muted" }, t("login.stored")),
    ],
    [cancelButton(), h("button", { type: "button", class: "primary", onclick: run }, t("login.ok"))],
  );
}

async function logout() {
  if ((await call("logout", { dir: app.dir })) === null) return;
  toast(t("done.logout"), "ok");
  app.info = await call("repo_info", { dir: app.dir });
  renderFooter();
}

function cloneDialog() {
  const url = h("input", { type: "url", placeholder: "https://gitlab.example.com/group/project.git" });
  const parent = h("input", { type: "text", value: backend.load("cloneParent") || "" });
  const name = h("input", { type: "text" });
  url.addEventListener("input", () => {
    const guess = url.value.trim().replace(/\.git$/, "").split(/[/:]/).pop();
    if (guess && (!name.value || name.dataset.auto)) {
      name.value = guess;
      name.dataset.auto = "1";
    }
  });
  name.addEventListener("input", () => delete name.dataset.auto);
  const browse = async () => {
    const dir = await backend.pickFolder(t("pick.parent"));
    if (dir) parent.value = dir;
  };
  const run = async () => {
    if (!url.value.trim()) return url.focus();
    if (!parent.value.trim()) return browse();
    if (!name.value.trim()) return name.focus();
    const base = parent.value.trim().replace(/[\\/]+$/, "");
    const sep = base.includes("\\") ? "\\" : "/";
    const target = base + sep + name.value.trim();
    backend.save("cloneParent", base);
    closeDialog();
    const path = await call("clone", { url: url.value.trim(), target }, "busy.clone");
    if (path) await openRepo(path);
  };
  openDialog(
    t("clone.title"),
    [
      field(t("clone.url"), url),
      h("div", { class: "field" }, h("span", {}, t("clone.parent")), h("div", { class: "row" }, parent, h("button", { type: "button", onclick: browse }, t("clone.browse")))),
      field(t("clone.name"), name),
    ],
    [cancelButton(), h("button", { type: "button", class: "primary", onclick: run }, t("clone.ok"))],
  );
}

// ---------------------------------------------------------------- start

const THEMES = ["system", "light", "dark"];

function renderThemeChoice() {
  const select = $("theme");
  select.setAttribute("aria-label", t("theme.label"));
  select.title = t("theme.label");
  select.replaceChildren(...THEMES.map((v) => h("option", { value: v, selected: v === window.rudiTheme.get() }, t("theme." + v))));
}

// VS Code decides the theme of its webviews; the desktop app offers a choice.
function setupTheme() {
  if (backend.kind === "vscode" || !window.rudiTheme) return;
  const select = $("theme");
  renderThemeChoice();
  select.hidden = false;
  select.addEventListener("change", () => {
    window.rudiTheme.set(select.value);
    backend.save("theme", select.value);
    backend.setTheme(select.value).catch(() => {});
  });
  backend.setTheme(window.rudiTheme.get()).catch(() => {});
}

function setupLanguage() {
  const select = $("language");
  select.replaceChildren(...languages().map((l) => h("option", { value: l, selected: l === language() }, l.toUpperCase())));
  select.addEventListener("change", () => {
    setLanguage(select.value);
    backend.save("language", select.value);
    applyStaticTexts();
    if (!$("theme").hidden) renderThemeChoice();
    renderWorkflowChoice();
    renderFooter();
    if (app.status) renderRepo();
    else renderWelcome();
  });
}

async function start() {
  setLanguage(backend.load("language") || defaultLanguage());
  applyStaticTexts();
  setupLanguage();
  setupTheme();
  renderLog();
  $("repo-button").addEventListener("click", toggleMenu);
  $("workflow").addEventListener("change", selectWorkflow);
  document.addEventListener("click", (e) => {
    if (!e.target.closest(".repo-picker")) closeMenu();
  });
  $("log-toggle").addEventListener("click", () => {
    const log = $("log");
    log.hidden = !log.hidden;
    $("log-toggle").setAttribute("aria-expanded", String(!log.hidden));
  });
  // Files are edited in other programs: look again when the window gets the focus.
  window.addEventListener("focus", () => refresh(false));
  backend.onOpenFolder((dir) => openRepo(dir));
  const first = await backend.initialFolder().catch(() => null);
  const last = backend.load("last");
  if (first) openRepo(first);
  else if (last && backend.kind !== "vscode") openRepo(last, true);
  else renderWelcome();
}

start();
