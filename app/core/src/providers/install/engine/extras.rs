//! The agents and skills the engine's workflows call, placed by the core from the verified bytes as part of the same
//! consented install (the engine's own installer only warns that they are missing and names a script to run).
//!
//! The rule is the bundled skills script's: **add what is absent, replace nothing.** An agent file is written only where
//! no entry of that name exists; a skill folder is added only where no entry of that name exists. So nothing of the
//! user's is ever opened for writing, renamed or removed, and a rollback is exactly "take away what this install
//! added":
//! - an agent is staged with `O_EXCL`, journaled with its identity and hash, then exclusively renamed into place;
//!   removal requires that same single regular file with the bytes this install wrote;
//! - a skill is written into the private work area first, its folder identity goes into the journal, and only then is
//!   it renamed into place with an exclusive rename. It is removed again only while that same folder and its original contents are there.
//!
//! What will be added is part of the plan's hash, so the consent names it. Both lists are saved in the journal before
//! anything is placed, so a crash is recovered by the next consented run the same way a failure is undone.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use serde::{Deserialize, Serialize};

use super::bundle::Engine;
use super::fsat::{Dir, Kind, Rename};
use super::pack::sha256_hex;
use super::placed;

/// `~/.claude/agents`.
pub const AGENTS: &str = "agents";
const AGENTS_PREFIX: &str = "bundled-agents/";
const SKILLS_PREFIX: &str = "bundled-skills/";
const MAX_AGENT: u64 = 4 << 20;
const MAX_WORKFLOW: u64 = 16 << 20;

/// One file of a bundled skill: its path inside the skill folder, mode and bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillFile {
    pub path: String,
    pub mode: u32,
    pub bytes: Vec<u8>,
}

/// What the bundle carries: each agent file by name (`arjuna.md`), each skill's files by skill name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shipped {
    pub agents: BTreeMap<String, Vec<u8>>,
    pub skills: BTreeMap<String, Vec<SkillFile>>,
}

/// A single path component that is safe as an entry name here: the pack already refuses anything but plain ASCII
/// names, and this also refuses a leading dot (so nothing can name the work area or a hidden entry).
fn plain(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains('/')
}

/// The agents (`bundled-agents/<name>.md`, files directly in that folder) and skills (`bundled-skills/<skill>/...`)
/// in the verified bundle. The engine's own folder name is never a bundled skill.
pub fn shipped(engine: &Engine) -> Shipped {
    let mut out = Shipped::default();
    for f in &engine.files {
        if let Some(name) = f.name.strip_prefix(AGENTS_PREFIX) {
            if plain(name) && name.ends_with(".md") {
                out.agents.insert(name.to_string(), f.bytes.clone());
            }
        } else if let Some(rest) = f.name.strip_prefix(SKILLS_PREFIX) {
            if let Some((skill, path)) = rest.split_once('/') {
                if plain(skill) && skill != super::place::SKILL && !path.is_empty() && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..") {
                    out.skills.entry(skill.to_string()).or_default().push(SkillFile { path: path.to_string(), mode: f.mode, bytes: f.bytes.clone() });
                }
            }
        }
    }
    out
}

/// The names with no entry of any kind where they would go, in order. These are what an install adds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Missing {
    pub agents: Vec<String>,
    pub skills: Vec<String>,
}

/// Why the agents folder can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Io,
}

/// How `~/.claude/agents` is, read without following a link.
enum AgentsDir {
    /// Not there yet: the install creates it, and every agent is missing.
    Absent,
    /// A private folder of the user's.
    Ours(Dir),
    /// A link, or a folder someone else can write to: the user manages it, so the install adds no agents there.
    Unmanaged,
}

/// `~/.claude/agents` when it is the user's own private folder (the only kind an install places agents in).
pub fn agents_folder(claude: &Dir, uid: u32) -> Option<Dir> {
    match agents_dir(claude, uid) {
        Ok(AgentsDir::Ours(d)) => Some(d),
        _ => None,
    }
}

fn agents_dir(claude: &Dir, uid: u32) -> Result<AgentsDir, Refused> {
    match claude.stat_at(AGENTS).map_err(|_| Refused::Io)? {
        None => Ok(AgentsDir::Absent),
        Some(s) if s.private_dir(uid) => Ok(claude.open_dir(AGENTS).map(AgentsDir::Ours).unwrap_or(AgentsDir::Unmanaged)),
        Some(_) => Ok(AgentsDir::Unmanaged),
    }
}

