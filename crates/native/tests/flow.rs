//! End-to-end test of the workflow with real git repositories (a bare "server" repository) and a
//! fake forge.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use rudi_git::forge::MergeRequestQuery;
use rudi_git::{
    ChangeKind, Forge, GetLatestOptions, MergeRequest, MergeRequestDraft, MergeRequestState, Profile, PublishOptions, SaveOptions, State, StatusOptions, User,
    WorkingCopy, api,
};
use rudi_git_native::{NativeHost, block_on};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn configure(dir: &Path, name: &str) {
    git(dir, &["config", "user.name", name]);
    git(dir, &["config", "user.email", &format!("{}@example.com", name.split(' ').next().unwrap().to_lowercase())]);
    git(dir, &["config", "commit.gpgsign", "false"]);
    git(dir, &["config", "core.autocrlf", "false"]);
}

const CONFIG: &str =
    "[forge]\nprovider = \"gitlab\"\nurl = \"https://gitlab.example.com\"\nproject = \"group/app\"\ntoken = \"none\"\n\n[content]\npaths = [\"docs\"]\n";

fn host() -> NativeHost {
    NativeHost::new(false).with_config_dir(None)
}

fn detect(dir: &Path) -> WorkingCopy<NativeHost> {
    block_on(WorkingCopy::detect(host(), dir, &Profile::rudi())).unwrap()
}

