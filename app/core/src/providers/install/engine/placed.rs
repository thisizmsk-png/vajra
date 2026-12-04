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

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::extras::{self, Added, Agent};
use super::fsat::{self, Dir, Kind};
use super::pack::sha256_hex;
use super::place::{Journal, Phase};

/// The record's file name in app data.
pub const FILE: &str = "engine_placed.json";
const LOCK: &str = "engine_placed.lock";
/// A record bigger than this is not read (it reads as empty).
const MAX_RECORD: u64 = 4 << 20;
/// The biggest file the Setup check hashes; anything larger reads as changed.
const MAX_FILE: u64 = 16 << 20;
/// Python's byte-code cache. Running a placed skill's own script writes one, which is not an edit, so the Setup check
/// skips it (bhishma L7). Recovery's own comparison does not: it still keeps such a folder as the user's.
const PYCACHE: &str = "__pycache__";

/// One placed entry: its hash when placed (an agent's sha256; a skill's names, None for folders and the sha256 of each
/// file), and whether the owner has said to keep it as theirs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contents: Option<BTreeMap<String, Option<String>>>,
    #[serde(default)]
    pub mine: bool,
    /// Rollback kept this entry. Setup names it even when its bytes still match the original.
    #[serde(default)]
    pub kept: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) kept_journal: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub agents: BTreeMap<String, Entry>,
    #[serde(default)]
    pub skills: BTreeMap<String, Entry>,
    /// Add-back choices keyed by entry name, with the pending install (if any) whose replay must preserve them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    add_back_agents: BTreeMap<String, Option<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    add_back_skills: BTreeMap<String, Option<String>>,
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
    pub fn agent_add_back_scheduled(&self, name: &str) -> bool {
        self.add_back_agents.contains_key(name)
    }

    pub fn add_back_during(&self, which: Which, name: &str, journal: &str) -> bool {
        let choices = match which {
            Which::Agent => &self.add_back_agents,
            Which::Skill => &self.add_back_skills,
        };
        choices.get(name).and_then(Option::as_deref) == Some(journal)
    }

    fn add_back_choices(&mut self, which: Which) -> &mut BTreeMap<String, Option<String>> {
        match which {
            Which::Agent => &mut self.add_back_agents,
            Which::Skill => &mut self.add_back_skills,
        }
    }

    fn list(&mut self, which: Which) -> &mut BTreeMap<String, Entry> {
        match which {
            Which::Agent => &mut self.agents,
            Which::Skill => &mut self.skills,
        }
    }
}

fn pending_placements(journal: &Journal) -> Option<Cow<'_, Record>> {
    if journal.phase == Phase::Committed {
        journal.committed_placements().map(Cow::Borrowed)
    } else {
        journal.before.as_ref().map(|before| Cow::Owned(kept_placements(&before.added, &journal.kept)))
    }
}

/// The record, or an empty one when it is missing, too big or unreadable.
pub fn load(data: &Path) -> Record {
    let path = data.join(FILE);
    fsat::retry_stale(|| fsat::open_regular(&path).and_then(|file| fsat::read_bounded(file, MAX_RECORD)))
        .ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Read the journal first, so if recovery clears it before this read, the durable record already has its entries.
pub fn load_for_setup(data: &Path) -> Record {
    let journal = Journal::read(data);
    let mut record = load(data);
    if let Some(journal) = &journal
        && let Some(pending) = pending_placements(journal)
    {
        for (which, entries) in [(Which::Agent, &pending.agents), (Which::Skill, &pending.skills)] {
            for (name, entry) in entries {
                if !record.add_back_during(which, name, &journal.staged.0) {
                    record.list(which).entry(name.clone()).and_modify(|previous| previous.kept |= entry.kept)
                        .or_insert_with(|| entry.clone());
                }
            }
        }
    }
    record
}

/// Serialize every writer across app instances. Keep the lock on a separate file with a stable inode while the
/// record is read, changed and atomically replaced. Closing the descriptor releases the lock on every exit.
fn update<T>(data: &Path, f: impl FnOnce(&mut Record) -> io::Result<T>) -> io::Result<T> {
    let lock = std::fs::OpenOptions::new().read(true).write(true).create(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK).open(data.join(LOCK))?;
    let metadata = lock.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.uid() != super::place::uid() || metadata.mode() & 0o022 != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "placement lock is not a private regular file"));
    }
    // SAFETY: the descriptor is valid and stays open through the rename.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut r = load(data);
    let out = f(&mut r)?;
    let tmp = data.join(format!("{FILE}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    {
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
                placed.agents.insert(name.clone(), Entry { sha256: Some(sha256.clone()), ..Entry::default() });
            }
        }
    }
    for k in &added.skills {
        let same = skills.stat_at(&k.name).is_ok_and(|st| st.is_some_and(|st| st.kind == Kind::Dir && (st.dev, st.ino) == (k.dev, k.ino)));
        if let (true, Some(contents)) = (same, &k.contents) {
            placed.skills.insert(k.name.clone(), Entry { contents: Some(contents.clone()), ..Entry::default() });
        }
    }
    placed
}

