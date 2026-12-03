//! The app's record of the agents and skills an engine install placed, with the hashes they had when placed (bhishma
//! L4, L7 and L8 on #332). It lives in app data, never in Claude Code's folders, and it only ever reads those folders.
//!
//! - A recorded name is never offered again: an agent or skill the owner deleted stays deleted across engine updates
//!   (L4), until the owner asks for it back ("Offer it again" forgets the name).
//! - Setup lists every recorded entry that is changed or gone, so a bundled skill edited after it was placed (or kept
//!   by a recovery) is named there until the owner says "Keep as mine" (L7, L8). Agents are reported the same way.
//!
//! The record is advisory: an unreadable record reads as empty, which is the old behaviour (offer what is missing,
//! flag nothing).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::extras::{self, Added, Agent};
use super::fsat::{Dir, Kind};
use super::pack::sha256_hex;

/// The record's file name in app data.
pub const FILE: &str = "engine_placed.json";
/// A record bigger than this is not read (it reads as empty).
const MAX_RECORD: u64 = 4 << 20;
/// The biggest file the Setup check hashes; anything larger reads as changed.
const MAX_FILE: u64 = 16 << 20;
/// Python's byte-code cache. Running a placed skill's own script writes one, which is not an edit, so the Setup check
/// skips it (bhishma L7). Recovery's own comparison does not: it still keeps such a folder as the user's.
const PYCACHE: &str = "__pycache__";

/// One placed entry: its hash when placed (an agent's sha256; a skill's names, None for folders and the sha256 of each
/// file), and whether the owner has said to keep it as theirs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contents: Option<BTreeMap<String, Option<String>>>,
    #[serde(default)]
    pub mine: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub agents: BTreeMap<String, Entry>,
    #[serde(default)]
    pub skills: BTreeMap<String, Entry>,
}

/// Which list a name is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Agent,
    Skill,
}

impl Which {
    pub fn parse(s: &str) -> Option<Which> {
        match s {
            "agent" => Some(Which::Agent),
            "skill" => Some(Which::Skill),
            _ => None,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Which::Agent => "agent",
            Which::Skill => "skill",
        }
    }
}

impl Record {
    fn list(&mut self, which: Which) -> &mut BTreeMap<String, Entry> {
        match which {
            Which::Agent => &mut self.agents,
            Which::Skill => &mut self.skills,
        }
    }
}

/// Every write goes through this lock, so an install's note and a Setup button can't lose each other's change.
static WRITE: Mutex<()> = Mutex::new(());