/// Server repository, a developer's clone (seeded with content) and the editor's clone.
fn setup(tmp: &Path) -> (PathBuf, PathBuf) {
    let server = tmp.join("server.git");
    let dev = tmp.join("dev");
    let work = tmp.join("work");
    std::fs::create_dir_all(&server).unwrap();
    std::fs::create_dir_all(dev.join("docs")).unwrap();
    std::fs::create_dir_all(dev.join(".config")).unwrap();
    git(&server, &["init", "-q", "--bare", "-b", "main"]);
    let out = Command::new("git").arg("--git-dir").arg(&server).args(["config", "receive.advertisePushOptions", "true"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    git(&dev, &["init", "-q", "-b", "main"]);
    configure(&dev, "Dev Eloper");
    std::fs::write(dev.join(".config").join("rudi.toml"), CONFIG).unwrap();
    std::fs::write(dev.join("docs").join("index.md"), "# Hello\n").unwrap();
    std::fs::write(dev.join("README.txt"), "app\n").unwrap();
    git(&dev, &["add", "-A"]);
    git(&dev, &["commit", "-q", "-m", "init"]);
    git(&dev, &["remote", "add", "origin", server.to_str().unwrap()]);
    git(&dev, &["push", "-q", "origin", "main"]);
    // autocrlf must already apply to the checkout (Windows runners default to `true`).
    git(tmp, &["clone", "-q", "-c", "core.autocrlf=false", server.to_str().unwrap(), work.to_str().unwrap()]);
    configure(&work, "Anna Müller");
    (dev, work)
}

#[derive(Default)]
struct FakeForge {
    requests: Mutex<Vec<MergeRequest>>,
    drafts: Mutex<Vec<MergeRequestDraft>>,
}

impl FakeForge {
    fn mr(iid: u64, d: &MergeRequestDraft) -> MergeRequest {
        MergeRequest {
            iid,
            title: d.title.clone(),
            description: d.description.clone(),
            url: format!("https://gitlab.example.com/group/app/-/merge_requests/{iid}"),
            state: MergeRequestState::Open,
            source_branch: d.source_branch.clone(),
            target_branch: d.target_branch.clone(),
            author: None,
            reviewers: Vec::new(),
            assignees: Vec::new(),
        }
    }
}

impl Forge for FakeForge {
    fn name(&self) -> &'static str {
        "Fake"
    }
    async fn current_user(&self) -> rudi_git::Result<User> {
        Ok(User { id: 1, username: "anna".into(), name: "Anna Müller".into() })
    }
    async fn members(&self) -> rudi_git::Result<Vec<User>> {
        Ok(vec![User { id: 2, username: "bob".into(), name: "Bob".into() }, User { id: 3, username: "dev".into(), name: "Dev Eloper".into() }])
    }
    async fn merge_requests(&self, q: &MergeRequestQuery) -> rudi_git::Result<Vec<MergeRequest>> {
        let all = self.requests.lock().unwrap();
        Ok(all.iter().filter(|m| q.source_branch.as_ref().is_none_or(|s| *s == m.source_branch)).cloned().collect())
    }
    async fn create_merge_request(&self, d: &MergeRequestDraft) -> rudi_git::Result<MergeRequest> {
        self.drafts.lock().unwrap().push(d.clone());
        let mut all = self.requests.lock().unwrap();
        let mr = Self::mr(all.len() as u64 + 1, d);
        all.push(mr.clone());
        Ok(mr)
    }
    async fn update_merge_request(&self, iid: u64, d: &MergeRequestDraft) -> rudi_git::Result<MergeRequest> {
        self.drafts.lock().unwrap().push(d.clone());
        let mr = Self::mr(iid, d);
        self.requests.lock().unwrap()[iid as usize - 1] = mr.clone();
        Ok(mr)
    }
    async fn squash_keeps_description(&self) -> rudi_git::Result<Option<bool>> {
        Ok(Some(false)) // the template of a new GitLab project
    }
}

/// Publish: create, then update the merge request.
fn check_publish(wf: &WorkingCopy<NativeHost>, branch: &str) {
    let forge = FakeForge::default();
    let mut popts = block_on(wf.publish_defaults());
    popts.reviewers = vec!["@bob".into()];
    let published = block_on(wf.publish(&forge, &popts)).unwrap();
    assert!(published.created);
    assert_eq!(published.reference, "!1");
    let republished = block_on(wf.publish(&forge, &PublishOptions { title: "New title".into(), ..popts.clone() })).unwrap();
    assert!(!republished.created);
    let drafts = forge.drafts.lock().unwrap().clone();
    assert_eq!((drafts[0].source_branch.as_str(), drafts[0].target_branch.as_str()), (branch, "main"));
    assert_eq!(drafts[0].reviewers, ["bob"]);
    assert!(drafts[0].assignees.is_empty(), "reviewers by default");
    assert_eq!(drafts[1].title, "New title");
    let candidates = block_on(wf.reviewer_candidates(&forge)).unwrap();
    assert_eq!(candidates[0].username, "dev", "recent committers of the changed files come first");
}

#[test]
fn get_save_publish_cycle() {
    let tmp = tempfile::tempdir().unwrap();
    let (dev, work) = setup(tmp.path());
    assert!(detect(&dev).configured(), "the developer clone is configured as well");
    let not_a_repo = block_on(WorkingCopy::detect(host(), tmp.path(), &Profile::rudi())).err().unwrap();
    assert_eq!(not_a_repo.kind(), "not_a_repository");
    let wf = detect(&work.join("docs"));
    assert_eq!(block_on(wf.default_branch()), "main");
    let st = block_on(wf.status(StatusOptions::default())).unwrap();
    assert_eq!((st.state, st.branch.as_deref()), (State::UpToDate, Some("main")));

    // Edit: content files are saved, other files are not.
    std::fs::write(work.join("docs").join("index.md"), "# Hello world\n").unwrap();
    std::fs::write(work.join("docs").join("new page.md"), "New\n").unwrap();
    std::fs::write(work.join("notes.txt"), "private\n").unwrap();
    let st = block_on(wf.status(StatusOptions::default())).unwrap();
    assert_eq!(st.state, State::Modified);
    let changed: Vec<(&str, ChangeKind)> = st.changed.iter().map(|c| (c.path.as_str(), c.kind)).collect();
    assert_eq!(changed, [("docs/index.md", ChangeKind::Modified), ("docs/new page.md", ChangeKind::Added)]);
    assert_eq!(st.other_changes.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["notes.txt"]);

    // Save only a selection first: new personal branch, commit, push (with the GitLab push option ci.skip).
    let mut opts: SaveOptions = block_on(wf.save_defaults());
    assert_eq!(opts.message, "update content");
    opts.ci_skip = true;
    let unknown = SaveOptions { files: Some(vec!["notes.txt".into()]), ..opts.clone() };
    assert!(block_on(wf.save(&unknown)).is_err(), "only changed content can be selected");
    let saved = block_on(wf.save(&SaveOptions { files: Some(vec!["docs/index.md".into()]), ..opts.clone() })).unwrap();
    assert!(saved.created_branch && saved.pushed);
    assert!(saved.branch.starts_with("changes/anna.mueller/"), "{}", saved.branch);
    assert_eq!(git(&work, &["log", "-1", "--format=%s"]), "docs: update content");
    assert_eq!(git(&work, &["show", "--name-only", "--format=", "HEAD"]), "docs/index.md");
    assert!(git(&work, &["ls-remote", "--heads", "origin"]).contains(&saved.branch));
    // The rest of the content follows on the same branch.
    let again = block_on(wf.save(&opts)).unwrap();
    assert!(!again.created_branch && again.pushed && again.branch == saved.branch);
    let rest = git(&work, &["status", "--porcelain"]);
    assert!(rest.contains("notes.txt") && !rest.contains("docs/"), "{rest}");
    let st = block_on(wf.status(StatusOptions::default())).unwrap();
    assert_eq!(st.state, State::Saved);
    assert!(block_on(wf.save(&opts)).unwrap().nothing_to_do);

    check_publish(&wf, &saved.branch);
    let st = block_on(wf.status(StatusOptions::default())).unwrap();
    assert_eq!((st.state, st.merge_request.as_ref().map(|m| m.iid)), (State::InReview, Some(1)), "remembered offline");

    // The merge request is merged and the branch removed on the server.
    git(&dev, &["push", "-q", "origin", "--delete", &saved.branch]);
    let st = block_on(wf.status(StatusOptions { fetch: true, online: false })).unwrap();
    assert_eq!(st.state, State::Published);
    assert!(block_on(wf.save(&opts)).is_err(), "saving to a published branch is refused");

    // Get the latest version: local leftovers are set aside, the default branch is checked out.
    let fetched = block_on(wf.get_latest(&GetLatestOptions::default())).unwrap();
    assert_eq!(fetched.target, "main");
    assert!(fetched.backup.is_some(), "notes.txt was stashed");
    assert!(!work.join("notes.txt").exists());
    assert!(git(&work, &["stash", "list"]).contains("rudi backup"));
    assert_eq!(block_on(wf.status(StatusOptions::default())).unwrap().state, State::UpToDate);

    // A specific version is read-only.
    let first = git(&work, &["rev-list", "--max-parents=0", "HEAD"]);
    let fetched = block_on(wf.get_latest(&GetLatestOptions { commit: Some(first), ..Default::default() })).unwrap();
    assert!(fetched.backup.is_none());
    assert_eq!(block_on(wf.status(StatusOptions::default())).unwrap().state, State::Detached);
    assert!(!wf.take_log().is_empty());
}

/// Files the user does not want to save (backups, generated images) do not block the review, and
/// saving stays possible while the merge request is open.
#[test]
fn review_with_unsaved_files_and_save_afterwards() {
    let tmp = tempfile::tempdir().unwrap();
    let (_dev, work) = setup(tmp.path());
    let wf = detect(&work);
    let status = || block_on(wf.status(StatusOptions::default())).unwrap();
    let save = |file: &str| block_on(wf.save(&SaveOptions { message: "Edit".into(), files: Some(vec![file.into()]), ..Default::default() })).unwrap();
    let forge = FakeForge::default();
    let popts = block_on(wf.publish_defaults());

    std::fs::write(work.join("docs").join("index.md"), "# Edited\n").unwrap();
    std::fs::write(work.join("docs").join("index.bak"), "backup\n").unwrap();
    assert!(!status().can_review, "nothing saved yet");
    assert!(block_on(wf.publish(&forge, &popts)).is_err());

    let saved = save("docs/index.md");
    let st = status();
    assert_eq!((st.state, st.can_review, st.changed.len()), (State::Modified, true, 1));
    assert!(st.hint.contains("ask for a review"), "{}", st.hint);
    assert!(block_on(wf.publish(&forge, &popts)).unwrap().created);
    assert!(work.join("docs").join("index.bak").exists());

    // Save again into the open merge request; the backup still stays local.
    std::fs::write(work.join("docs").join("index.md"), "# Edited again\n").unwrap();
    let st = status();
    assert_eq!((st.state, st.can_review), (State::Modified, true));
    assert!(st.hint.contains("in review"), "{}", st.hint);
    let again = save("docs/index.md");
    assert!(again.pushed && !again.created_branch && again.branch == saved.branch);
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), git(&work, &["ls-remote", "origin", &format!("refs/heads/{}", saved.branch)])[..40]);
    assert_eq!(status().changed.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["docs/index.bak"]);
    assert!(!block_on(wf.publish(&forge, &popts)).unwrap().created, "the open merge request is updated");

    // A commit that did not reach the server blocks the review until it is sent; no file is needed for that.
    git(&work, &["commit", "-q", "--allow-empty", "-m", "local"]);
    assert!(!status().can_review);
    assert!(block_on(wf.publish(&forge, &popts)).is_err());
    assert!(block_on(wf.save(&SaveOptions { files: Some(Vec::new()), ..Default::default() })).unwrap().pushed);
    assert!(status().can_review);
}

