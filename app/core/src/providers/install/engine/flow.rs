//! Plan and run a one-click engine install (D7 design E5-E7; bhishma C3, C4, C5, C7, C8, C9, C10).
//!
//! The plan is read-only. The run holds the install lock, recomputes the plan and requires the same hash, then:
//! stage the verified bytes, write the workflows itself, swap in, re-hash the tree, run the engine's own installer with
//! `--no-hooks` (so Claude Code's settings are never read or written), re-hash again and require the manifest check to
//! pass, then record and commit. Any failure rolls back exactly; a rollback it can't confirm marks the engine Broken.
//! The app never opens the signing key: it checks it by `lstat` only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::bundle::{self, Engine};
use super::extras;
use super::placed;
use super::fsat::{Dir, Kind};
use super::place::{self, Found, Place, SKILL};
use super::workflows;
use super::Pin as BuildPin;
use crate::providers::install::plan::{Pin, Plan};
use crate::providers::install::run::{spawn_wait, Ctx, Outcome, Report};

/// The engine's catalog id and its Broken-mark id.
pub const ID: &str = "engine";
/// The engine installer, relative to the skill folder.
pub const INSTALLER: &str = "scripts/install.sh";
/// The manifest check, relative to the skill folder: exit 0 means every listed file matches and the signature is good.
pub const CHECK: &str = "hooks/session-start.sh";
/// The engine's own timeout (C10), not the 15 minutes a package manager gets.
pub const TIMEOUT: Duration = Duration::from_secs(180);
/// The root-owned folders the engine run's PATH is (C7): never `/opt/homebrew/bin` or `/usr/local/bin`.
pub const ENGINE_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// The signing key's file name, checked by `lstat` only.
const KEY: &str = ".hmac-key";
const KEY_TMP: &str = ".hmac-key.tmp";

/// The tools the engine installer needs, at the root-owned paths it and the hooks use (no Homebrew fallback).
pub struct Tools {
    pub bash: PathBuf,
    pub jq: PathBuf,
    pub openssl: PathBuf,
    /// Whether the command line tools are installed (`/usr/bin/python3` and git are stubs without them).
    pub clt: bool,
}

impl Tools {
    pub fn system() -> Tools {
        let clt = crate::spawnlock::status(std::process::Command::new("/usr/bin/xcode-select").arg("-p").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())).is_ok_and(|s| s.success());
        Tools { bash: "/bin/bash".into(), jq: "/usr/bin/jq".into(), openssl: "/usr/bin/openssl".into(), clt }
    }

    /// The first missing tool, as a manual reason.
    fn missing(&self) -> Option<&'static str> {
        let ok = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file());
        if !ok(&self.bash) {
            return Some("engine_needs_bash");
        }
        if !ok(&self.jq) {
            return Some("engine_needs_jq");
        }
        if !ok(&self.openssl) {
            return Some("engine_needs_openssl");
        }
        None
    }
}

/// What a plan needs that isn't on disk: the user's home, app data, the app's resources, the build pin and tools.
pub struct Machine<'a> {
    pub home: &'a Path,
    pub data: &'a Path,
    pub resources: &'a Path,
    pub pin: &'a BuildPin,
    pub tools: &'a Tools,
    pub uid: u32,
    /// Whether anything is using the engine right now (an active run, a live session, an open campaign): C8.
    pub busy: &'a dyn Fn() -> bool,
}

