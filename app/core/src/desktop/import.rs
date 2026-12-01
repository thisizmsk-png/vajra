//! Import existing worktrees (US-1.4, ADR-11), the app's two Tauri commands. `import_scan` is read only
//! (`crate::import`); `import_confirm` records the items the person confirmed, each checked again from disk, and writes
//! only inside the app's data folder: a repository or worktree goes to the project store (`project_add`, which files a
//! worktree under its repository), a session to the app's own `runs.jsonl`. Nothing outside the data folder is created,
//! changed, moved or deleted, and git runs only through the hardened bridge, read only.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{App, Res, fail, invalid, runindex};
use crate::import::{self, Inputs};
use crate::vajra::bridge::Request;

/// The run id an imported session's index line carries. It is never a valid run id (`ids::valid_run_id`), so it can
/// never name, or be issued as, a guarded run record.
pub const IMPORTED_RUN: &str = "import";
/// The campaign an imported session is recorded under: this prefix and its session id.
pub const IMPORTED_CAMPAIGN: &str = "import-";
/// Items one confirm may carry.
const MAX_CONFIRM: usize = 200;
/// The whole index is read to skip a session already in it; a larger one is refused.
const MAX_INDEX_BYTES: u64 = 64 << 20;

impl App {
    fn known_sessions(&self) -> std::collections::HashSet<String> {
        runindex::entries_all(&self.data.join("runs.jsonl"), MAX_INDEX_BYTES).unwrap_or_default().into_iter().map(|e| e.session_id).collect()
    }

    /// What is on this Mac to import: repositories, their worktrees and the Claude Code sessions run in them (see
    /// `crate::import`). `extra`: absolute folders the person names. Selects nothing; writes nothing.
    pub fn import_scan(&self, extra: &[String]) -> Res {
        self.projects_usable()?;
        let mut folders = Vec::new();
        for e in extra.iter().take(16) {
            let p = PathBuf::from(e);
            if !p.is_absolute() {
                return Err(invalid("path", "must be an absolute folder path"));
            }
            folders.push(p);
        }
        // The existing projects' roots too, so a project kept outside the common folders still shows its worktrees.
        if let Ok(l) = self.projects.list(false) {
            folders.extend(l.projects.iter().take(64).map(|p| PathBuf::from(&p.root)));
        }
        let store = &self.projects;
        let is_project = |root: &Path| store.find(root).ok().flatten().is_some_and(|p| p.archived.is_none());
        let known = self.known_sessions();
        let known_session = |id: &str| known.contains(id);
        let git = |cwd: &Path, args: &[&str]| -> Option<Vec<u8>> {
            let o = self.bridge.run(&Request::Git { cwd: cwd.to_path_buf(), args: args.iter().map(|a| a.to_string()).collect() }).ok()?;
            (o.exit() == Some(0) && !o.truncated).then_some(o.stdout_raw)
        };
        let scan = import::scan(&Inputs { guard: store.guard(), claude: &self.claude, extra: &folders, is_project: &is_project, known_session: &known_session, git: &git });
        serde_json::to_value(scan).map_err(|e| fail("internal", e))
    }

    /// Record what the person confirmed. `items`: `{kind: "repo"|"worktree", path}` or `{kind: "session", session_id,
    /// cwd}`. Each is checked again and answered on its own (`outcome`: `created`, `existing` or `refused` with a
    /// `detail`), so one bad item never blocks the rest and nothing unconfirmed is ever recorded.
    pub fn import_confirm(&self, items: &[Value]) -> Res {
        self.projects_usable()?;
        if items.is_empty() || items.len() > MAX_CONFIRM {
            return Err(invalid("items", "confirm between 1 and 200 items"));
        }
        let known = self.known_sessions();
        let mut recorded = std::collections::HashSet::new();
        let results: Vec<Value> = items
            .iter()
            .map(|it| {
                let s = |k: &str| it.get(k).and_then(Value::as_str);
                match s("kind") {
                    Some(kind @ ("repo" | "worktree")) => {
                        let Some(path) = s("path") else { return json!({"kind": kind, "outcome": "refused", "detail": "no path"}) };
                        match self.import_folder(path) {
                            Ok(v) => json!({"kind": kind, "path": path, "outcome": v["outcome"], "project": v["project"]["id"]}),
                            Err(e) => json!({"kind": kind, "path": path, "outcome": "refused", "detail": e["detail"]}),
                        }
                    }
                    Some("session") => {
                        let (Some(id), Some(cwd)) = (s("session_id"), s("cwd")) else {
                            return json!({"kind": "session", "outcome": "refused", "detail": "a session needs its id and folder"});
                        };
                        let r = match import::verify_session(&self.claude, self.projects.guard(), id, Path::new(cwd)) {
                            Err(why) => Err(why.to_string()),
                            Ok(_) if known.contains(id) || recorded.contains(id) => Ok("existing"),
                            Ok(canon) => {
                                let e = runindex::Entry {
                                    campaign: format!("{IMPORTED_CAMPAIGN}{id}"),
                                    session_id: id.to_string(),
                                    run_id: IMPORTED_RUN.to_string(),
                                    cwd: canon,
                                    lead_session_id: None,
                                    provider: Some("claude".into()),
                                };
                                runindex::append(&self.data.join("runs.jsonl"), &e).map(|_| "created").map_err(|e| e.to_string())
                            }
                        };
                        match r {
                            Ok(o) => {
                                recorded.insert(id.to_string());
                                json!({"kind": "session", "session_id": id, "outcome": o})
                            }
                            Err(d) => json!({"kind": "session", "session_id": id, "outcome": "refused", "detail": d}),
                        }
                    }
                    _ => json!({"outcome": "refused", "detail": "unknown kind"}),
                }
            })
            .collect();
        Ok(json!({"results": results}))
    }

    /// A repository or a worktree becomes (or already is) a project: the store files a worktree under its repository.
    /// Only a git work tree is taken here: import never adds a plain folder.
    fn import_folder(&self, path: &str) -> Res {
        let p = Path::new(path);
        if !p.is_absolute() {
            return Err(invalid("path", "must be an absolute folder path"));
        }
        let canon = std::fs::canonicalize(p).map_err(|_| invalid("path", "folder not found"))?;
        if crate::projects::identity::git_common_dir(&canon).is_none() {
            return Err(invalid("path", "not a git work tree"));
        }
        self.project_add(path, false)
    }
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;