fn agent_placement_dir(claude: &Dir, uid: u32) -> Result<AgentsDir, Refused> {
    Ok(match agents_dir(claude, uid)? {
        AgentsDir::Absent if !claude.can_create_entries() => AgentsDir::Unmanaged,
        AgentsDir::Ours(dir) if !dir.can_create_entries() => AgentsDir::Unmanaged,
        dir => dir,
    })
}

fn restore_dir(home: &std::path::Path) -> AgentsDir {
    let uid = super::place::uid();
    match Dir::open_path(home, uid) {
        Ok(home) => match home.open_dir(".claude") {
            Ok(claude) => agent_placement_dir(&claude, uid).unwrap_or(AgentsDir::Unmanaged),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && home.can_create_entries() => AgentsDir::Absent,
            Err(_) => AgentsDir::Unmanaged,
        },
        Err(_) => AgentsDir::Unmanaged,
    }
}

impl AgentsDir {
    fn vacant(&self, name: &str) -> bool {
        match self {
            Self::Absent => true,
            Self::Ours(dir) => dir.stat_at(name).is_ok_and(|entry| entry.is_none()),
            Self::Unmanaged => false,
        }
    }
}

pub(crate) fn agent_destination_vacant(home: &std::path::Path, name: &str) -> bool {
    restore_dir(home).vacant(name)
}

pub(crate) fn engine_allows_placement_repair(home: &std::path::Path, data: &std::path::Path) -> bool {
    super::place::Place::open_existing(home, data, super::place::uid())
        .is_ok_and(|view| !matches!(view.found(), super::place::Found::UserCopy))
}

/// What an install would add now. Read only. `claude` and `skills` are None when those folders don't exist yet (then
/// everything is missing).
pub fn missing(claude: Option<&Dir>, skills: Option<&Dir>, uid: u32, s: &Shipped) -> Result<Missing, Refused> {
    let agents = match claude.map(|c| agent_placement_dir(c, uid)).transpose()? {
        None | Some(AgentsDir::Absent) => s.agents.keys().cloned().collect(),
        Some(AgentsDir::Unmanaged) => Vec::new(),
        Some(AgentsDir::Ours(d)) => {
            let mut out = Vec::new();
            for n in s.agents.keys() {
                if d.stat_at(n).map_err(|_| Refused::Io)?.is_none() {
                    out.push(n.clone());
                }
            }
            out
        }
    };
    let skills = match skills {
        None => s.skills.keys().cloned().collect(),
        Some(d) => {
            let mut out = Vec::new();
            for n in s.skills.keys() {
                if d.stat_at(n).map_err(|_| Refused::Io)?.is_none() {
                    out.push(n.clone());
                }
            }
            out
        }
    };
    Ok(Missing { agents, skills })
}

/// The changed agents and skills a recovery or rollback left in place as the user's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub agents: Vec<String>,
    /// All skill names shown in the rollback result, including folders the owner created before placement.
    pub skills: Vec<String>,
    /// Kept skills whose installed identity was verified. Older journals only recorded the rollback notices.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placed_skills: Vec<String>,
}

/// What an install is adding, saved in the journal before any of it is placed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Added {
    /// Each agent being added, with the identity and hash recorded before placement.
    #[serde(default)]
    pub agents: BTreeMap<String, Agent>,
    /// Each skill being added: its name, the name of its staged folder in the work area, and that folder's identity.
    #[serde(default)]
    pub skills: Vec<StagedSkill>,
    /// This journal's writer keeps unplaced staging entries until it saves the placement snapshot.
    #[serde(default)]
    pub retains_unplaced: bool,
}

/// Hash-only entries from older journals are readable, but cannot prove ownership of a placed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Agent {
    Legacy(String),
    Staged { staged: String, dev: u64, ino: u64, sha256: String },
}

impl Agent {
    fn staged_name(&self) -> Option<&str> {
        match self {
            Self::Legacy(_) => None,
            Self::Staged { staged, .. } => Some(staged),
        }
    }

    fn unchanged(&self, dir: &Dir, name: &str) -> bool {
        let Self::Staged { dev, ino, sha256, .. } = self else { return false };
        dir.stat_at(name).is_ok_and(|st| st.is_some_and(|st| st.kind == Kind::File && st.nlink == 1 && (st.dev, st.ino) == (*dev, *ino)))
            && dir.read(name, MAX_AGENT).is_ok_and(|bytes| sha256_hex(&bytes) == *sha256)
    }