/// The engine's offer: a plan, or the reason it can't be offered (a manual reason), with notes either way.
pub enum Offer {
    Plan(Box<Prepared>),
    Manual(&'static str),
}

/// A plan and what the run needs to carry it out.
pub struct Prepared {
    pub plan: Plan,
    pub engine: Engine,
    pub found: Found,
    pub want: BTreeMap<String, Vec<u8>>,
    /// The agents and skills in the bundle, and the ones this plan adds (those with nothing of that name there).
    pub shipped: extras::Shipped,
    pub adds: extras::Missing,
}

/// Plan the install. Read-only: it reads the bundle, the target and the workflows, and writes nothing.
pub fn plan(m: &Machine) -> Offer {
    if (m.busy)() {
        return Offer::Manual("engine_in_use");
    }
    if let Some(t) = m.tools.missing() {
        return Offer::Manual(t);
    }
    let engine = match bundle::load(m.resources, m.pin) {
        Ok(e) => e,
        Err(r) => return Offer::Manual(r.code()),
    };
    let Ok(place) = Place::open_existing(m.home, m.data, m.uid) else { return Offer::Manual("not_writable") };
    if let Err(r) = state_safe(m.home, m.uid) {
        return Offer::Manual(r);
    }
    let found = place.found();
    let (case, old_version, old_root) = match &found {
        Found::Absent => ("fresh", None, None),
        Found::Ours { version, dev, ino } => (if *version == engine.version { "repair" } else if newer(version, &engine.version) { "downgrade" } else { "update" }, Some(version.clone()), Some((*dev, *ino))),
        Found::UserCopy => return Offer::Manual("engine_user_copy"),
    };
    if let Err(reason) = place.check_staging() {
        return Offer::Manual(reason);
    }
    if !place.has_space(m.pin.unpacked) {
        return Offer::Manual("no_space");
    }
    let want = workflows::shipped(&engine);
    let snap = match place.workflows_snapshot(m.uid, &want) {
        Ok(s) => s,
        Err(r) => return Offer::Manual(r),
    };
    let shipped = extras::shipped(&engine);
    let journal = place.journal();
    let recovering = journal.as_ref().filter(|j| j.phase != place::Phase::Committed);
    let owned = recovering.and_then(|j| j.before.as_ref()).map(|b| &b.added);
    let Ok(mut adds) = extras::missing_after_recovery(place.claude.as_ref(), place.skills.as_ref(), m.uid, &shipped, owned) else { return Offer::Manual("not_writable") };
    // A name Vajra placed before is never offered again: if it is missing, the owner removed it (bhishma L4). Setup's
    // "Add back on next install" also overrides the pending journal's placement evidence for that name.
    let record = placed::load(m.data);
    let pending = journal.as_ref().and_then(place::Journal::committed_placements);
    let add_back = |which, name: &str| journal.as_ref().is_some_and(|j| record.add_back_during(which, name, &j.staged.0));
    adds.agents.retain(|n| {
        !record.agents.contains_key(n) && (add_back(placed::Which::Agent, n)
            || (!pending.is_some_and(|p| p.agents.contains_key(n)) && !recovering.is_some_and(|j| j.kept.agents.contains(n))))
    });
    adds.skills.retain(|n| {
        !record.skills.contains_key(n) && (add_back(placed::Which::Skill, n)
            || (!pending.is_some_and(|p| p.skills.contains_key(n)) && !recovering.is_some_and(|j| j.kept.placed_skills.contains(n))))
    });
    let mut notes = vec!["no_hooks", "copies_workflows"];
    if !adds.agents.is_empty() || !adds.skills.is_empty() {
        notes.push("adds_agents_skills");
    }
    if !key_exists(m.home) {
        notes.push("creates_key");
    }
    if m.home.join(".claude/vajra/.integrity-violation").exists() {
        notes.push("clears_integrity_lock");
    }
    if journal.is_some() {
        notes.push("recovers_previous");
    }
    if !m.tools.clt {
        notes.push("python3_missing");
    }
    if !place.strays().is_empty() {
        notes.push("leftovers_kept");
    }
    let skill = m.home.join(".claude/skills").join(SKILL);
    let command = vec![m.tools.bash.display().to_string(), skill.join(INSTALLER).display().to_string(), "--no-hooks".into()];
    let build = if m.pin.release { "release" } else { "development" };
    let pin = Pin::Engine {
        tgz_sha256: m.pin.sha256.clone(),
        build,
        case,
        old_version,
        old_root,
        workflows: workflows::changes(&snap, &want),
        home: m.home.display().to_string(),
        differs: matches!(found, Found::Ours { .. }).then(|| place.skills.as_ref().and_then(|s| s.open_dir(SKILL).ok()).map_or(engine.files.len(), |root| differing(&root, &engine)) as u32),
        agents: adds.agents.clone(),
        skills: adds.skills.clone(),
    };
    let source = if m.pin.release { "Bundled with Vajra Desktop".to_string() } else { "Bundled with this development build of Vajra Desktop".to_string() };
    let mut plan = Plan::new(ID, "engine_bundle", command, Vec::new(), source, engine.version.clone(), skill.display().to_string(), pin);
    plan.notes = notes;
    Offer::Plan(Box::new(Prepared { plan: plan.rehash(), engine, found, want, shipped, adds }))
}

/// Whether version `a` is newer than `b` (major.minor.patch, numerically).
fn newer(a: &str, b: &str) -> bool {
    let p = |v: &str| v.split(['.', '-', '+']).take(3).map(|n| n.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    p(a) > p(b)
}

fn key_exists(home: &Path) -> bool {
    std::fs::symlink_metadata(home.join(".claude/vajra").join(KEY)).is_ok()
}

/// bhishma C4: the state folder and the signing key are safe for the installer to touch. Checked by `lstat` only;
/// the key is never opened. A planted temp key (which the installer would follow), a key that isn't a single regular
/// file of 64 or 65 bytes (which the installer would replace), or a state folder that isn't the user's own 0700 folder
/// are each refused.
pub(crate) fn state_safe(home: &Path, uid: u32) -> Result<(), &'static str> {
    let vajra = home.join(".claude/vajra");
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(&vajra) {
        Err(_) => return Ok(()),
        Ok(m) if m.file_type().is_dir() && m.uid() == uid && m.mode() & 0o077 == 0 => {}
        Ok(_) => return Err("engine_state_unsafe"),
    }
    if std::fs::symlink_metadata(vajra.join(KEY_TMP)).is_ok() {
        return Err("engine_state_unsafe");
    }
    match std::fs::symlink_metadata(vajra.join(KEY)) {
        Err(_) => Ok(()),
        Ok(m) if m.file_type().is_file() && m.nlink() == 1 && (64..=65).contains(&m.len()) => Ok(()),
        Ok(_) => Err("engine_state_unsafe"),
    }
}

/// The key file's identity and modification time, from `lstat` only (the key is never opened or read).
fn key_id(home: &Path) -> Option<(u64, u64, i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(home.join(".claude/vajra").join(KEY)).ok().map(|m| (m.dev(), m.ino(), m.mtime(), m.mtime_nsec()))
}

/// After the run: the key is a single regular file of the user's, mode 600.
fn key_safe(home: &Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(home.join(".claude/vajra").join(KEY)).is_ok_and(|m| m.file_type().is_file() && m.uid() == uid && m.mode() & 0o777 == 0o600 && m.nlink() == 1)
}

/// The signature and tamper-flag state, restored exactly on rollback (C5).
struct SigState {
    sig: Option<Vec<u8>>,
    flag: bool,
}

fn sig_state(home: &Path) -> SigState {
    let v = home.join(".claude/vajra");
    SigState { sig: std::fs::read(v.join("manifest.sig")).ok(), flag: v.join(".integrity-violation").exists() }
}

#[cfg(test)]
thread_local! {
    /// Test only: make the next `restore_sig` fail without changing anything.
    pub static FAULT_SIG_RESTORE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Put the signature and the tamper flag back as `s` had them. False if any part could not be confirmed (Codex P1 on
/// #213: a failed restore is never reported as a clean rollback).
fn restore_sig(home: &Path, s: &SigState) -> bool {
    #[cfg(test)]
    if FAULT_SIG_RESTORE.with(|f| f.replace(false)) {
        return false;
    }
    let v = home.join(".claude/vajra");
    let gone = |r: std::io::Result<()>| r.is_ok() || r.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let sig_ok = match &s.sig {
        Some(b) => {
            let tmp = v.join("manifest.sig.vajra-restore");
            let _ = std::fs::remove_file(&tmp);
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&tmp).is_ok_and(|mut f| {
                std::io::Write::write_all(&mut f, b).is_ok() && f.sync_all().is_ok() && std::fs::rename(&tmp, v.join("manifest.sig")).is_ok()
            })
        }
        None => gone(std::fs::remove_file(v.join("manifest.sig"))),
    };
    let flag = v.join(".integrity-violation");
    let flag_ok = if s.flag { flag.exists() || std::fs::write(&flag, b"").is_ok() } else { gone(std::fs::remove_file(&flag)) };
    sig_ok && flag_ok
}

/// Re-hash the installed tree against `engine` (C3): every file present, regular, one link, the right bytes, and no
/// file the engine doesn't have under the folders code runs from.
pub fn tree_matches(root: &Dir, engine: &Engine) -> bool {
    for f in &engine.files {
        let mut parts: Vec<&str> = f.name.split('/').collect();
        let Some(file) = parts.pop() else { return false };
        let Ok(dir) = root.open_dir_path(&parts) else { return false };
        if dir.read(file, 64 << 20).ok().as_deref() != Some(f.bytes.as_slice()) {
            return false;
        }
    }
    // No extra files where code is loaded from.
    for top in ["hooks", "scripts", "config", "workflows", "atman"] {
        let Ok(d) = root.open_dir(top) else { continue };
        if extra(&d, top, engine) {
            return false;
        }
    }
    true
}

/// How many of the bundle's files the installed tree lacks or has different bytes for (the sheet's "N files differ").
fn differing(root: &Dir, engine: &Engine) -> usize {
    engine
        .files
        .iter()
        .filter(|f| {
            let mut parts: Vec<&str> = f.name.split('/').collect();
            let Some(file) = parts.pop() else { return true };
            root.open_dir_path(&parts).ok().and_then(|d| d.read(file, 64 << 20).ok()).as_deref() != Some(f.bytes.as_slice())
        })
        .count()
}

fn extra(d: &Dir, prefix: &str, engine: &Engine) -> bool {
    let Ok(names) = d.list() else { return true };
    names.into_iter().any(|n| {
        let path = format!("{prefix}/{n}");
        match d.stat_at(&n) {
            Ok(Some(s)) if s.kind == Kind::Dir => d.open_dir(&n).map_or(true, |sub| extra(&sub, &path, engine)),
            Ok(Some(s)) if s.kind == Kind::File => engine.get(&path).is_none(),
            _ => true,
        }
    })
}

/// Hold the install lock (C8): an exclusive `flock` on `~/.claude/.vajra-install/lock`, so two app instances never
/// install at once. Returns the held lock; dropping it releases.
/// Not closed here (bhishma L1 on #311): a same-user process can take this lock itself and so hold installs (and, by
/// check 6, launches) off until it lets go. It fails closed, never open; only the agent sandbox keeps agents from it.
fn lock(place: &Place) -> Result<Held, &'static str> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let name = std::ffi::CString::new("lock").expect("no NUL");
    // SAFETY: a valid dir fd and name; O_NOFOLLOW so a planted link isn't followed.
    // O_NONBLOCK: a FIFO planted as the lock can't hang the open; anything but a regular file is refused.
    let fd = unsafe { libc::openat(place.work.raw(), name.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK, 0o600) };
    if fd < 0 {
        return Err("io");
    }
    let f = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    if !f.metadata().is_ok_and(|m| m.file_type().is_file()) {
        return Err("io");
    }
    #[cfg(test)]
    if let Some(hook) = BEFORE_FLOCK.with(|h| h.borrow_mut().take()) {
        hook();
    }
    // SAFETY: a valid fd.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("setup_running");
    }
    let held = Held(f);
    // bhishma L2 on #311: the name may have been swapped for another file between the open and the lock, and another
    // instance would then lock that one. The lock counts only if the name is still the inode we locked.
    use std::os::unix::fs::MetadataExt;
    let ours = held.0.metadata().map(|m| (m.dev(), m.ino())).ok();
    let named = place.work.stat_at("lock").ok().flatten().filter(|s| s.kind == Kind::File).map(|s| (s.dev, s.ino));
    if ours.is_none() || ours != named {
        return Err("setup_running");
    }
    Ok(held)
}