/// Commits combined when merging: the server makes the remaining commit from title and
/// description, so both tell the most significant type and the breaking changes.
#[test]
fn squash_message_from_the_commits() {
    let tmp = tempfile::tempdir().unwrap();
    let (_dev, work) = setup(tmp.path());
    std::fs::create_dir_all(work.join(".git").join("rudi")).unwrap();
    std::fs::write(work.join(".git").join("rudi").join("local.toml"), "[publish]\nsquash = true\ndescription = \"\"\n").unwrap();
    let wf = detect(&work);
    let forge = FakeForge::default();
    let save = |prefix: &str, message: &str, opts: SaveOptions| {
        std::fs::write(work.join("docs").join("index.md"), format!("# {message}\n")).unwrap();
        block_on(wf.save(&SaveOptions { prefix: prefix.into(), message: message.into(), ..opts })).unwrap()
    };
    let status = || block_on(wf.status(StatusOptions::default())).unwrap();
    let publish = || block_on(wf.publish(&forge, &block_on(wf.publish_defaults()))).unwrap();

    save("docs", "describe backups", SaveOptions { details: "First line.\n\nSecond paragraph.".into(), ..Default::default() });
    assert_eq!(git(&work, &["log", "-1", "--format=%s|%b"]), "docs: describe backups|First line.\n\nSecond paragraph.");
    let first = publish();
    assert_eq!((first.merge_request.title.as_str(), first.warnings.len()), ("docs: describe backups", 0));
    assert_eq!(first.merge_request.description, "First line.\n\nSecond paragraph.");
    assert!(status().warnings.is_empty());

    // Saving into the open merge request: its title no longer tells the truth.
    save("feat", "add chapter", SaveOptions::default());
    assert!(status().warnings.iter().any(|w| w.contains("no longer fits")), "{:?}", status().warnings);
    let second = publish();
    assert!(!second.created);
    assert_eq!(second.merge_request.title, "feat: add chapter");
    assert_eq!(second.merge_request.description, "- docs: describe backups\n- feat: add chapter");
    assert!(status().warnings.is_empty());

    save("fix", "rename page", SaveOptions { breaking: true, breaking_description: "links change".into(), ..Default::default() });
    assert_eq!(git(&work, &["log", "-1", "--format=%B"]), "fix: rename page\n\nBREAKING CHANGE: links change");
    assert_eq!(status().warnings.len(), 1);
    let third = publish();
    assert_eq!(third.merge_request.title, "feat: add chapter");
    assert!(third.merge_request.description.ends_with("- fix: rename page\n\nBREAKING CHANGE: links change"), "{}", third.merge_request.description);
    assert!(third.warnings[0].contains("uses only the title"), "{:?}", third.warnings);
    assert!(status().warnings.is_empty());
    let without = PublishOptions { description: "My text".into(), ..block_on(wf.publish_defaults()) };
    assert!(block_on(wf.publish(&forge, &without)).unwrap().warnings[0].contains("most significant change"));
}

/// "Get latest version" of another branch or a tag, and saving into a branch with a chosen name.
#[test]
fn other_versions_and_branch_names() {
    let tmp = tempfile::tempdir().unwrap();
    let (dev, work) = setup(tmp.path());
    git(&dev, &["tag", "v1"]);
    git(&dev, &["switch", "-q", "-c", "develop"]);
    std::fs::write(dev.join("docs").join("index.md"), "# Develop\n").unwrap();
    git(&dev, &["commit", "-q", "-am", "develop"]);
    git(&dev, &["push", "-q", "origin", "develop", "v1"]);
    // A tag that is not part of any branch is not fetched automatically.
    git(&dev, &["commit", "-q", "--allow-empty", "-m", "hotfix"]);
    git(&dev, &["tag", "v1.1"]);
    git(&dev, &["push", "-q", "origin", "v1.1"]);
    let wf = detect(&work);
    let get = |branch: Option<&str>, commit: Option<&str>| {
        block_on(wf.get_latest(&GetLatestOptions { branch: branch.map(Into::into), commit: commit.map(Into::into), ..Default::default() }))
    };
    let content = || std::fs::read_to_string(work.join("docs").join("index.md")).unwrap();

    // A typing mistake must not set the changes aside.
    std::fs::write(work.join("docs").join("index.md"), "# Mine\n").unwrap();
    assert!(get(None, Some("v9")).unwrap_err().to_string().contains("v9"));
    assert!(get(Some("nothing"), None).is_err());
    assert_eq!(content(), "# Mine\n");
    assert_eq!(git(&work, &["stash", "list"]), "");

    assert_eq!(get(Some("develop"), None).unwrap().target, "develop");
    assert_eq!(content(), "# Develop\n");
    get(None, Some("v1.1")).unwrap();
    get(None, Some("v1")).unwrap();
    assert_eq!(content(), "# Hello\n");
    let versions = block_on(wf.versions());
    assert_eq!(versions.branches, ["main", "develop"], "the default branch comes first");
    assert!(versions.tags.contains(&"v1".to_string()) && versions.tags.contains(&"v1.1".to_string()), "{:?}", versions.tags);

    // Save from the default branch: names that are in use are refused before anything is committed.
    get(None, None).unwrap();
    assert!(block_on(wf.save_branch()).starts_with("changes/anna.mueller/"));
    std::fs::write(work.join("docs").join("index.md"), "# Mine\n").unwrap();
    let save = |branch: &str| block_on(wf.save(&SaveOptions { message: "Edit".into(), branch: Some(branch.into()), ..Default::default() }));
    for taken in ["main", "develop"] {
        assert!(save(taken).unwrap_err().to_string().contains("already exists"), "{taken}");
    }
    assert!(save("not valid").is_err());
    assert_eq!(git(&work, &["branch", "--show-current"]), "main");
    assert_eq!(block_on(wf.status(StatusOptions::default())).unwrap().unpushed, 0);
    let saved = save("topic/FAQ-12").unwrap();
    assert!(saved.created_branch && saved.pushed && saved.branch == "topic/FAQ-12");
    // From now on this is the current branch, also when it is named again.
    assert_eq!(block_on(wf.save_branch()), "topic/FAQ-12");
    std::fs::write(work.join("docs").join("index.md"), "# Mine again\n").unwrap();
    assert!(!save("topic/FAQ-12").unwrap().created_branch);
}