/// Persist confirmed placements. Replaying a commit leaves any existing owner decision intact.
pub fn note_placed(data: &Path, journal: &str, placed: Record) -> std::io::Result<()> {
    if placed.agents.is_empty() && placed.skills.is_empty() {
        return Ok(());
    }
    update(data, |r| {
        for (which, entries) in [(Which::Agent, placed.agents), (Which::Skill, placed.skills)] {
            for (name, mut entry) in entries {
                if !r.add_back_during(which, &name, journal) {
                    r.add_back_choices(which).remove(&name);
                    if entry.kept {
                        entry.kept_journal = Some(journal.to_owned());
                    }
                    r.list(which).entry(name).and_modify(|previous| {
                        if entry.kept {
                            previous.kept = true;
                            previous.kept_journal.clone_from(&entry.kept_journal);
                        }
                    }).or_insert(entry);
                }
            }
        }
        Ok(())
    })
}

/// Recover confirmed keeps persisted separately when updating the rollback journal failed.
pub fn merge_kept(data: &Path, journal: &str, kept: &mut extras::Kept) {
    let record = load(data);
    for (name, entry) in record.agents {
        if entry.kept_journal.as_deref() == Some(journal) && !kept.agents.contains(&name) {
            kept.agents.push(name);
        }
    }
    for (name, entry) in record.skills {
        if entry.kept_journal.as_deref() == Some(journal) {
            if !kept.skills.contains(&name) {
                kept.skills.push(name.clone());
            }
            if !kept.placed_skills.contains(&name) {
                kept.placed_skills.push(name);
            }
        }
    }
}

/// Record the changed entries that rollback confirmed this install placed, using the journal's original hashes.
pub fn note_kept(data: &Path, journal: &str, added: &Added, kept: &extras::Kept) -> std::io::Result<()> {
    note_placed(data, journal, kept_placements(added, kept))
}

fn kept_placements(added: &Added, kept: &extras::Kept) -> Record {
    let mut found = Record::default();
    for name in &kept.agents {
        if let Some(Agent::Staged { sha256, .. }) = added.agents.get(name) {
            found.agents.insert(name.clone(), Entry { sha256: Some(sha256.clone()), kept: true, ..Entry::default() });
        }
    }
    for name in &kept.placed_skills {
        if let Some(contents) = added.skills.iter().find(|k| &k.name == name).and_then(|k| k.contents.clone()) {
            found.skills.insert(name.clone(), Entry { contents: Some(contents), kept: true, ..Entry::default() });
        }
    }
    found
}