#[cfg(test)]
thread_local! {
    /// Model another process swapping the lock name between `lock`'s open and its `flock`.
    pub(crate) static BEFORE_FLOCK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// The held install lock. A child another thread forks meanwhile shares the lock's open file description until it
/// execs, so closing our fd alone would leave the lock held for that child's window: dropping unlocks first.
struct Held(std::fs::File);

impl Drop for Held {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: a valid fd; LOCK_UN releases the lock on the open file description, whoever else shares it.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// Whether an engine install holds the install lock right now (C8: check 6 refuses with `engine_installing`). Read
/// only: the lock file is opened without `O_CREAT` and probed with a shared, non-blocking `flock`, so nothing is
/// created and a run is never delayed. The open is non-blocking too, so a FIFO planted there can't hang Set up or
/// check 6 (Codex P2 on #213). Only a missing lock means no install; a link, a special file or one that can't be
/// opened counts as an install running (fail closed).
/// `.claude` and the work folder are opened by descriptor, never following a link, and the lock is opened in the work
/// folder's descriptor as `lock` does (bhishma L3 on #311): a link in place of the work folder no longer points the
/// probe at a lock no install holds. A `.claude` that is a link (or not a folder) reads as no install: the install
/// refuses to run under one, so none can be running there.
pub fn installing(home: &Path) -> bool {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let missing = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let open = || -> std::io::Result<std::fs::File> {
        let home = std::fs::File::open(home)?;
        let at = |dir: libc::c_int, name: &str, flags: libc::c_int| -> std::io::Result<OwnedFd> {
            let n = std::ffi::CString::new(name).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
            // SAFETY: a valid dir fd and a NUL-terminated name; the fd is owned below.
            let fd = unsafe { libc::openat(dir, n.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
            if fd < 0 { Err(std::io::Error::last_os_error()) } else { Ok(unsafe { OwnedFd::from_raw_fd(fd) }) }
        };
        // A linked `.claude` (a dotfiles setup) is not installing: `Place::open` refuses one, so no app install can hold
        // a lock under it. Read as missing, so it never blocks launches. A link at the work folder still fails closed.
        let claude = at(home.as_raw_fd(), ".claude", libc::O_RDONLY | libc::O_DIRECTORY).map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP | libc::ENOTDIR) => std::io::Error::from(std::io::ErrorKind::NotFound),
            _ => e,
        })?;
        let work = at(claude.as_raw_fd(), place::WORK, libc::O_RDONLY | libc::O_DIRECTORY)?;
        // O_NONBLOCK: a FIFO planted as the lock can't hang the probe.
        Ok(std::fs::File::from(at(work.as_raw_fd(), "lock", libc::O_RDONLY | libc::O_NONBLOCK)?))
    };
    let f = match open() {
        Ok(f) => f,
        Err(e) if missing(&e) => return false,
        Err(_) => return true,
    };
    if !f.metadata().is_ok_and(|m| m.file_type().is_file()) {
        return true;
    }
    // SAFETY: a valid fd. The shared lock taken here is released explicitly: a child forked meanwhile would otherwise
    // keep it until it execs, and an install would be refused with `setup_running` for that window.
    unsafe {
        if libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) != 0 {
            return true;
        }
        libc::flock(f.as_raw_fd(), libc::LOCK_UN);
    }
    false
}