const WORKFLOWS: &str = r#"[forge]
provider = "gitlab"
url = "https://gitlab.example.com"
project = "group/app"
token = "none"
[git]
default_branch = "develop"
[content]
paths = ["docs"]
[workflows.rc]
label = "Release 2.4"
git.default_branch = "rc/2.4"
save.semantic_prefix = "fix"
[workflows.old]
hidden = true
"#;

/// The branches `develop` (standard workflow) and `rc/2.4`, whose configuration is `rc_config`.
fn setup_workflows(tmp: &Path, rc_config: &str) -> (PathBuf, PathBuf) {
    let (dev, work) = setup(tmp);
    let commit = |branch: &str, config: &str| {
        git(&dev, &["switch", "-q", "-c", branch, "main"]);
        std::fs::write(dev.join(".config").join("rudi.toml"), config).unwrap();
        std::fs::write(dev.join("docs").join("index.md"), format!("# {branch}\n")).unwrap();
        git(&dev, &["commit", "-q", "-am", branch]);
        git(&dev, &["push", "-q", "origin", branch]);
    };
    commit("rc/2.4", rc_config);
    commit("develop", WORKFLOWS);
    git(&work, &["fetch", "-q"]);
    git(&work, &["switch", "-q", "develop"]);
    (dev, work)
}

fn status_of(work: &Path) -> rudi_git::Status {
    block_on(detect(work).status(StatusOptions::default())).unwrap()
}

/// Id and base branch of the workflow that applies, and the id of the next one.
fn workflow_of(st: &rudi_git::Status) -> (Option<&str>, &str, Option<Option<&str>>) {
    (st.workflow.id.as_deref(), st.workflow.base_branch.as_str(), st.next_workflow.as_ref().map(|w| w.id.as_deref()))
}

fn edit_and_save(work: &Path, text: &str) -> rudi_git::SaveReport {
    std::fs::write(work.join("docs").join("index.md"), text).unwrap();
    let wf = detect(work);
    block_on(wf.save(&block_on(wf.save_defaults()))).unwrap()
}

#[test]
fn named_workflows() {
    let tmp = tempfile::tempdir().unwrap();
    let (dev, work) = setup_workflows(tmp.path(), WORKFLOWS);
    let st = status_of(&work);
    assert_eq!((workflow_of(&st), st.state), ((None, "develop", None), State::UpToDate));
    assert!(st.warnings.is_empty(), "{:?}", st.warnings);
    let items = block_on(detect(&work).workflows());
    let ids: Vec<_> = items.iter().map(|w| (w.id.as_deref(), w.label.as_str(), w.selected)).collect();
    assert_eq!(ids, [(None, "Standard", true), (Some("rc"), "Release 2.4", false)], "hidden ones are not offered");
    assert!(!work.join(".git").join("rudi").exists(), "nothing is written without a choice");

    // Selecting only changes the setting: what is edited now still belongs to develop.
    assert!(block_on(detect(&work).select_workflow(Some("typo"))).unwrap_err().to_string().contains("standard, rc"));
    std::fs::write(work.join("docs").join("index.md"), "# for develop\n").unwrap();
    block_on(detect(&work).select_workflow(Some("rc"))).unwrap();
    assert_eq!(std::fs::read_to_string(work.join("docs").join("index.md")).unwrap(), "# for develop\n");
    assert_eq!(workflow_of(&status_of(&work)), (None, "develop", Some(Some("rc"))));
    let first = edit_and_save(&work, "# for develop\n");
    assert!(first.created_branch && first.message.starts_with("docs: "), "{first:?}");
    let st = status_of(&work);
    assert_eq!((workflow_of(&st), st.can_review), ((None, "develop", Some(Some("rc"))), true));
    let forge = FakeForge::default();
    let publish = || {
        let wf = detect(&work);
        block_on(wf.publish(&forge, &block_on(wf.publish_defaults()))).unwrap();
        forge.drafts.lock().unwrap().last().unwrap().target_branch.clone()
    };
    assert_eq!(publish(), "develop");

    // The next "get latest version" switches.
    assert_eq!(block_on(detect(&work).versions()).branches[0], "rc/2.4");
    assert_eq!(block_on(detect(&work).get_latest(&GetLatestOptions::default())).unwrap().target, "rc/2.4");
    let st = status_of(&work);
    assert_eq!((workflow_of(&st), st.state), ((Some("rc"), "rc/2.4", None), State::UpToDate));
    let second = edit_and_save(&work, "# for the release\n");
    assert!(second.created_branch && second.branch != first.branch && second.message.starts_with("fix: "), "{second:?}");
    assert_eq!(git(&work, &["merge-base", "HEAD", "origin/rc/2.4"]), git(&work, &["rev-parse", "origin/rc/2.4"]));
    assert_eq!(publish(), "rc/2.4");

    // The branch keeps its workflow when another one is selected, and so does the first branch.
    block_on(detect(&work).select_workflow(None)).unwrap();
    assert!(!work.join(".git").join("rudi").join("local.toml").exists(), "nothing left to store");
    assert_eq!(workflow_of(&status_of(&work)), (Some("rc"), "rc/2.4", Some(None)));
    assert_eq!(publish(), "rc/2.4");
    git(&work, &["switch", "-q", &first.branch]);
    assert_eq!(workflow_of(&status_of(&work)), (None, "develop", None));

    // Switching without changes: the status asks for the latest version.
    block_on(detect(&work).get_latest(&GetLatestOptions::default())).unwrap();
    block_on(detect(&work).select_workflow(Some("rc"))).unwrap();
    let st = status_of(&work);
    assert_eq!(st.state, State::UpdateAvailable);
    assert!(st.hint.contains("Release 2.4"), "{}", st.hint);

    // The release is over.
    git(&dev, &["push", "-q", "origin", "--delete", "rc/2.4"]);
    let st = block_on(detect(&work).status(StatusOptions { fetch: true, online: false })).unwrap();
    assert!(st.warnings.iter().any(|w| w.contains("rc/2.4") && w.contains("Release 2.4")), "{:?}", st.warnings);
}