/// The owner's choice in Setup. `keep`: the entry is theirs now, so Setup stops naming it (it is still never offered
/// again). `offer`: allow the next engine install to offer the name again if it is missing. False when the name
/// was not recorded.
pub fn decide(data: &Path, which: Which, name: &str, keep: bool) -> std::io::Result<bool> {
    update(data, |r| {
        if keep && let Some(entry) = r.list(which).get_mut(name) {
            entry.mine = true;
            return Ok(true);
        }
        let journal = Journal::try_read(data)?;
        let pending = journal.as_ref()
            .filter(|j| !r.add_back_during(which, name, &j.staged.0))
            .and_then(pending_placements);
        let entry = pending.as_ref().and_then(|p| match which {
            Which::Agent => p.agents.get(name),
            Which::Skill => p.skills.get(name),
        });
        if keep {
            if let Some(entry) = entry {
                r.list(which).insert(name.to_string(), Entry { mine: true, ..entry.clone() });
                return Ok(true);
            }
            return Ok(false);
        }
        if !r.list(which).contains_key(name) && entry.is_none() {
            return Ok(false);
        }
        r.list(which).remove(name);
        r.add_back_choices(which).insert(name.to_string(), journal.map(|j| j.staged.0));
        Ok(true)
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
    let r = load_for_setup(data);
    let claude = Dir::open_path(home, super::place::uid()).and_then(|home| home.open_dir(".claude"));
    let agents = claude.as_ref().map_err(std::io::Error::kind).and_then(|dir| dir.open_dir(extras::AGENTS).map_err(|err| err.kind()));
    let skills = claude.as_ref().map_err(std::io::Error::kind).and_then(|dir| dir.open_dir("skills").map_err(|err| err.kind()));
    let mut out = Vec::new();
    // Only a single plain entry name is ever looked up (a hand-edited record can't point the check elsewhere).
    for (name, e) in r.agents.iter().filter(|(n, e)| !e.mine && plain_name(n)) {
        let state = entry_state(&agents, name, |dir| {
            !e.kept && e.sha256.as_ref().is_some_and(|hash| dir.read(name, MAX_FILE).is_ok_and(|bytes| sha256_hex(&bytes) == *hash))
        });
        out.extend(state.map(|state| Item { kind: Which::Agent.word(), name: name.clone(), state }));
    }
    for (name, e) in r.skills.iter().filter(|(n, e)| !e.mine && plain_name(n)) {
        let state = entry_state(&skills, name, |dir| {
            !e.kept && e.contents.as_ref().is_some_and(|contents| dir.open_dir(name).is_ok_and(|root| tree_same(&root, contents)))
        });
        out.extend(state.map(|state| Item { kind: Which::Skill.word(), name: name.clone(), state }));
    }
    out
}

fn plain_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\0'])
}

/// Find recorded removals, including those whose change notices were acknowledged.
pub fn missing_skills(home: &Path, data: &Path) -> Vec<String> {
    let uid = super::place::uid();
    let skills = Dir::open_path(home, uid)
        .and_then(|home| home.open_dir_path(&[".claude", "skills"]))
        // Resolve the configured parent for this read-only scan. Each skill
        // name is still checked without following links.
        .or_else(|error| {
            let physical = home.join(".claude/skills").canonicalize().map_err(|_| error)?;
            Dir::open_path(&physical, uid)
        })
        .map_err(|e| e.kind());
    load_for_setup(data).skills.into_keys()
        .filter(|name| plain_name(name) && entry_state(&skills, name, |_| false) == Some("removed"))
        .collect()
}

pub fn skill_destination_vacant(home: &Path, name: &str) -> bool {
    skills_destination_available(home, |skills| skills.stat_at(name).is_ok_and(|entry| entry.is_none()))
}

pub fn engine_destination_writable(home: &Path) -> bool {
    skills_destination_available(home, |_| true)
}

fn skills_destination_available(home: &Path, available: impl FnOnce(&Dir) -> bool) -> bool {
    let uid = super::place::uid();
    let Ok(mut parent) = Dir::open_path(home, uid) else { return false };
    for component in [".claude", "skills"] {
        match parent.open_dir(component) {
            Ok(dir) if dir.stat().is_ok_and(|stat| stat.private_dir(uid)) => parent = dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return parent.stat_at(component).is_ok_and(|entry| entry.is_none()) && parent.can_create_entries();
            }
            _ => return false,
        }
    }
    parent.can_create_entries() && available(&parent)
}

fn entry_state(parent: &Result<Dir, std::io::ErrorKind>, name: &str, matches: impl FnOnce(&Dir) -> bool) -> Option<&'static str> {
    match parent {
        Err(std::io::ErrorKind::NotFound) => Some("removed"),
        Ok(dir) => match dir.stat_at(name) {
            Ok(None) => Some("removed"),
            Ok(Some(_)) if matches(dir) => None,
            _ => Some("changed"),
        },
        Err(_) => Some("changed"),
    }
}

/// Whether the folder at `root` holds exactly the recorded names and bytes, skipping Python's cache folders. Stops at
/// the first difference, and once it has seen more entries than were recorded (so a huge folder costs no more).
fn tree_same(root: &Dir, contents: &BTreeMap<String, Option<String>>) -> bool {
    fn walk(dir: &Dir, prefix: &str, contents: &BTreeMap<String, Option<String>>, seen: &mut usize) -> bool {
        dir.visit_names(|name| {
            if name == PYCACHE && dir.open_dir(name).is_ok() {
                return true;
            }
            *seen += 1;
            if *seen > contents.len() {
                return false;
            }
            let path = format!("{prefix}{name}");
            match contents.get(&path) {
                Some(None) => dir.open_dir(name).is_ok_and(|child| walk(&child, &format!("{path}/"), contents, seen)),
                Some(Some(h)) => dir.read(name, MAX_FILE).is_ok_and(|bytes| sha256_hex(&bytes) == *h),
                None => false,
            }
        }).unwrap_or(false)
    }
    let mut seen = 0;
    walk(root, "", contents, &mut seen) && seen == contents.len()
}

#[cfg(test)]
#[path = "placed_tests.rs"]
mod tests;