    /// Whether `dir/name` is still the single file this install placed, with the bytes it wrote.
    pub fn placed(&self, dir: &Dir, name: &str) -> bool {
        self.unchanged(dir, name)
    }

    fn discard(&self, work: &Dir) -> bool {
        let Some(name) = self.staged_name() else { return true };
        match work.stat_at(name) {
            Ok(None) => true,
            Ok(Some(_)) if self.unchanged(work, name) => work.remove_file(name).is_ok(),
            // Preserve a changed staging entry, and report that cleanup was incomplete.
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedSkill {
    pub name: String,
    pub staged: String,
    pub dev: u64,
    pub ino: u64,
    /// Exact relative names: None for directories, Some(sha256) for files. Older journals lack this evidence and
    /// cannot authorise deleting a placed tree.
    #[serde(default)]
    pub contents: Option<BTreeMap<String, Option<String>>>,
}

/// Compare only recorded entries, never following a link or reading an unexpected file. Directory entries count
/// too, so even an added empty directory means the user's tree must stay.
fn skill_unchanged(parent: &Dir, name: &str, k: &StagedSkill) -> bool {
    let Some(contents) = &k.contents else { return false };
    let Ok(root) = parent.open_dir(name) else { return false };
    if !root.stat().is_ok_and(|st| (st.dev, st.ino) == (k.dev, k.ino)) {
        return false;
    }
    fn walk(dir: &Dir, prefix: &str, contents: &BTreeMap<String, Option<String>>, seen: &mut usize) -> bool {
        let Ok(names) = dir.list() else { return false };
        for name in names {
            let path = format!("{prefix}{name}");
            let Some(expected) = contents.get(&path) else { return false };
            let Ok(Some(st)) = dir.stat_at(&name) else { return false };
            *seen += 1;
            match (st.kind, expected) {
                (Kind::Dir, None) => {
                    let Ok(child) = dir.open_dir(&name) else { return false };
                    if !walk(&child, &format!("{path}/"), contents, seen) {
                        return false;
                    }
                }
                (Kind::File, Some(hash)) if st.nlink == 1 => {
                    if !dir.read(&name, 16 << 20).is_ok_and(|bytes| sha256_hex(&bytes) == *hash) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }
    let mut seen = 0;
    walk(&root, "", contents, &mut seen) && seen == contents.len()
}

/// Read-only plan for the state recovery will leave: unchanged journal-owned entries will be removed, so the new
/// consent must include their replacement. Changed entries stay and are never treated as absent.
pub fn missing_after_recovery(claude: Option<&Dir>, skills: Option<&Dir>, uid: u32, s: &Shipped, recovering: Option<&Added>) -> Result<Missing, Refused> {
    let mut out = missing(claude, skills, uid, s)?;
    if let Some(added) = recovering {
        if let Some(AgentsDir::Ours(dir)) = claude.map(|c| agent_placement_dir(c, uid)).transpose()? {
            for (name, agent) in &added.agents {
                if s.agents.contains_key(name) && agent.unchanged(&dir, name) {
                    out.agents.push(name.clone());
                }
            }
        }
        if let Some(dir) = skills {
            for k in &added.skills {
                if s.skills.contains_key(&k.name) && skill_unchanged(dir, &k.name, k) {
                    out.skills.push(k.name.clone());
                }
            }
        }
    }
    out.agents.sort();
    out.agents.dedup();
    out.skills.sort();
    out.skills.dedup();
    Ok(out)
}

impl Added {
    /// A successful exclusive rename consumes the source. Skipped entries still have their staging names.
    /// Call only before any staging cleanup, and only for journals that use this protocol.
    pub fn placements_from_staging(&self, work: &Dir) -> Result<placed::Record, Refused> {
        let mut record = placed::Record::default();
        for (name, agent) in &self.agents {
            if let Agent::Staged { staged, sha256, .. } = agent {
                if work.stat_at(staged).map_err(|_| Refused::Io)?.is_none() {
                    record.agents.insert(name.clone(), placed::Entry { sha256: Some(sha256.clone()), ..placed::Entry::default() });
                }
            }
        }
        for skill in &self.skills {
            if let Some(contents) = &skill.contents {
                if work.stat_at(&skill.staged).map_err(|_| Refused::Io)?.is_none() {
                    record.skills.insert(skill.name.clone(), placed::Entry { contents: Some(contents.clone()), ..placed::Entry::default() });
                }
            }
        }
        Ok(record)
    }

    /// Names owned by this journal in the work area, including extras not yet placed.
    pub fn staged_names(&self) -> impl Iterator<Item = &str> {
        self.agents.values().filter_map(Agent::staged_name).chain(self.skills.iter().map(|k| k.staged.as_str()))
    }

    pub fn is_empty(&self) -> bool {
        self.agents.is_empty() && self.skills.is_empty()
    }
}

fn random_hex() -> String {
    let mut b = [0u8; 8];
    // SAFETY: fills the buffer.
    unsafe { libc::arc4random_buf(b.as_mut_ptr().cast(), b.len()) };
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Write missing agents and skills into private staging entries (nothing outside the work area is touched yet) and
/// say what is being added. On a failure every folder this call made is removed.
pub fn stage(work: &Dir, s: &Shipped, m: &Missing) -> Result<Added, Refused> {
    let mut added = Added { retains_unplaced: true, ..Added::default() };
    let r = (|| {
        for name in &m.agents {
            let Some(bytes) = s.agents.get(name) else { continue };
            let staged = format!("agent-{}", random_hex());
            work.write_new(&staged, bytes, 0o644).map_err(|_| Refused::Io)?;
            let st = work.stat_at(&staged).map_err(|_| Refused::Io)?.ok_or(Refused::Io)?;
            added.agents.insert(name.clone(), Agent::Staged { staged, dev: st.dev, ino: st.ino, sha256: sha256_hex(bytes) });
        }
        for name in &m.skills {
            let Some(files) = s.skills.get(name) else { continue };
            let staged = format!("skill-{}", random_hex());
            let root = work.make_dir(&staged, 0o700).map_err(|_| Refused::Io)?;
            let st = root.stat().map_err(|_| Refused::Io)?;
            let mut contents = BTreeMap::new();
            for f in files {
                contents.insert(f.path.clone(), Some(sha256_hex(&f.bytes)));
                let mut path = f.path.as_str();
                while let Some((parent, _)) = path.rsplit_once('/') {
                    contents.insert(parent.to_string(), None);
                    path = parent;
                }
            }
            added.skills.push(StagedSkill { name: name.clone(), staged: staged.clone(), dev: st.dev, ino: st.ino, contents: Some(contents) });
            for f in files {
                let mut parts: Vec<&str> = f.path.split('/').collect();
                let file = parts.pop().ok_or(Refused::Io)?;
                let mut cur = work.open_dir(&staged).map_err(|_| Refused::Io)?;
                for d in parts {
                    cur = cur.open_or_make_dir(d, 0o755).map_err(|_| Refused::Io)?;
                }
                cur.write_new(file, &f.bytes, f.mode).map_err(|_| Refused::Io)?;
            }
            // The root last: 0755, like any skill folder.
            // SAFETY: a valid fd.
            if unsafe { libc::fchmod(root.raw(), 0o755) } != 0 {
                return Err(Refused::Io);
            }
        }
        work.sync().map_err(|_| Refused::Io)
    })();
    if r.is_err() {
        discard(work, &added);
    }
    r.map(|_| added)
}

/// Remove staging entries still owned by this journal.
pub fn discard(work: &Dir, added: &Added) -> bool {
    let mut ok = true;
    for agent in added.agents.values() {
        ok &= agent.discard(work);
    }
    for k in &added.skills {
        match work.stat_at(&k.staged) {
            Ok(Some(st)) if (st.dev, st.ino) == (k.dev, k.ino) => ok &= work.remove_tree(&k.staged).is_ok(),
            Ok(_) => {}
            Err(_) => ok = false,
        }
    }
    ok
}

#[cfg(test)]
thread_local! {
    /// Test only: make the next `place` fail after it has added everything.
    pub static FAULT_AFTER_PLACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Add what is absent, leaving any destination collision and its staged source alone until the snapshot is saved.
pub fn place(claude: &Dir, skills: &Dir, work: &Dir, uid: u32, added: &Added) -> Result<(), Refused> {
    if !added.agents.is_empty() {
        let dir = match agents_dir(claude, uid)? {
            AgentsDir::Absent => Some(claude.make_dir(AGENTS, 0o755).map_err(|_| Refused::Io)?),
            AgentsDir::Ours(d) => Some(d),
            AgentsDir::Unmanaged => None,
        };
        if let Some(dir) = dir {
            for (name, agent) in &added.agents {
                let Some(staged) = agent.staged_name() else { return Err(Refused::Io) };
                if !agent.unchanged(work, staged) {
                    return Err(Refused::Io);
                }
                match work.rename(staged, &dir, name, Rename::Exclusive) {
                    Ok(()) => {}
                    Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {}
                    Err(_) => return Err(Refused::Io),
                }
            }
            dir.sync().map_err(|_| Refused::Io)?;
        }
    }
    for k in &added.skills {
        match work.rename(&k.staged, skills, &k.name, Rename::Exclusive) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {}
            Err(_) => return Err(Refused::Io),
        }
    }
    skills.sync().map_err(|_| Refused::Io)?;
    work.sync().map_err(|_| Refused::Io)?;
    #[cfg(test)]
    if FAULT_AFTER_PLACE.with(|f| f.replace(false)) {
        return Err(Refused::Io);
    }
    Ok(())
}

/// Take away what `added` names, wherever the install got to: an agent only while it is a single regular file with
/// the bytes that were written, a placed skill only while its identity and every name and byte match staging.
/// Anything else is someone else's by now and stays, with the kept names returned for the install result. A changed
/// tree is a completed recovery step; false is reserved for cleanup that could not be completed.
pub fn remove(claude: &Dir, skills: &Dir, work: &Dir, uid: u32, added: &Added, kept: &mut Kept) -> bool {
    let mut ok = true;
    if !added.agents.is_empty() {
        if let Ok(AgentsDir::Ours(dir)) = agents_dir(claude, uid) {
            for (name, agent) in &added.agents {
                if kept.agents.contains(name) {
                    continue;
                }
                match dir.stat_at(name) {
                    Ok(Some(st)) if st.kind == Kind::File && st.nlink == 1 => {
                        if agent.unchanged(&dir, name) {
                            ok &= dir.remove_file(name).is_ok();
                        } else if matches!(agent, Agent::Staged { dev, ino, .. } if (st.dev, st.ino) == (*dev, *ino)) {
                            // The file this install wrote, changed since: left as the user's, and named (bhishma L8).
                            kept.agents.push(name.clone());
                        }
                    }
                    Ok(_) => {}
                    Err(_) => ok = false,
                }
            }
            ok &= dir.sync().is_ok();
        }
    }
    for k in &added.skills {
        if kept.placed_skills.contains(&k.name) {
            continue;
        }
        match skills.stat_at(&k.name) {
            Ok(Some(st)) if st.kind == Kind::Dir && (st.dev, st.ino) == (k.dev, k.ino) => {
                if !skill_unchanged(skills, &k.name, k) {
                    if !kept.skills.contains(&k.name) {
                        kept.skills.push(k.name.clone());
                    }
                    if k.contents.is_some() {
                        kept.placed_skills.push(k.name.clone());
                    }
                    continue;
                }
                let gone = format!("rolled-back-{}", random_hex());
                ok &= skills.rename(&k.name, work, &gone, Rename::Exclusive).is_ok() && work.remove_tree(&gone).is_ok();
            }
            Ok(Some(_)) if !kept.skills.contains(&k.name) => kept.skills.push(k.name.clone()),
            Ok(_) => {}
            Err(_) => ok = false,
        }
    }
    ok &= discard(work, added);
    ok
}

/// The bundled agents that have no entry in `home/.claude/agents`, following links (a user who keeps that folder
/// elsewhere has them if the files resolve). Read only; for the Set up list.
fn agents_absent(home: &std::path::Path, names: impl IntoIterator<Item = String>) -> Vec<String> {
    let dir = home.join(".claude").join(AGENTS);
    names.into_iter().filter(|n| !dir.join(n).is_file()).collect()
}

/// Settings can schedule recorded agents even when the installed copy cannot enumerate them.
pub fn recorded_agent_restores(home: &std::path::Path, data: &std::path::Path, shipped: &Shipped) -> (Vec<String>, Vec<String>) {
    let record = super::placed::load_for_setup(data);
    let dir = restore_dir(home);
    agents_absent(home, recorded_shipped_agents(&record, shipped)).into_iter().partition(|name| dir.vacant(name))
}

fn recorded_shipped_agents<'a>(record: &'a placed::Record, shipped: &'a Shipped) -> impl Iterator<Item = String> + 'a {
    shipped.agents.keys().filter(|name| record.agents.contains_key(*name)).cloned()
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct MissingAgents {
    pub count: usize,
    pub restore: Vec<String>,
    pub required_restore: Vec<String>,
    pub occupied: Vec<String>,
    pub manual_restore: Vec<String>,
    pub required_manual_restore: Vec<String>,
}

// Match the doctor's literal agentType references and quoted Mahabharat roster names.
fn workflow_requires(workflow: &[u8], agent: &str) -> bool {
    const ROSTER: &str = "abhimanyu arjuna ashwatthama bhima bhishma dhrishtadyumna draupadi drona duryodhana hanuman karna krishna nakula sahadeva sepoy-backend-1 sepoy-frontend-1 sepoy-test-1 shakuni vidura yudhishthira";
    if agent.is_empty() || !agent.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
        return false;
    }
    let roster_name = ROSTER.split_ascii_whitespace().any(|name| name == agent);
    workflow.windows(agent.len() + 2).enumerate().any(|(start, quoted)| {
        matches!(quoted[0], b'\'' | b'"')
            && matches!(quoted[quoted.len() - 1], b'\'' | b'"')
            && &quoted[1..quoted.len() - 1] == agent.as_bytes()
            && (roster_name || {
                let prefix = &workflow[..start];
                let end = prefix.iter().rposition(|&b| b != b' ').map_or(0, |pos| pos + 1);
                prefix[..end].ends_with(b"agentType:")
            })
    })
}

fn workflow_directory(home: &std::path::Path) -> Option<(Dir, bool)> {
    let uid = super::place::uid();
    let skill = super::place::SKILL;
    let root = Dir::open_path(home, uid).and_then(|home| home.open_dir_path(&[".claude", "skills", skill]));
    if let Ok(root) = root {
        return Some((root.open_dir("workflows").ok()?, false));
    }

    // Resolve the configured engine root only. Reopen its physical path
    // through checked descriptors, and never resolve links inside its workflows.
    let path = home.join(".claude/skills").join(skill).canonicalize().ok()?;
    let checkout = Dir::open_path(&path, uid).ok()?;
    if !checkout.stat().ok()?.private_dir(uid) {
        return None;
    }
    Some((checkout.open_dir("workflows").ok()?, true))
}

fn required_restores(workflows: &Dir, restore: &[String], prefix: &str, read: impl Fn(&str) -> io::Result<Option<Vec<u8>>>) -> Option<Vec<String>> {
    if restore.is_empty() {
        return Some(Vec::new());
    }
    let mut required = BTreeSet::new();
    let complete = workflows.visit_names(|name| {
        if !name.starts_with('.') && name.starts_with(prefix) && name.ends_with(".js") {
            match read(name) {
                Ok(Some(workflow)) => required.extend(restore.iter().filter(|name| workflow_requires(&workflow, name.strip_suffix(".md").unwrap_or(name))).cloned()),
                Ok(None) => {}
                Err(_) => return false,
            }
        }
        true
    }).ok()?;
    complete.then(|| required.into_iter().collect())
}

fn active_required_restores(home: &std::path::Path, candidates: &[String]) -> Option<Vec<String>> {
    if candidates.is_empty() {
        return Some(Vec::new());
    }
    let uid = super::place::uid();
    let home_dir = Dir::open_path(home, uid).ok()?;
    let (claude, root) = if let Ok(dir) = home_dir.open_dir(".claude") {
        (dir, home.join(".claude"))
    } else {
        let target = home_dir.read_link_at(".claude").ok()?;
        let physical = home.join(target).canonicalize().ok()?;
        (Dir::open_path(&physical, uid).ok()?, physical)
    };
    let Some(stat) = claude.stat_at(super::workflows::DIR).ok()? else {
        return Some(Vec::new());
    };
    let (dir, workflows) = if stat.private_dir(uid) {
        (claude.open_dir(super::workflows::DIR).ok()?, root.join(super::workflows::DIR))
    } else {
        // Resolve only a configured link, then reopen its private physical directory.
        let target = claude.read_link_at(super::workflows::DIR).ok()?;
        let physical = root.join(target).canonicalize().ok()?;
        (Dir::open_path(&physical, uid).ok()?, physical)
    };
    if !dir.stat().ok()?.private_dir(uid) {
        return None;
    }
    required_restores(&dir, candidates, "vajra-", |name| dir.read_allowing_hard_links(name, MAX_WORKFLOW).map(Some).or_else(|_| {
        // A saved workflow can be linked into Claude Code. Resolve it for
        // classification only and reopen the physical file without links.
        let target = match workflows.join(dir.read_link_at(name)?).canonicalize() {
            Ok(target) => target,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let parent = Dir::open_path(target.parent().ok_or(io::ErrorKind::InvalidData)?, uid)?;
        let name = target.file_name().and_then(|name| name.to_str()).ok_or(io::ErrorKind::InvalidData)?;
        parent.read_allowing_hard_links(name, MAX_WORKFLOW).map(Some)
    }))
}

/// Welcome counts missing agents that Repair can add and removed agents required by a workflow.
/// Settings offers targeted restore for every removed bundled placement.
pub fn agents_missing(home: &std::path::Path, data: &std::path::Path, shipped: Option<&Shipped>) -> Option<MissingAgents> {
    let bundled = home.join(".claude/skills").join(super::place::SKILL).join("bundled-agents");
    let placed = super::placed::load_for_setup(data);
    let mut names: BTreeSet<_> = match std::fs::read_dir(&bundled) {
        Ok(entries) => entries.flatten()
            .filter_map(|entry| entry.file_name().into_string().ok()).filter(|n| plain(n) && n.ends_with(".md")).collect(),
        Err(_) => {
            // A damaged managed copy can still have required agents. With no
            // engine directory at all, leave readiness to the fresh install.
            shipped?;
            Dir::open_path(bundled.parent()?, super::place::uid()).ok()?;
            BTreeSet::new()
        }
    };
    let scheduled = |name: &str| shipped.is_some_and(|bundle| bundle.agents.contains_key(name))
        && placed.agent_add_back_scheduled(name);
    if let Some(shipped) = shipped {
        names.extend(recorded_shipped_agents(&placed, shipped));
        names.extend(shipped.agents.keys().filter(|name| scheduled(name)).cloned());
    }
    let missing = agents_absent(home, names);
    if missing.is_empty() {
        return Some(MissingAgents::default());
    }
    let mut restore: Vec<_> = missing.iter().filter(|name| placed.agents.contains_key(*name)).cloned().collect();
    let linked_agents = Dir::open_path(home, super::place::uid())
        .and_then(|dir| dir.open_dir(".claude"))
        .and_then(|dir| dir.read_link_at(AGENTS))
        .is_ok();
    let workflows = workflow_directory(home);
    let manual = linked_agents || workflows.as_ref().is_some_and(|(_, linked)| *linked)
        || !engine_allows_placement_repair(home, data);
    // A scheduled restore still matters to Welcome, but no longer needs an Add back action.
    let workflow_candidates: Vec<_> = missing.iter()
        .filter(|name| placed.agents.contains_key(*name) || scheduled(name)).cloned().collect();
    let candidates = if manual { &missing } else { &workflow_candidates };
    let mut required_restore = workflows.as_ref()
        .and_then(|(dir, _)| {
            let mut required = required_restores(dir, candidates, "", |name| dir.read(name, MAX_WORKFLOW).map(Some))?;
            required.extend(active_required_restores(home, candidates)?);
            required.sort();
            required.dedup();
            Some(required)
        })
        .unwrap_or_else(|| {
            // Without workflow evidence, count these removals conservatively.
            // A managed destination can still be repaired from the app bundle.
            let mut names = candidates.clone();
            names.sort();
            names
        });
    if manual {
        restore.extend(required_restore.iter().cloned());
        restore.sort();
        restore.dedup();
        return Some(MissingAgents {
            count: required_restore.len(),
            manual_restore: restore,
            required_manual_restore: required_restore,
            ..MissingAgents::default()
        });
    }
    let count = missing.len() - candidates.len() + required_restore.len();
    restore.sort();
    let dir = restore_dir(home);
    let mut occupied: Vec<_> = missing.into_iter().filter(|name| !dir.vacant(name)).collect();
    occupied.sort();
    restore.retain(|name| occupied.binary_search(name).is_err());
    required_restore.retain(|name| restore.binary_search(name).is_ok());
    Some(MissingAgents { count, restore, required_restore, occupied, ..MissingAgents::default() })
}

#[cfg(test)]
#[path = "extras_tests.rs"]
mod tests;