#[test]
fn workflow_for_one_call() {
    let tmp = tempfile::tempdir().unwrap();
    let (_dev, work) = setup_workflows(tmp.path(), WORKFLOWS);
    let dir = work.to_string_lossy().to_string();
    let call = |method: &str, p: serde_json::Value| {
        let mut p = p;
        p["dir"] = dir.clone().into();
        block_on(api::call(host(), &Profile::rudi(), method, p))
    };
    assert!(call("status", serde_json::json!({ "workflow": "typo" })).error.unwrap().message.contains("typo"));
    // Changes made on develop cannot go into the release.
    std::fs::write(work.join("docs").join("index.md"), "# edited\n").unwrap();
    let refused = call("save", serde_json::json!({ "workflow": "rc" })).error.unwrap();
    assert!(refused.message.contains("Release 2.4"), "{}", refused.message);
    assert_eq!(git(&work, &["branch", "--show-current"]), "develop");
    git(&work, &["checkout", "-q", "."]);

    assert_eq!(call("get_latest", serde_json::json!({ "workflow": "rc" })).result.unwrap()["target"], "rc/2.4");
    let st = call("status", serde_json::json!({})).result.unwrap();
    assert_eq!((&st["workflow"]["id"], &st["next_workflow"]["base_branch"]), (&"rc".into(), &"develop".into()), "the selection is unchanged");
    let info = call("repo_info", serde_json::json!({})).result.unwrap();
    assert_eq!((&info["workflow"]["label"], &info["workflows"][0]["selected"]), (&"Release 2.4".into(), &true.into()));
    assert!(call("select_workflow", serde_json::json!({ "id": "rc" })).error.is_none());
    assert_eq!(call("workflows", serde_json::json!({})).result.unwrap()[1]["selected"], true);
}

/// The release branch was created before the workflow was added to the configuration.
#[test]
fn base_branch_without_the_workflow() {
    let tmp = tempfile::tempdir().unwrap();
    let (_dev, work) = setup_workflows(tmp.path(), CONFIG);
    block_on(detect(&work).select_workflow(Some("rc"))).unwrap();
    block_on(detect(&work).get_latest(&GetLatestOptions::default())).unwrap();
    let st = status_of(&work);
    assert_eq!((workflow_of(&st), st.state), ((Some("rc"), "rc/2.4", None), State::UpToDate));
    assert!(st.warnings.iter().any(|w| w.contains("\"rc\"")), "{:?}", st.warnings);
    assert!(block_on(detect(&work).workflows()).iter().any(|w| w.id.as_deref() == Some("rc") && w.selected));
    // Never commit to the release branch itself.
    let saved = edit_and_save(&work, "# for the release\n");
    assert!(saved.created_branch && saved.branch != "rc/2.4", "{saved:?}");
    assert_eq!(block_on(detect(&work).publish_defaults()).target, "rc/2.4");
    block_on(detect(&work).select_workflow(None)).unwrap();
    assert_eq!(block_on(detect(&work).get_latest(&GetLatestOptions::default())).unwrap().target, "main", "the configuration of this branch");
}

/// The branches of [`setup_workflows`] with the workflow "translations" in the configuration, and a
/// program that prefers it.
fn setup_preferred(tmp: &Path, translations: &str) -> (PathBuf, PathBuf) {
    let (dev, work) = setup_workflows(tmp, WORKFLOWS);
    git(&dev, &["branch", "-q", "l10n-base", "rc/2.4"]);
    git(&dev, &["push", "-q", "origin", "l10n-base"]);
    std::fs::write(dev.join(".config").join("rudi.toml"), format!("{WORKFLOWS}{translations}")).unwrap();
    git(&dev, &["commit", "-q", "--allow-empty", "-am", "translations"]);
    git(&dev, &["push", "-q", "origin", "develop"]);
    git(&work, &["pull", "-q"]);
    (dev, work)
}

const TRANSLATIONS: &str = "[workflows.translations]\nlabel = \"Translations\"\ngit.default_branch = \"l10n-base\"\n";

/// Like `detect`, for a program that prefers the workflow "translations".
fn detect_preferred(dir: &Path) -> WorkingCopy<NativeHost> {
    let mut profile = susi();
    profile.preferred_workflow = Some("translations".into());
    block_on(WorkingCopy::detect_configured(host(), dir, &profile)).unwrap().expect("configured")
}

fn selected_of(wf: &WorkingCopy<NativeHost>) -> (Option<String>, String) {
    let mut items = block_on(wf.workflows()).into_iter().filter(|w| w.selected);
    let item = items.next().unwrap();
    assert!(items.next().is_none(), "only one is selected");
    (item.id, item.base_branch)
}

