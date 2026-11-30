//! git's own lock of a worktree (`git worktree lock`), which is how stacked
//! says that one of the stack's own worktrees is taken.
//!
//! Whenever stacked takes one of the stack's own worktrees for a job (an
//! ask, a lint job, a try push, an edit by hand in `.stacked/NAME/user`), it
//! locks it with the reason `stacked: run RUN, stack NAME, pid P started
//! T`: P is the process that holds the job, T when that process started, as
//! the system says (ISO 8601, to the second, in UTC). It gives the lock up
//! when the job is over (`release`). A worktree kept for you from a review
//! is locked `stacked: kept for you, review of RUN, stack NAME`: no process
//! holds it, and it is never stale.
//!
//! A take reads `git worktree list --porcelain` once (`list`) and passes
//! over every worktree git reports as locked, whoever locked it: a lock in
//! the job form whose process is gone, or is another process that took its
//! pid since (its start time differs), is stale, and is given up then
//! (`free`), said. stacked never unlocks a lock in no form of its own, nor
//! one kept for you but when you ask it to.
//!
//! Nothing here is for the screen: every call runs git or reads the
//! system's processes, away from it.

use std::path::{Path, PathBuf};

use crate::db::Result;
use crate::git;

/// The start of every reason stacked locks a worktree with.
const OURS: &str = "stacked: ";

/// A lock git reports, as stacked reads its reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lock {
    /// Taken for a job: run `run` (or `edit-by-hand`) of stack `stack`, held
    /// by process `pid`, which started at `started`.
    Job {
        run: String,
        stack: String,
        pid: u32,
        started: String,
    },
    /// Kept for you, from the review of run `run` of stack `stack`.
    Kept { run: String, stack: String },
    /// Anyone else's: never touched.
    Other(String),
}

/// What an edit by hand writes as its run, as it has none.
pub const BY_HAND: &str = "edit-by-hand";

/// The start time written of a process whose start time cannot be read.
const UNKNOWN: &str = "unknown";

/// The reason of the lock of a job: run `run` of stack `stack`, held by
/// process `pid`, its start time read now.
pub fn job_reason(run: &str, stack: &str, pid: u32) -> String {
    let started = start_secs(pid).map_or(UNKNOWN.to_string(), iso);
    format!("{OURS}run {run}, stack {stack}, pid {pid} started {started}")
}

/// The reason of the lock of a worktree kept for you from the review of run
/// `run` of stack `stack`.
pub fn kept_reason(run: &str, stack: &str) -> String {
    format!("{OURS}kept for you, review of {run}, stack {stack}")
}

/// The lock whose reason is `reason`, as stacked reads it.
pub fn parse(reason: &str) -> Lock {
    let other = || Lock::Other(reason.to_string());
    if let Some(rest) = reason.strip_prefix(&format!("{OURS}kept for you, review of ")) {
        return match rest.split_once(", stack ") {
            Some((run, stack)) if !run.is_empty() && !stack.is_empty() => Lock::Kept {
                run: run.to_string(),
                stack: stack.to_string(),
            },
            _ => other(),
        };
    }
    let Some(rest) = reason.strip_prefix(&format!("{OURS}run ")) else {
        return other();
    };
    let Some((run, rest)) = rest.split_once(", stack ") else {
        return other();
    };
    let Some((stack, rest)) = rest.rsplit_once(", pid ") else {
        return other();
    };
    let Some((pid, started)) = rest.split_once(" started ") else {
        return other();
    };
    let Ok(pid) = pid.parse::<u32>() else {
        return other();
    };
    if run.is_empty() || stack.is_empty() || started.is_empty() {
        return other();
    }
    Lock::Job {
        run: run.to_string(),
        stack: stack.to_string(),
        pid,
        started: started.to_string(),
    }
}

impl Lock {
    /// Whether it is stale: a job's whose process is gone, or is not the one
    /// that took the lock (its start time differs: the pid reused).
    pub fn stale(&self) -> bool {
        match self {
            Lock::Job { pid, started, .. } => !alive_as(*pid, started),
            _ => false,
        }
    }
}

