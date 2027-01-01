//! What distinguishes programs that use the workflow: names of files, folders, environment
//! variables and credentials, and the default settings.
//!
//! Rudi uses [`Profile::rudi`]: the repository configuration is `.config/rudi.toml`. Another
//! program (e.g. Susi the CAT, a translation tool) can read the same file and keep its existing
//! repositories (`.susi/workflow.toml`), stored tokens and branch names working:
//!
//! ```
//! use rudi_git::Profile;
//! let mut susi = Profile::rudi();
//! susi.fallback_config_files = vec![".susi/workflow.toml".into()];
//! susi.git_dir_name = "susi".into();
//! susi.token_env = "SUSI_FORGE_TOKEN".into();
//! susi.credential_user = "susi-token".into();
//! susi.backup_prefix = "susi backup".into();
//! susi.backup_refs = "refs/susi/backup".into();
//! susi.preferred_workflow = Some("translations".into());
//! susi.defaults.git.branch_pattern = "l10n/{user}/{date}".into();
//! assert_eq!(susi.repo_files(), [".config/rudi.toml", ".susi/workflow.toml"]);
//! ```

use crate::config::{self, Config};

#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// Repository configuration, relative to the working copy root (`.config/rudi.toml`). It is
    /// never content and survives "get latest version" even when it is not committed yet.
    pub config_file: String,
    /// Older places of the repository configuration, read when `config_file` does not exist
    /// (e.g. `.susi/workflow.toml`); the first one that exists is used.
    pub fallback_config_files: Vec<String>,
    /// Name of the user's defaults in the host's settings folder (`config.toml`).
    pub user_file: String,
    /// Folder inside the git directory for the working copy configuration and caches (`rudi`).
    pub git_dir_name: String,
    /// Name of the working copy configuration in `git_dir_name` (`local.toml`).
    pub local_file: String,
    /// Environment variable with an access token for `token = "auto"` (`RUDI_FORGE_TOKEN`).
    pub token_env: String,
    /// User name under which git's credential helper keeps the access token (`rudi-token`).
    pub credential_user: String,
    /// Start of the stash message of changes set aside by "get latest version" (`rudi backup`).
    pub backup_prefix: String,
    /// Namespace of the backup refs of local commits (`refs/rudi/backup`).
    pub backup_refs: String,
    /// Id of the named workflow that applies when the user has not chosen one, e.g. `translations`
    /// (`None`: the standard workflow). If it is not configured, or hidden, the standard workflow
    /// applies.
    pub preferred_workflow: Option<String>,
    /// Settings that no configuration file sets.
    pub defaults: Config,
    /// Content of the repository configuration written by `init`.
    pub template: String,
}

impl Profile {
    /// The profile of Rudi.
    pub fn rudi() -> Self {
        Self {
            config_file: ".config/rudi.toml".into(),
            fallback_config_files: Vec::new(),
            user_file: "config.toml".into(),
            git_dir_name: "rudi".into(),
            local_file: "local.toml".into(),
            token_env: "RUDI_FORGE_TOKEN".into(),
            credential_user: "rudi-token".into(),
            backup_prefix: "rudi backup".into(),
            backup_refs: "refs/rudi/backup".into(),
            preferred_workflow: None,
            defaults: Config::default(),
            template: config::TEMPLATE.into(),
        }
    }

    /// Id of the preferred named workflow, `None` for the standard workflow.
    pub(crate) fn preferred(&self) -> Option<&str> {
        self.preferred_workflow.as_deref().map(str::trim).filter(|id| !id.is_empty() && *id != config::STANDARD)
    }

    /// Places of the repository configuration relative to the working copy root, in the order
    /// they are looked for (with `/`, without duplicates).
    pub fn repo_files(&self) -> Vec<String> {
        let mut files: Vec<String> = Vec::new();
        for f in std::iter::once(&self.config_file).chain(&self.fallback_config_files) {
            let f = f.trim().replace('\\', "/").trim_matches('/').to_string();
            if !f.is_empty() && !files.iter().any(|known| known.eq_ignore_ascii_case(&f)) {
                files.push(f);
            }
        }
        files
    }

    /// Working copy configuration relative to the git directory (`rudi/local.toml`).
    pub fn local_file_path(&self) -> String {
        format!("{}/{}", self.git_dir_name, self.local_file)
    }

    /// Cache of the merge requests relative to the git directory (`rudi/merge-requests.json`).
    pub fn merge_request_cache(&self) -> String {
        format!("{}/merge-requests.json", self.git_dir_name)
    }

    /// Workflows the local branches belong to, relative to the git directory (`rudi/branches.json`).
    pub fn branch_cache(&self) -> String {
        format!("{}/branches.json", self.git_dir_name)
    }
}

impl Default for Profile {
    fn default() -> Self {
        Self::rudi()
    }
}