#[test]
fn preferred_workflow() {
    let tmp = tempfile::tempdir().unwrap();
    let (_dev, work) = setup_preferred(tmp.path(), TRANSLATIONS);
    let local = work.join(".git").join("susi").join("local.toml");
    let status = || block_on(detect_preferred(&work).status(StatusOptions::default())).unwrap();
    let get = || block_on(detect_preferred(&work).get_latest(&GetLatestOptions::default())).unwrap().target;
    let translations = (Some("translations".to_string()), "l10n-base".to_string());

    assert_eq!(selected_of(&detect_preferred(&work)), translations);
    assert_eq!(selected_of(&detect(&work)), (None, "develop".into()), "Rudi prefers nothing");
    assert!(!local.exists(), "a preference is no choice");

    // Changes that started on develop belong to the standard workflow and can still be saved.
    std::fs::write(work.join("docs").join("index.md"), "# for develop\n").unwrap();
    let wf = detect_preferred(&work);
    let saved = block_on(wf.save(&block_on(wf.save_defaults()))).unwrap();
    assert!(saved.created_branch && saved.pushed, "{saved:?}");
    assert_eq!(workflow_of(&status()), (None, "develop", Some(Some("translations"))));
    std::fs::write(work.join("docs").join("index.md"), "# again\n").unwrap();
    let wf = detect_preferred(&work);
    assert_eq!(block_on(wf.save(&block_on(wf.save_defaults()))).unwrap().branch, saved.branch);
    assert_eq!(block_on(detect_preferred(&work).publish_defaults()).target, "develop");

    // The configuration of l10n-base does not know the workflow yet: it applies all the same.
    assert_eq!(get(), "l10n-base");
    assert_eq!(workflow_of(&status()), (Some("translations"), "l10n-base", None));
    assert_eq!(get(), "l10n-base", "no switching back and forth");

    // The standard workflow chosen on purpose stays chosen.
    block_on(detect_preferred(&work).select_workflow(None)).unwrap();
    assert!(std::fs::read_to_string(&local).unwrap().contains("workflow = \"standard\""));
    assert_eq!(get(), "develop");
    assert_eq!(get(), "develop");
    assert_eq!(selected_of(&detect_preferred(&work)), (None, "develop".into()));
    assert_eq!(workflow_of(&status()), (None, "develop", None));

    // And so does any other one.
    block_on(detect_preferred(&work).select_workflow(Some("rc"))).unwrap();
    assert_eq!(selected_of(&detect_preferred(&work)), (Some("rc".into()), "rc/2.4".into()));
    assert_eq!(get(), "rc/2.4");
    assert_eq!(workflow_of(&status()), (Some("rc"), "rc/2.4", None));
}

#[test]
fn preferred_workflow_missing_or_hidden() {
    for config in ["", "[workflows.translations]\nhidden = true\ngit.default_branch = \"l10n-base\"\n"] {
        let tmp = tempfile::tempdir().unwrap();
        let (_dev, work) = setup_preferred(tmp.path(), config);
        let wf = detect_preferred(&work);
        assert_eq!(selected_of(&wf), (None, "develop".into()));
        let st = block_on(wf.status(StatusOptions::default())).unwrap();
        assert_eq!((workflow_of(&st), st.state), ((None, "develop", None), State::UpToDate));
        assert!(st.warnings.is_empty(), "{:?}", st.warnings);
        assert_eq!(block_on(wf.get_latest(&GetLatestOptions::default())).unwrap().target, "develop");
    }
}

/// Submodules follow to the version the project uses; their newest one is an option.
#[test]
fn submodules() {
    let tmp = tempfile::tempdir().unwrap();
    let (dev, work) = setup(tmp.path());
    let (server, lib) = (tmp.path().join("lib.git"), tmp.path().join("lib"));
    git(tmp.path(), &["init", "-q", "--bare", "-b", "main", "lib.git"]);
    git(tmp.path(), &["init", "-q", "-b", "main", "lib"]);
    configure(&lib, "Dev Eloper");
    git(&lib, &["remote", "add", "origin", server.to_str().unwrap()]);
    let release = |text: &str| {
        std::fs::write(lib.join("lib.txt"), text).unwrap();
        git(&lib, &["add", "-A"]);
        git(&lib, &["commit", "-q", "-m", text]);
        git(&lib, &["push", "-q", "origin", "main"]);
        git(&lib, &["rev-parse", "HEAD"])
    };
    let allow = ["-c", "protocol.file.allow=always"];
    let v1 = release("1");
    git(&dev, &[&allow[..], &["submodule", "add", "-q", server.to_str().unwrap(), "docs/my lib"]].concat());
    git(&dev, &["commit", "-q", "-m", "lib"]);
    git(&dev, &["push", "-q", "origin", "main"]);
    let sub = work.join("docs").join("my lib");
    let head = || git(&sub, &["rev-parse", "HEAD"]);
    let get = |update_submodules| block_on(detect(&work).get_latest(&GetLatestOptions { update_submodules, ..Default::default() })).unwrap();

    get(false);
    assert!(block_on(detect(&work).info()).submodules.is_empty(), "a submodule that is not checked out stays so");
    git(&work, &[&allow[..], &["submodule", "update", "-q", "--init"]].concat());
    git(&work, &["config", "protocol.file.allow", "always"]);
    git(&sub, &["config", "protocol.file.allow", "always"]);
    assert_eq!(block_on(detect(&work).info()).submodules, ["docs/my lib"]);

    // The project moves to version 2, the newest one is 3.
    let v2 = release("2");
    git(&dev.join("docs").join("my lib"), &["pull", "-q", "origin", "main"]);
    git(&dev, &["commit", "-q", "-a", "-m", "lib 2"]);
    git(&dev, &["push", "-q", "origin", "main"]);
    let v3 = release("3");
    assert_eq!(head(), v1);
    let r = get(false);
    assert_eq!((head(), r.warnings.len(), status_of(&work).state), (v2.clone(), 0, State::UpToDate));

    let r = get(true);
    assert_eq!((head(), r.warnings.len()), (v3.clone(), 0));
    let st = status_of(&work);
    assert!(st.state == State::Modified && st.changed[0].submodule && st.changed[0].path == "docs/my lib", "{:?}", st.changed);

    // Back to the version of the project; there is nothing to stash.
    let r = get(false);
    assert_eq!((head(), r.backup, status_of(&work).state), (v2.clone(), None, State::UpToDate));

    // A wanted update can be saved.
    get(true);
    let wf = detect(&work);
    let opts = block_on(wf.save_defaults());
    assert!(block_on(wf.save(&opts)).unwrap().pushed);
    assert_eq!(git(&work, &["rev-parse", "HEAD:docs/my lib"]), v3);

    // Commits that exist only here are kept.
    configure(&sub, "Anna Müller");
    git(&sub, &["commit", "-q", "--allow-empty", "-m", "local"]);
    let local = head();
    for newest in [false, true] {
        let r = get(newest);
        assert!(r.warnings.len() == 1 && r.warnings[0].contains("not on the server"), "{:?}", r.warnings);
        assert_eq!(head(), local);
    }
}