/// Whether an engine install was interrupted: its journal is still in the app's data folder (a crash between the swap
/// and the commit leaves it, with the lock released and no Broken mark). Until a consented install recovers and
/// passes, the copy at the target was never confirmed, so check 6 refuses and the Set up row reads Broken. Read only;
/// any entry by that name counts, even one that can't be parsed (fail closed).
pub fn interrupted(data: &Path) -> bool {
    std::fs::symlink_metadata(data.join(place::JOURNAL)).is_ok()
}

/// Whether a campaign is open (C8): any `.active*` pointer in the campaigns folder. Read only.
pub fn campaign_open(home: &Path) -> bool {
    std::fs::read_dir(home.join(".claude/vajra/campaigns")).is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with(".active")))
}

/// What `run` reports to the audit and the caller.
pub struct Done {
    pub report: Report,
    /// A previous copy kept because it had been changed (C5).
    pub backup: Option<String>,
    /// Changed or replaced skills left in place as user-owned folders during recovery or rollback.
    pub kept_skills: Vec<String>,
    /// Changed agents left in place as the user's during recovery or rollback (bhishma L8).
    pub kept_agents: Vec<String>,
    pub case: &'static str,
}

/// Run a consented install of `prep` (already re-planned by the caller with an equal hash). `ctx.env` is the Setup
/// env; the caller sets HOME to `m.home` and PATH to `ENGINE_PATH` in it (C7).
pub fn run(m: &Machine, ctx: &Ctx, prep: &Prepared, check: &dyn Fn(&Path) -> bool) -> Done {
    let case = match &prep.plan.pin {
        Pin::Engine { case, .. } => *case,
        _ => "fresh",
    };
    // Every exit reports folders retained by recovery, even when a later installer attempt fails.
    let kept = std::cell::RefCell::new(extras::Kept::default());
    let done = |report: Report, backup: Option<String>| {
        audit(ctx, prep, case, &report);
        let mut k = kept.borrow().clone();
        for v in [&mut k.agents, &mut k.skills] {
            v.sort();
            v.dedup();
        }
        Done { report, backup, case, kept_skills: k.skills, kept_agents: k.agents }
    };
    let fail = |reason: &'static str| done(Report::new(Outcome::Failed, Some(reason), None), None);
    let Ok(place) = Place::open(m.home, m.data, m.uid) else { return fail("not_writable") };
    // Take away what `added` names, and record anything kept as the user's so Setup keeps naming it (bhishma L8).
    let remove_extras = |journal: &place::Journal, added: &extras::Added| -> bool {
        // Save what moved before rollback can remove any unplaced staging sources.
        let snapshot;
        let journal = if journal.placements.is_none() && added.retains_unplaced {
            let Ok(saved) = place.save_placements(journal, added) else { return false };
            snapshot = saved;
            &snapshot
        } else {
            journal
        };
        let mut retained = journal.kept.clone();
        placed::merge_kept(m.data, &journal.staged.0, &mut retained);
        let removed = extras::remove(&place.claude, &place.skills, &place.work, m.uid, added, &mut retained);
        if let Some(placements) = &journal.placements {
            for name in &retained.skills {
                if placements.skills.contains_key(name) && !retained.placed_skills.contains(name) {
                    retained.placed_skills.push(name.clone());
                }
            }
        }
        kept.borrow_mut().agents.extend(retained.agents.iter().cloned());
        kept.borrow_mut().skills.extend(retained.skills.iter().cloned());
        let journal_saved = place.save_kept(journal, &retained).is_ok();
        let record_saved = placed::note_kept(m.data, &journal.staged.0, added, &retained).is_ok();
        removed && journal_saved && record_saved
    };
    let _lock = match lock(&place) {
        Ok(l) => l,
        Err(r) => return fail(r),
    };
    if (m.busy)() {
        return fail("engine_in_use");
    }
    // A crash left a journal: recover under this consent first (C6). What the install changed outside the folder (the
    // workflows and the signature) goes back first, from the journal; both steps can be repeated, and the journal is
    // removed only once the folder is back too.
    // A Committed journal rolls forward instead: the new copy was verified with the new workflows and signature, which
    // stay (bhishma MUST-1 on #213).
    let pending = place.journal().filter(|j| j.phase != place::Phase::Committed);
    if let Some((j, b)) = pending.as_ref().and_then(|j| j.before.as_ref().map(|b| (j, b))) {
        let back = place.workflows_dir(m.uid).is_ok_and(|wf| workflows::restore(&wf, &workflows::Snapshot(b.workflows.clone())).is_ok());
        let sig_back = restore_sig(m.home, &SigState { sig: b.sig.clone(), flag: b.flag });
        // The agents and skills that install was adding go too (only ones that are still what it wrote).
        let extras_back = remove_extras(j, &b.added);
        if !(back && sig_back && extras_back) {
            // Restore the previous engine even if evidence or external files
            // still need recovery. Leave the journal and extras staging intact.
            let _ = place.restore_engine(j);
            let _ = ctx.marks.set(ID, &m.home.join(".claude/skills").join(SKILL), None, "rollback_failed");
            return done(Report::new(Outcome::Broken, Some("rollback_failed"), None), None);
        }
    }
    if place.recover().is_err() {
        let _ = ctx.marks.set(ID, &m.home.join(".claude/skills").join(SKILL), None, "rollback_failed");
        return done(Report::new(Outcome::Broken, Some("rollback_failed"), None), None);
    }
    if let Err(r) = state_safe(m.home, m.uid) {
        return fail(r);
    }
    // After recovery the target must be what the consented plan expected (same case and folder identity).
    if place.found() != prep.found {
        return fail("target_changed");
    }
    let Ok(wf) = place.workflows_dir(m.uid) else { return fail("not_writable") };
    let snap = match workflows::snapshot(&wf, prep.want.keys().cloned()) {
        Ok(s) => s,
        Err(e) => return fail(e.code()),
    };
    let sig = sig_state(m.home);
    let key_before = key_id(m.home);
    let staged = match place.stage(&prep.engine, &m.pin.sha256) {
        Ok(s) => s,
        Err(e) => return fail(e.code()),
    };
    let journal = match place.swap_in(&staged, &prep.found) {
        Ok(j) => j,
        Err(e) => {
            // bhishma M1: never delete by the staging name, which may hold the old copy after the swap. Roll back
            // through the journal; if that cannot be confirmed, the engine is Broken and the journal stays for recovery.
            let undone = match place.journal() {
                Some(j) => place.roll_back(&j).is_ok(),
                None => place.work.stat_at(&staged).ok().flatten().is_none() || place.work.remove_tree(&staged).is_ok(),
            };
            if !undone {
                let _ = ctx.marks.set(ID, &m.home.join(".claude/skills").join(SKILL), None, "rollback_failed");
                return done(Report::new(Outcome::Broken, Some("rollback_failed"), None), None);
            }
            return fail(e.code());
        }
    };
    // The agents and skills to add: the consented ones that are still absent (something that appeared since the plan is
    // left alone, and nothing the consent did not name is ever added). The skills are written into the work area only.
    let now_missing = extras::missing(Some(&place.claude), Some(&place.skills), m.uid, &prep.shipped).unwrap_or_default();
    let adds = extras::Missing {
        agents: prep.adds.agents.iter().filter(|n| now_missing.agents.contains(n)).cloned().collect(),
        skills: prep.adds.skills.iter().filter(|n| now_missing.skills.contains(n)).cloned().collect(),
    };
    let added = match extras::stage(&place.work, &prep.shipped, &adds) {
        Ok(a) => a,
        Err(_) => {
            if place.roll_back(&journal).is_err() {
                let _ = ctx.marks.set(ID, &m.home.join(".claude/skills").join(SKILL), None, "rollback_failed");
                return done(Report::new(Outcome::Broken, Some("rollback_failed"), None), None);
            }
            return fail("io");
        }
    };
    // Before the workflows or the signature change, or an agent or skill is placed, save how things were (and what is
    // being added) into the journal: a crash from here on is recovered in full by the next consented run.
    let journal = match place.save_before(&journal, place::Before { workflows: snap.0.clone(), sig: sig.sig.clone(), flag: sig.flag, added: added.clone() }) {
        Ok(j) => j,
        Err(_) => {
            if !extras::discard(&place.work, &added) || place.roll_back(&journal).is_err() {
                let _ = ctx.marks.set(ID, &m.home.join(".claude/skills").join(SKILL), None, "rollback_failed");
                return done(Report::new(Outcome::Broken, Some("rollback_failed"), None), None);
            }
            return fail("io");
        }
    };
    // The signing key after an installer attempt, whatever its exit (bhishma L2, Codex P1 on #213): a key that existed
    // before must be the same file, unchanged, and any key left must be a safe one. Either failure keeps Broken, even
    // after a rollback, since the old signatures no longer match the key.
    let key_problem = || -> Option<&'static str> {
        let now = key_id(m.home);
        if key_before.is_some() && now != key_before {
            Some("key_rewritten")
        } else if now.is_some() && !key_safe(m.home, m.uid) {
            Some("key_unsafe")
        } else {
            None
        }
    };
    let undo = |journal: &place::Journal, reason: &'static str, exit: Option<u32>| {
        let key = key_problem();
        // Keep the journal until external rollback completes. Restoring the
        // engine directory itself does not need a journal or record write.
        let outside = workflows::restore(&wf, &snap).is_ok() & restore_sig(m.home, &sig) & remove_extras(journal, &added);
        let ok = if outside {
            place.roll_back(journal).is_ok()
        } else {
            let _ = place.restore_engine(journal);
            false
        };
        if let Some(k) = key {
            let _ = ctx.marks.set(ID, &m.home.join(".claude/skills").join(SKILL), None, k);
            return done(Report::new(Outcome::Broken, Some(k), exit), None);
        }
        let restored = match &prep.found {
            Found::Absent => !m.home.join(".claude/skills").join(SKILL).exists(),
            Found::Ours { .. } => place.skills.open_dir(SKILL).is_ok_and(|d| place::unmodified(&d) || matches!(place.found(), Found::Ours { .. })),
            Found::UserCopy => false,
        };
        if ok && restored {
            done(Report::new(Outcome::RolledBack, Some(reason), exit), None)
        } else {
            let _ = ctx.marks.set(ID, &m.home.join(".claude/skills").join(SKILL), None, "rollback_failed");
            done(Report::new(Outcome::Broken, Some("rollback_failed"), exit), None)
        }
    };
    if workflows::write(&wf, &prep.want, &snap).is_err() {
        return undo(&journal, "io", None);
    }
    // Before the engine's installer runs, so its own check finds the agents its workflows call.
    if extras::place(&place.claude, &place.skills, &place.work, m.uid, &added).is_err() {
        return undo(&journal, "io", None);
    }
    let journal = match place.save_placements(&journal, &added) {
        Ok(saved) => saved,
        Err(_) => return undo(&journal, "io", None),
    };
    if !extras::discard(&place.work, &added) {
        return undo(&journal, "io", None);
    }
    let Ok(root) = place.skills.open_dir(SKILL) else { return undo(&journal, "io", None) };
    if !tree_matches(&root, &prep.engine) {
        return undo(&journal, "tree_changed", None);
    }
    let cwd = match tempdir() {
        Ok(d) => d,
        Err(_) => return undo(&journal, "io", None),
    };
    let record = placed::load(m.data);
    let omitted_agents = prep.shipped.agents.keys()
        .filter(|name| record.agents.contains_key(*name) && !prep.adds.agents.contains(name))
        .cloned().collect::<Vec<_>>().join("\n");
    let env = ctx.env.with_engine_agent_omissions(omitted_agents);
    let installer_ctx = Ctx { env: &env, ..*ctx };
    let exit = match spawn_wait(&installer_ctx, ID, prep.plan.command.clone(), &cwd) {
        Ok(e) => e,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&cwd);
            return undo(&journal, e, None);
        }
    };
    let _ = std::fs::remove_dir_all(&cwd);
    if exit != Some(0) {
        return undo(&journal, if exit.is_none() { "install_timeout" } else { "install_failed" }, exit);
    }
    let Ok(root) = place.skills.open_dir(SKILL) else { return undo(&journal, "io", exit) };
    if !tree_matches(&root, &prep.engine) {
        return undo(&journal, "tree_changed", exit);
    }
    if !check(&m.home.join(".claude/skills").join(SKILL)) {
        return undo(&journal, "not_signed", exit);
    }
    if !key_safe(m.home, m.uid) {
        let _ = ctx.marks.set(ID, &m.home.join(".claude/skills").join(SKILL), None, "key_unsafe");
        return done(Report::new(Outcome::Broken, Some("key_unsafe"), exit), None);
    }
    // bhishma L2: a key that existed before must be the same file, unchanged, after (the key is never opened).
    if key_before.is_some() && key_id(m.home) != key_before {
        let _ = ctx.marks.set(ID, &m.home.join(".claude/skills").join(SKILL), None, "key_rewritten");
        return done(Report::new(Outcome::Broken, Some("key_rewritten"), exit), None);
    }
    match place.commit(&journal, &prep.engine.version, &m.pin.sha256) {
        Ok(backup) => {
            let _ = ctx.marks.clear(ID);
            done(Report { version: Some(prep.engine.version.clone()), ..Report::new(Outcome::Installed, None, exit) }, backup)
        }
        // Once the journal is Committed the verified install is kept: the next consented run finishes it, and the
        // pending journal keeps runs off meanwhile. Before that, nothing was recorded, so it is undone.
        Err(_) if place.committed() => fail("io"),
        Err(_) => undo(&journal, "io", exit),
    }
}