/// The record, or an empty one when it is missing, too big or unreadable.
pub fn load(data: &Path) -> Record {
    let p = data.join(FILE);
    if std::fs::symlink_metadata(&p).map_or(true, |m| !m.is_file() || m.len() > MAX_RECORD) {
        return Record::default();
    }
    std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Change the record under the write lock: read, apply `f`, write a private temp file and rename it in.
fn update<T>(data: &Path, f: impl FnOnce(&mut Record) -> T) -> std::io::Result<T> {
    let _g = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut r = load(data);
    let out = f(&mut r);
    let tmp = data.join(format!("{FILE}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
        file.write_all(&serde_json::to_vec(&r).map_err(std::io::Error::other)?)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, data.join(FILE))?;
    Ok(out)
}

/// For older committed journals, recover placement evidence from entries that still match the staged identity.
pub fn legacy_placements(claude: &Dir, skills: &Dir, uid: u32, added: &Added) -> Record {
    let agents_dir = extras::agents_folder(claude, uid);
    let mut placed = Record::default();
    for (name, agent) in &added.agents {
        if let (Some(dir), Agent::Staged { sha256, .. }) = (&agents_dir, agent) {
            if agent.placed(dir, name) {
                placed.agents.insert(name.clone(), Entry { sha256: Some(sha256.clone()), contents: None, mine: false });
            }
        }
    }
    for k in &added.skills {
        let same = skills.stat_at(&k.name).is_ok_and(|st| st.is_some_and(|st| st.kind == Kind::Dir && (st.dev, st.ino) == (k.dev, k.ino)));
        if let (true, Some(contents)) = (same, &k.contents) {
            placed.skills.insert(k.name.clone(), Entry { sha256: None, contents: Some(contents.clone()), mine: false });
        }
    }
    placed
}

/// Persist confirmed placements. Replaying a commit leaves any existing owner decision intact.
pub fn note_placed(data: &Path, placed: Record) -> std::io::Result<()> {
    if placed.agents.is_empty() && placed.skills.is_empty() {
        return Ok(());
    }
    update(data, |r| {
        for (name, entry) in placed.agents {
            r.agents.entry(name).or_insert(entry);
        }
        for (name, entry) in placed.skills {
            r.skills.entry(name).or_insert(entry);
        }
    })
}

/// A recovery or rollback left these changed entries in place as the user's: record them with the hashes the journal
/// holds, so Setup keeps naming them after the install result is gone (L8). An existing entry is left as it is.
pub fn note_kept(data: &Path, added: &Added, kept: &extras::Kept) -> std::io::Result<()> {
    let mut found = Record::default();
    for name in &kept.agents {
        if let Some(Agent::Staged { sha256, .. }) = added.agents.get(name) {
            found.agents.insert(name.clone(), Entry { sha256: Some(sha256.clone()), contents: None, mine: false });
        }
    }
    for name in &kept.skills {
        if let Some(contents) = added.skills.iter().find(|k| &k.name == name).and_then(|k| k.contents.clone()) {
            found.skills.insert(name.clone(), Entry { sha256: None, contents: Some(contents), mine: false });
        }
    }
    if found.agents.is_empty() && found.skills.is_empty() {
        return Ok(());
    }
    update(data, |r| {
        for (n, e) in found.agents {
            r.agents.entry(n).or_insert(e);
        }
        for (n, e) in found.skills {
            r.skills.entry(n).or_insert(e);
        }
    })
}

/// The owner's choice in Setup. `keep`: the entry is theirs now, so Setup stops naming it (it is still never offered
/// again). `offer`: forget the name, so the next engine install offers it again if it is missing. False when the name
/// was not recorded.
pub fn decide(data: &Path, which: Which, name: &str, keep: bool) -> std::io::Result<bool> {
    update(data, |r| {
        let list = r.list(which);
        if keep {
            list.get_mut(name).map(|e| e.mine = true).is_some()
        } else {
            list.remove(name).is_some()
        }
    })
}

/// One recorded entry Setup names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    /// `agent` or `skill`.
    pub kind: &'static str,
    pub name: String,
    /// `changed` (not what Vajra placed any more) or `removed` (nothing of that name is there; updates leave it out).
    pub state: &'static str,
}

/// The recorded entries the owner has not kept as theirs that are changed or gone, agents first, each by name. Read
/// only, never following a link.
pub fn status(home: &Path, data: &Path) -> Vec<Item> {
    let r = load(data);
    let claude = home.join(".claude");
    let mut out = Vec::new();
    // Only a single plain entry name is ever looked up (a hand-edited record can't point the check elsewhere).
    let plain = |n: &str| !n.is_empty() && !n.starts_with('.') && !n.contains(['/', '\0']);
    for (name, e) in r.agents.iter().filter(|(n, e)| !e.mine && plain(n)) {
        let state = match (std::fs::symlink_metadata(claude.join(extras::AGENTS).join(name)), &e.sha256) {
            (Err(_), _) => Some("removed"),
            (Ok(m), Some(h)) if m.is_file() && m.len() <= MAX_FILE => (std::fs::read(claude.join(extras::AGENTS).join(name)).map(|b| sha256_hex(&b)).ok().as_ref() != Some(h)).then_some("changed"),
            _ => Some("changed"),
        };
        out.extend(state.map(|state| Item { kind: Which::Agent.word(), name: name.clone(), state }));
    }
    for (name, e) in r.skills.iter().filter(|(n, e)| !e.mine && plain(n)) {
        let root = claude.join("skills").join(name);
        let state = match (std::fs::symlink_metadata(&root), &e.contents) {
            (Err(_), _) => Some("removed"),
            (Ok(m), Some(c)) if m.is_dir() => (!tree_same(&root, c)).then_some("changed"),
            _ => Some("changed"),
        };
        out.extend(state.map(|state| Item { kind: Which::Skill.word(), name: name.clone(), state }));
    }
    out
}

/// Whether the folder at `root` holds exactly the recorded names and bytes, skipping Python's cache folders. Stops at
/// the first difference, and once it has seen more entries than were recorded (so a huge folder costs no more).
fn tree_same(root: &Path, contents: &BTreeMap<String, Option<String>>) -> bool {
    fn walk(dir: &Path, prefix: &str, contents: &BTreeMap<String, Option<String>>, seen: &mut usize) -> bool {
        let Ok(rd) = std::fs::read_dir(dir) else { return false };
        for entry in rd {
            let Ok(entry) = entry else { return false };
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(m) = std::fs::symlink_metadata(entry.path()) else { return false };
            if name == PYCACHE && m.is_dir() {
                continue;
            }
            *seen += 1;
            if *seen > contents.len() {
                return false;
            }
            let path = format!("{prefix}{name}");
            match (contents.get(&path), m.file_type()) {
                (Some(None), t) if t.is_dir() => {
                    if !walk(&entry.path(), &format!("{path}/"), contents, seen) {
                        return false;
                    }
                }
                (Some(Some(h)), t) if t.is_file() && m.len() <= MAX_FILE => {
                    if std::fs::read(entry.path()).map(|b| sha256_hex(&b)).ok().as_ref() != Some(h) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }
    let mut seen = 0;
    walk(root, "", contents, &mut seen) && seen == contents.len()
}

#[cfg(test)]
#[path = "placed_tests.rs"]
mod tests;