/// The network closes SSH connections: HTTPS is offered and used once it works.
#[test]
fn https_instead_of_ssh() {
    let tmp = tempfile::tempdir().unwrap();
    let (_dev, work) = setup(tmp.path());
    let ssh = "git@gitlab.example.com:group/app.git";
    let https = "https://gitlab.example.com/group/app.git";
    git(&work, &["remote", "set-url", "origin", ssh]);
    git(&work, &["config", "core.sshCommand", "sh -c 'echo kex_exchange_identification: Connection closed by remote host >&2; exit 255'"]);
    // Stands for the server by HTTPS; first one that does not answer.
    let https_server = |path: &Path| {
        for old in git(&work, &["config", "--local", "--list", "--name-only"]).lines().filter(|l| l.ends_with(".insteadof")) {
            git(&work, &["config", "--unset-all", old]);
        }
        git(&work, &["config", &format!("url.{}.insteadOf", path.to_str().unwrap().replace('\\', "/")), https]);
    };
    let address = || git(&work, &["config", "remote.origin.url"]);
    https_server(&tmp.path().join("nothing"));

    let online = || block_on(detect(&work).status(StatusOptions { fetch: true, online: false })).unwrap();
    let st = online();
    assert_eq!(st.https_url.as_deref(), Some(https));
    assert!(st.warnings.iter().any(|w| w.contains("kex_exchange")), "{:?}", st.warnings);
    assert_eq!(status_of(&work).https_url, None, "only known after asking the server");
    let e = block_on(detect(&work).get_latest(&GetLatestOptions::default())).unwrap_err();
    assert_eq!((e.kind(), e.https_url()), ("ssh", Some(https)));
    assert!(block_on(detect(&work).use_https()).unwrap_err().to_string().contains("nothing was changed"));
    assert_eq!(address(), ssh);

    https_server(&tmp.path().join("server.git"));
    std::fs::write(work.join("docs").join("index.md"), "# Edited\n").unwrap();
    let wf = detect(&work);
    let opts = block_on(wf.save_defaults());
    assert_eq!(block_on(wf.save(&opts)).unwrap_err().kind(), "ssh", "committed, but not pushed");
    let wf = detect(&work);
    assert_eq!(block_on(wf.use_https()).unwrap(), https);
    assert_eq!(address(), https);
    assert!(wf.take_log().iter().any(|l| l.starts_with("git remote set-url")));
    assert!(block_on(detect(&work).save(&opts)).unwrap().pushed, "the commit is sent now");
    let st = online();
    assert_eq!((st.https_url, st.unpushed, st.state), (None, 0, State::Saved));
    assert!(block_on(detect(&work).use_https()).is_err(), "nothing left to change");
}

#[test]
fn json_api() {
    let tmp = tempfile::tempdir().unwrap();
    let (_dev, work) = setup(tmp.path());
    let dir = work.to_string_lossy().to_string();
    let info = block_on(api::call(host(), &Profile::rudi(), "repo_info", serde_json::json!({ "dir": dir })));
    let info = info.result.unwrap();
    assert_eq!(info["provider"], "gitlab");
    assert_eq!(info["configured"], true);
    assert_eq!(info["token_page"], "https://gitlab.example.com/-/user_settings/personal_access_tokens?name=Rudi&scopes=api");
    std::fs::write(work.join("docs").join("index.md"), "changed\n").unwrap();
    let reply = block_on(api::call(
        host(),
        &Profile::rudi(),
        "save",
        serde_json::json!({ "dir": dir, "message": "correct typo", "kind": "fix", "details": "In the title.", "breaking_description": "new anchor" }),
    ));
    assert!(reply.error.is_none(), "{reply:?}");
    assert_eq!(reply.result.unwrap()["message"], "fix: correct typo\n\nIn the title.\n\nBREAKING CHANGE: new anchor");
    assert!(reply.log.iter().any(|l| l.starts_with("git push")), "{:?}", reply.log);
    let status = block_on(api::call(host(), &Profile::rudi(), "status", serde_json::json!({ "dir": dir }))).result.unwrap();
    assert_eq!(status["state"], "saved");
    let publish = block_on(api::call(host(), &Profile::rudi(), "publish", serde_json::json!({ "dir": dir })));
    assert_eq!(publish.error.unwrap().kind, "forge", "token = none: no server access");
}

#[test]
fn local_commits_on_the_default_branch_are_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let (_dev, work) = setup(tmp.path());
    std::fs::write(work.join("README.txt"), "changed\n").unwrap();
    git(&work, &["commit", "-q", "-am", "local"]);
    let wf = detect(&work);
    let fetched = block_on(wf.get_latest(&GetLatestOptions::default())).unwrap();
    let backup = fetched.saved_commits.expect("backup ref");
    assert_eq!(git(&work, &["log", "-1", "--format=%s", &backup]), "local");
    assert_eq!(std::fs::read_to_string(work.join("README.txt")).unwrap(), "app\n");
}

#[test]
fn uncommitted_configuration_survives_get_latest() {
    let tmp = tempfile::tempdir().unwrap();
    let (dev, work) = setup(tmp.path());
    // The configuration only exists in the working copy (not committed).
    git(&dev, &["rm", "-q", ".config/rudi.toml"]);
    git(&dev, &["commit", "-q", "-m", "no config"]);
    git(&dev, &["push", "-q", "origin", "main"]);
    // A committed configuration follows the server, also when it was removed there.
    block_on(detect(&work).get_latest(&GetLatestOptions::default())).unwrap();
    assert!(!work.join(".config").join("rudi.toml").exists());
    // Now a developer tries out a configuration in the working copy.
    std::fs::create_dir_all(work.join(".config")).unwrap();
    std::fs::write(work.join(".config").join("rudi.toml"), CONFIG).unwrap();
    git(&work, &["switch", "-q", "-c", "rudi/old"]);
    std::fs::write(work.join("notes.txt"), "private\n").unwrap();
    // Other files in .config belong to other tools: set aside like any other change.
    std::fs::write(work.join(".config").join("other.toml"), "x = 1\n").unwrap();
    let wf = detect(&work);
    let fetched = block_on(wf.get_latest(&GetLatestOptions::default())).unwrap();
    assert!(fetched.backup.is_some() && !work.join("notes.txt").exists() && !work.join(".config").join("other.toml").exists());
    assert_eq!(std::fs::read_to_string(work.join(".config").join("rudi.toml")).unwrap(), CONFIG);
    let wf = detect(&work);
    assert!(wf.configured(), "still configured");
    let st = block_on(wf.status(StatusOptions::default())).unwrap();
    assert!(st.warnings.iter().any(|w| w.contains(".config/rudi.toml")), "{:?}", st.warnings);
    // Only the configuration is left: no further backup.
    assert!(block_on(wf.get_latest(&GetLatestOptions::default())).unwrap().backup.is_none());
}