/// The worktrees git lists for a repository, each with its lock.
#[derive(Debug, Default, Clone)]
pub struct Listed {
    /// Each worktree's path, as `same_path` compares them, and its lock's
    /// reason: none when it is not locked, empty when it is with none.
    trees: Vec<(PathBuf, Option<String>)>,
}

/// What `git worktree list --porcelain` says of the repository of the
/// checkout at `dir`, any of its worktrees: one git call.
pub fn list(dir: &Path) -> Result<Listed> {
    Ok(parse_list(&git::git(
        dir,
        &["worktree", "list", "--porcelain"],
    )?))
}

/// The worktrees `text`, `git worktree list --porcelain`'s, lists.
pub fn parse_list(text: &str) -> Listed {
    let mut trees: Vec<(PathBuf, Option<String>)> = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            trees.push((canonical(Path::new(p)), None));
        } else if let Some(last) = trees.last_mut() {
            if line == "locked" {
                last.1 = Some(String::new());
            } else if let Some(reason) = line.strip_prefix("locked ") {
                last.1 = Some(unquoted(reason));
            }
        }
    }
    Listed { trees }
}

/// A reason as git wrote it: quoted, C style, when it has what a line
/// cannot hold.
fn unquoted(reason: &str) -> String {
    let Some(inner) = reason.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else {
        return reason.to_string();
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

impl Listed {
    /// Whether git lists the worktree at `at`.
    pub fn has(&self, at: &Path) -> bool {
        let at = canonical(at);
        self.trees.iter().any(|(p, _)| *p == at)
    }

    /// The reason of git's lock of the worktree at `at`, if git lists it
    /// locked (empty when locked with none).
    pub fn locked(&self, at: &Path) -> Option<&str> {
        let at = canonical(at);
        self.trees
            .iter()
            .find(|(p, _)| *p == at)
            .and_then(|(_, r)| r.as_deref())
    }

    /// stacked's lock of the worktree at `at`, as it reads it, if git lists
    /// it locked.
    pub fn lock(&self, at: &Path) -> Option<Lock> {
        self.locked(at).map(parse)
    }
}

/// `p` as git and stacked both name it: its real path, or, gone, its
/// folder's real path and its name.
fn canonical(p: &Path) -> PathBuf {
    if let Ok(c) = p.canonicalize() {
        return c;
    }
    match (
        p.parent().and_then(|d| d.canonicalize().ok()),
        p.file_name(),
    ) {
        (Some(d), Some(n)) => d.join(n),
        _ => p.to_path_buf(),
    }
}

/// The checkout git is run in for worktree `at`: `at` itself while it is
/// there, else `repo`, a checkout of its repository.
fn git_dir<'a>(at: &'a Path, repo: &'a Path) -> &'a Path {
    if at.join(".git").exists() { at } else { repo }
}

/// The worktree at `at` locked with `reason`, `repo` a checkout of its
/// repository.
pub fn lock(repo: &Path, at: &Path, reason: &str) -> Result<()> {
    git::git(
        git_dir(at, repo),
        &[
            "worktree",
            "lock",
            "--reason",
            reason,
            &at.to_string_lossy(),
        ],
    )?;
    Ok(())
}

/// git's lock of the worktree at `at` given up, `repo` a checkout of its
/// repository.
pub fn unlock(repo: &Path, at: &Path) -> Result<()> {
    git::git(
        git_dir(at, repo),
        &["worktree", "unlock", &at.to_string_lossy()],
    )?;
    Ok(())
}

/// The worktree at `at` locked for job `run` of stack `stack`, held by
/// process `pid`.
pub fn hold(repo: &Path, at: &Path, run: &str, stack: &str, pid: u32) -> Result<()> {
    lock(repo, at, &job_reason(run, stack, pid))
}

/// The lock of job `run` on the worktree at `at` handed to process `pid`,
/// which holds the job from now on: given up, then taken again with it.
/// Under the launch lock, as the take was, so that no take finds it free
/// meanwhile.
pub fn hand_over(repo: &Path, at: &Path, run: &str, stack: &str, pid: u32) -> Result<()> {
    unlock(repo, at)?;
    hold(repo, at, run, stack, pid)
}

/// The lock of job `run` on the worktree at `at` given up, if it is in
/// stacked's job form and names that run: never another's, nor one kept
/// for you. Whether it was. What goes wrong is said nowhere: a lock left is
/// found stale once its process is gone.
pub fn release(repo: &Path, at: &Path, run: &str) -> bool {
    let Ok(listed) = list(git_dir(at, repo)) else {
        return false;
    };
    match listed.lock(at) {
        Some(Lock::Job { run: r, .. }) if r == run => unlock(repo, at).is_ok(),
        _ => false,
    }
}

/// Whether the worktree at `at` may be taken as git's locks go: git lists
/// it unlocked, or does not list it (it is made then); or its lock is a
/// stale one of stacked's, given up now, which `say` is told.
pub fn free(listed: &Listed, repo: &Path, at: &Path, say: &dyn Fn(String)) -> bool {
    let Some(lock) = listed.lock(at) else {
        return true;
    };
    let Lock::Job {
        run, stack, pid, ..
    } = &lock
    else {
        return false;
    };
    if !lock.stale() || unlock(repo, at).is_err() {
        return false;
    }
    say(format!(
        "the worktree {} was locked for run {run} of stack {stack}, whose process {pid} is gone: stacked unlocked it",
        at.display()
    ));
    true
}

/// Whether process `pid` is there, has not exited, and is the one that
/// started at `started` (to within a second, as the boot time the system
/// gives may move by one).
pub fn alive_as(pid: u32, started: &str) -> bool {
    if pid <= 1 {
        return false;
    }
    let Some(now) = start_secs(pid) else {
        return false;
    };
    started == UNKNOWN || secs_of(started).is_some_and(|t| (now - t).abs() <= 1)
}

/// When process `pid` started, as the system says, ISO 8601 to the second;
/// none if there is no such process, or it has exited.
pub fn started_at(pid: u32) -> Option<String> {
    start_secs(pid).map(iso)
}

/// When process `pid` started, in seconds since the epoch: from
/// `/proc/P/stat`'s start time, in clock ticks since the boot, and the
/// boot time `/proc/stat` gives. None for a process exited (a zombie).
#[cfg(target_os = "linux")]
fn start_secs(pid: u32) -> Option<i64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After the command's name, in parentheses, which may hold anything.
    let fields: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
    if matches!(fields.first(), Some(&"Z") | Some(&"X") | None) {
        return None;
    }
    // Field 22, the start time; the state is field 3.
    let ticks: u64 = fields.get(19)?.parse().ok()?;
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if hz <= 0 {
        return None;
    }
    let boot: i64 = std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())?;
    Some(boot + (ticks / hz as u64) as i64)
}