fn tempdir() -> std::io::Result<PathBuf> {
    let mut b = [0u8; 8];
    // SAFETY: fills the buffer.
    unsafe { libc::arc4random_buf(b.as_mut_ptr().cast(), b.len()) };
    let d = std::env::temp_dir().join(format!("vajra-engine-cwd-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>()));
    std::fs::create_dir(&d)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
    Ok(d)
}

/// The audit line: case, version, old version, tgz and the result. No paths, tokens or env.
fn audit(ctx: &Ctx, prep: &Prepared, case: &str, r: &Report) {
    let old = match &prep.plan.pin {
        Pin::Engine { old_version, .. } => old_version.clone().unwrap_or_else(|| "none".into()),
        _ => "none".into(),
    };
    let tgz = match &prep.plan.pin {
        Pin::Engine { tgz_sha256, .. } => tgz_sha256.clone(),
        _ => String::new(),
    };
    let exit = r.exit.map_or_else(|| "none".to_string(), |c| c.to_string());
    let line = format!("setup id={ID} method=engine_bundle case={case} version={} old_version={old} tgz={tgz} exit={exit} result={}", prep.engine.version, r.outcome.word());
    let _ = crate::control::audit::append_line(ctx.audit, "SETUP", &line, std::time::SystemTime::now());
}

/// The manifest check, run as the engine's own `--check` (exit 0: every listed file matches and the signature is good).
pub fn session_check(ctx_env: &crate::providers::install::env::SetupEnv) -> impl Fn(&Path) -> bool + '_ {
    move |skill: &Path| {
        let mut cmd = std::process::Command::new("/bin/bash");
        cmd.arg(skill.join(CHECK)).arg("--check").env_clear().current_dir("/").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        for (k, v) in ctx_env.vars() {
            cmd.env(k, v);
        }
        crate::spawnlock::status(&mut cmd).is_ok_and(|s| s.success())
    }
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "real_installer_tests.rs"]
mod real_installer_tests;