#[test]
fn clone_and_defaults_without_configuration() {
    let tmp = tempfile::tempdir().unwrap();
    let (dev, _work) = setup(tmp.path());
    git(&dev, &["rm", "-q", ".config/rudi.toml"]);
    git(&dev, &["commit", "-q", "-m", "no config"]);
    git(&dev, &["push", "-q", "origin", "main"]);
    let target = tmp.path().join("fresh");
    let server = tmp.path().join("server.git").to_string_lossy().to_string();
    let reply = block_on(api::call(host(), &Profile::rudi(), "clone", serde_json::json!({ "url": server, "target": target })));
    assert!(reply.error.is_none(), "{reply:?}");
    configure(&target, "Bob");
    // The clone used the global core.autocrlf (true on Windows runners): check out the files again
    // with the setting of the test, otherwise their line endings count as changes.
    git(&target, &["reset", "-q", "--hard"]);
    let wf = detect(&target);
    assert!(!wf.configured());
    std::fs::write(target.join("README.txt"), "changed\n").unwrap();
    let st = block_on(wf.status(StatusOptions::default())).unwrap();
    assert_eq!(st.changed.len(), 1, "without configuration every file is content");
    let info = block_on(wf.info());
    assert!(info.warnings.iter().any(|w| w.contains("server address")), "a local remote has no server: {:?}", info.warnings);
}

/// Another program's profile: its own folder, branch pattern, backups and placeholders, and
/// the content given as the files of an open project.
fn susi() -> Profile {
    let mut p = Profile::rudi();
    p.fallback_config_files = vec![".susi/workflow.toml".into()];
    p.git_dir_name = "susi".into();
    p.backup_prefix = "susi backup".into();
    p.backup_refs = "refs/susi/backup".into();
    p.defaults.git.branch_pattern = "l10n/{project}/{user}".into();
    p.defaults.save.message = "Update translations ({project})".into();
    p.defaults.content.paths = vec!["*.xlf".into()];
    p
}

#[test]
fn profile_of_another_program() {
    let tmp = tempfile::tempdir().unwrap();
    let (dev, work) = setup(tmp.path());
    let profile = susi();
    // An existing repository of the program, with its configuration at the old place.
    std::fs::create_dir_all(dev.join(".susi")).unwrap();
    git(&dev, &["mv", ".config/rudi.toml", ".susi/workflow.toml"]);
    std::fs::write(dev.join(".susi").join("workflow.toml"), "[forge]\nprovider = \"none\"\n\n[review]\nbuild = true\n").unwrap();
    git(&dev, &["commit", "-q", "-am", "susi"]);
    git(&dev, &["push", "-q", "origin", "main"]);

    // Get the latest version: changes and local commits are backed up under Susi's names.
    std::fs::write(work.join("scratch.txt"), "draft\n").unwrap();
    std::fs::write(work.join("README.txt"), "local\n").unwrap();
    git(&work, &["commit", "-q", "-m", "local", "--", "README.txt"]);
    let wf = block_on(WorkingCopy::detect(host(), &work, &profile)).unwrap();
    let fetched = block_on(wf.get_latest(&GetLatestOptions::default())).unwrap();
    assert!(fetched.backup.unwrap().starts_with("susi backup "));
    assert!(fetched.saved_commits.unwrap().starts_with("refs/susi/backup/main-"));

    assert!(block_on(WorkingCopy::detect_configured(host(), &work, &Profile::rudi())).unwrap().is_none(), "the old place is only the program's fallback");
    let mut wf = block_on(WorkingCopy::detect_configured(host(), &work.join("docs"), &profile)).unwrap().expect("configured");
    assert!(wf.config_files().repo.as_ref().is_some_and(|f| f.ends_with(".susi/workflow.toml")));
    assert_eq!(wf.config().value("review.build").and_then(|v| v.as_bool()), Some(true), "settings of the program are kept");
    wf.set_var("project", "Handbuch 2");
    std::fs::create_dir_all(work.join("project")).unwrap();
    for f in ["project/de.xlf", "project/glossary.tbx", "other.txt", ".susi/notes.txt"] {
        std::fs::write(work.join(f), "x\n").unwrap();
    }
    let glossary = wf.content_path(&work.join("project").join(".").join("glossary.tbx")).unwrap();
    assert_eq!(glossary, "project/glossary.tbx");
    wf.set_content_files([glossary]);
    let st = block_on(wf.status(StatusOptions::default())).unwrap();
    let paths = |v: &[rudi_git::FileChange]| v.iter().map(|c| c.path.clone()).collect::<Vec<_>>();
    assert_eq!(paths(&st.changed), ["project/de.xlf", "project/glossary.tbx"]);
    assert_eq!(paths(&st.other_changes), [".susi/notes.txt", "other.txt"]);

    let opts = block_on(wf.save_defaults());
    assert_eq!(opts.message, "Update translations (Handbuch 2)");
    let saved = block_on(wf.save(&opts)).unwrap();
    assert_eq!(saved.branch, "l10n/handbuch.2/anna.mueller");
    assert_eq!(git(&work, &["show", "--name-only", "--format=", "HEAD"]), "project/de.xlf\nproject/glossary.tbx");
    assert!(!work.join(".git").join("rudi").exists(), "nothing under Rudi's names");
}