/// When process `pid` started, in seconds since the epoch, as
/// `proc_pidinfo` says. None for a process exited (a zombie).
#[cfg(target_os = "macos")]
fn start_secs(pid: u32) -> Option<i64> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if n != size || info.pbi_status == libc::SZOMB {
        return None;
    }
    i64::try_from(info.pbi_start_tvsec).ok()
}

/// Elsewhere: whether the process is there alone, its start time unknown.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn start_secs(pid: u32) -> Option<i64> {
    let p = libc::pid_t::try_from(pid).ok()?;
    (unsafe { libc::kill(p, 0) } == 0).then_some(0)
}

/// `secs` since the epoch, in UTC, as ISO 8601 writes it to the second.
pub fn iso(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// The seconds since the epoch that `text`, as `iso` writes it, says.
pub fn secs_of(text: &str) -> Option<i64> {
    let t = text.strip_suffix('Z')?;
    let (date, time) = t.split_once('T')?;
    let num = |s: &str| s.parse::<i64>().ok();
    let mut d = date.splitn(3, '-').map(num);
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut h = time.splitn(3, ':').map(num);
    let (hh, mm, ss) = (h.next()??, h.next()??, h.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// Why a take found the worktree at `at` locked, said: who holds it.
pub fn held_said(at: &Path, lock: &Lock) -> String {
    match lock {
        Lock::Job {
            run, stack, pid, ..
        } => format!(
            "{} is locked for run {run} of stack {stack}, by process {pid}, which still runs",
            at.display()
        ),
        Lock::Kept { run, .. } => {
            format!("{} is kept for you, from the review of {run}", at.display())
        }
        Lock::Other(r) if r.is_empty() => format!(
            "{} is locked (git worktree lock), with no reason given",
            at.display()
        ),
        Lock::Other(r) => format!("{} is locked (git worktree lock): {r}", at.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_reads_back_as_written_and_any_other_is_another_s() {
        let r = job_reason("r5", "my, stack", std::process::id());
        let Lock::Job {
            run,
            stack,
            pid,
            started,
        } = parse(&r)
        else {
            panic!("{r}")
        };
        assert_eq!(
            (run.as_str(), stack.as_str(), pid),
            ("r5", "my, stack", std::process::id())
        );
        assert!(secs_of(&started).is_some(), "{started}");
        assert!(!parse(&r).stale(), "this process holds it");
        assert_eq!(
            parse(&kept_reason("r5", "s")),
            Lock::Kept {
                run: "r5".into(),
                stack: "s".into()
            }
        );
        assert_eq!(
            kept_reason("r5", "s"),
            "stacked: kept for you, review of r5, stack s"
        );
        for other in [
            "",
            "mine",
            "stacked: run r5",
            "stacked: run r5, stack s, pid x started 2026-01-01T00:00:00Z",
        ] {
            assert_eq!(parse(other), Lock::Other(other.into()));
            assert!(!parse(other).stale());
        }
        // Its start time not this process's: the pid reused, stale.
        let reused = format!(
            "stacked: run r5, stack s, pid {} started 2001-01-01T00:00:00Z",
            std::process::id()
        );
        assert!(parse(&reused).stale());
    }

    #[test]
    fn a_time_is_written_as_iso_8601_and_read_back() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_794_310_817), "2026-11-10T11:40:17Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
        for s in [0, 951_782_400, 1_794_310_817, 4_102_444_799] {
            assert_eq!(secs_of(&iso(s)), Some(s));
        }
        assert_eq!(secs_of("2026-13-01T00:00:00Z"), None);
        assert_eq!(secs_of("yesterday"), None);
    }

    #[test]
    fn the_porcelain_list_gives_each_worktree_s_lock() {
        let text = "worktree /nowhere/a\nHEAD 1\nbranch refs/heads/main\n\nworktree /nowhere/b\nHEAD 2\ndetached\nlocked\n\nworktree /nowhere/c\nHEAD 3\ndetached\nlocked stacked: kept for you, review of r1, stack s\n\nworktree /nowhere/d\nlocked \"two\\nlines\"\n";
        let l = parse_list(text);
        assert!(l.has(Path::new("/nowhere/a")) && !l.has(Path::new("/nowhere/e")));
        assert_eq!(l.locked(Path::new("/nowhere/a")), None);
        assert_eq!(l.locked(Path::new("/nowhere/b")), Some(""));
        assert_eq!(
            l.lock(Path::new("/nowhere/c")),
            Some(Lock::Kept {
                run: "r1".into(),
                stack: "s".into()
            })
        );
        assert_eq!(l.locked(Path::new("/nowhere/d")), Some("two\nlines"));
    }

    #[test]
    fn a_process_s_start_time_is_read_and_a_gone_one_has_none() {
        let me = std::process::id();
        let at = started_at(me).expect("this process started");
        assert!(alive_as(me, &at));
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(started_at(pid).is_none() || !alive_as(pid, &at));
    }
}
