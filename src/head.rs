//! Where HEAD is, in the checkout stacked runs in, against a stack: on its
//! base with some of its patches as commits, a commit each, then maybe
//! commits that are not the stack's, forked from it; or on another base. A
//! commit is a patch when it is recorded as the patch (`Record::Commit`,
//! `Recorded`), or as another version of its change with the same diff
//! (the patch reworded in stacked since): stacked made it of the patch
//! (Move HEAD), or the patch of it (an import, Reconcile with HEAD). One
//! not recorded, in the place of a patch some such commit is recorded as,
//! is the patch when git writes the same diff of the two (`same_diffs`):
//! the same commit signed again, or amended, its message too. One that is
//! none of these is the patch still when its message is the patch's and
//! git writes the diff the patch holds of it (`as_patches`): the commit
//! made again, its hash all that differs, as an edit made the same in
//! stacked and by hand in the checkout. Else the patch has no commit,
//! HEAD's own drawn `○`. The commit's message may still differ,
//! and the commit is marked so: `≠` when its message says something other than the
//! patch's; `!`, with the moz-phab feature, when it names a Differential
//! Revision the patch does not name (none, or another), which wins over
//! `≠`. stacked never writes a commit's message into the stack.
//!
//! And HEAD moved to a place on the stack (`move_to`, Move HEAD): detached
//! there, the commits the checkout has that are the stack's taken as they
//! are, the rest applied (`git::am_commits`: the same patch on the same
//! parent always the same commit, unsigned) and recorded as their patches,
//! the branch it was on as it was. A commit marked
//! `!` is never rewritten nor dropped: everything up to and including the
//! last of them is kept as it is, and HEAD goes nowhere below it. Above it,
//! Move HEAD replaces commits only when HEAD is exactly the commit stacked
//! last left it at, in this checkout on this stack (the database remembers
//! it, each move replacing it: `Db::moved`), whatever the stack has become
//! since; or when HEAD is on the stack, its commits the stack's first
//! patches with nothing above them and no mark; or when a branch or tag
//! points to HEAD (`Head::refs`), which keeps HEAD's commits as they are
//! wherever HEAD goes, the branch HEAD is on too. Else it is refused, with
//! why: the commits might be yours, made or amended outside stacked, and
//! nothing would keep them once HEAD moved away. HEAD
//! following a review (`follow`) moves only from where it was seen in sync
//! with the stack. Each move remembers where it left HEAD.
//!
//! Refused, `Move HEAD…` shows why, and what you can do in your checkout
//! so that it moves HEAD: what that view shows of the checkout's commits is
//! read away from the screen (`read`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::db::{Db, Patch, Result, Stack, err};
use crate::git::{self, git, git_in};

/// The commits of your checkout recorded as the patches of a stack
/// (`Record::Commit`), by the patch's id, oldest first: those of the patch
/// itself, and those of every version of its change, each with the digest
/// of that version's diff (`db::diff_digest`). Taken from the database in
/// memory, so that HEAD is looked at away from it, and from the screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recorded(HashMap<String, PatchCommits>);

/// The commits recorded as a patch, and those recorded as each version of
/// its change, with the digest of that version's diff.
type PatchCommits = (Vec<String>, Vec<(String, String)>);

impl Recorded {
    /// Those of `patches`, from `db`.
    pub fn of(db: &Db, patches: &[&Patch]) -> Recorded {
        Recorded(
            patches
                .iter()
                .map(|p| {
                    let own = db.commits_of(&p.id).into_iter().map(String::from).collect();
                    let versions = db
                        .commits_of_change(&p.change)
                        .into_iter()
                        .map(|c| (c.commit.clone(), c.diff.clone()))
                        .collect();
                    (p.id.clone(), (own, versions))
                })
                .collect(),
        )
    }

    /// The patch of `patches` that commit `sha` is recorded as, or as
    /// another version of whose change, whatever that version's diff: the
    /// patch the commit is a version of, its code the same or not.
    pub fn version_of<'a>(&self, sha: &str, patches: &[&'a Patch]) -> Option<&'a Patch> {
        patches.iter().copied().find(|p| {
            self.0.get(&p.id).is_some_and(|(own, versions)| {
                own.iter().any(|c| c == sha) || versions.iter().any(|(c, _)| c == sha)
            })
        })
    }

    /// The commits that are patch `p`: those recorded as another version
    /// of its change with the same diff (reworded, its author another),
    /// which differ from it by their message alone, as a commit marked `≠`
    /// or `!` does, oldest first; then those recorded as it, oldest first,
    /// so that the last are its own (`same_diffs` compares the last).
    fn commits(&self, p: &Patch) -> Vec<String> {
        let Some((own, versions)) = self.0.get(&p.id) else {
            return vec![];
        };
        let mut out = Vec::new();
        if versions.iter().any(|(c, _)| !own.contains(c)) {
            let digest = crate::db::diff_digest(&p.diff);
            for (c, d) in versions {
                if *d == digest && !own.contains(c) && !out.contains(c) {
                    out.push(c.clone());
                }
            }
        }
        out.extend(own.iter().cloned());
        out
    }
}

/// How many of the commits recorded as a patch a commit not recorded is
/// compared with (`same_diffs`): the latest.
const COMPARED: usize = 4;
use crate::ops;

/// Where HEAD is.
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    /// The checkout's top.
    pub dir: PathBuf,
    /// The branch it is on, if it is on one; its commit.
    pub branch: Option<String>,
    pub commit: String,
    pub at: At,
    /// The branches and tags that point to its commit, the branch it is on
    /// too, as git names them in full (`refs/heads/main`, `refs/tags/v1`):
    /// they keep its commits wherever HEAD goes.
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum At {
    /// On the stack's base, its first patches as commits, if any, then the
    /// commits of its own, if any.
    Stack(OnStack),
    /// Not on the stack: its base is not below HEAD.
    Elsewhere,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OnStack {
    /// The commits that are the stack's first patches, bottom first: the
    /// trunk HEAD and the stack share.
    pub commits: Vec<String>,
    /// Of those, the places (from 0) that are marked: the commit's message
    /// as taken, and its mark.
    pub marks: Vec<(usize, String, Mark)>,
    /// The commits above them to HEAD, which are not the stack's, bottom
    /// first: with them, HEAD forks from the stack.
    pub above: Vec<String>,
    /// The subjects of the first of those, as many as `SHOWN`.
    pub subjects: Vec<String>,
}

/// How many of the commits HEAD alone has the patches pane draws by their
/// subject.
pub const SUBJECTS: usize = 3;

/// How many of the commits HEAD alone has are read by their subject: as
/// many as the view of why Move HEAD does not move HEAD lists, each read
/// whole there (`read`); the patches pane draws the first `SUBJECTS`.
pub const SHOWN: usize = 10;

/// The mark of a commit of HEAD's with the same diff as its patch, whose
/// message is not the patch's.
#[derive(Debug, Clone, PartialEq)]
pub enum Mark {
    /// `≠`: its message says something other than the patch's, as compared
    /// (`compared`).
    Message,
    /// `!`, with the moz-phab feature: it names a Differential Revision,
    /// `theirs` (`D123`), that the patch does not name; the patch's own, if
    /// it names one.
    Revision {
        theirs: String,
        ours: Option<String>,
    },
}

impl Mark {
    /// As the patches pane draws it.
    pub fn sign(&self) -> &'static str {
        match self {
            Mark::Message => "≠",
            Mark::Revision { .. } => "!",
        }
    }

    /// What it says of the commit of patch `k` (from 0): `the commit of
    /// patch 2 names D34, which the patch does not name`.
    pub fn said(&self, k: usize) -> String {
        let n = k + 1;
        match self {
            Mark::Message => {
                format!("the commit of patch {n} has a message other than the patch's")
            }
            Mark::Revision { theirs, ours: None } => {
                format!("the commit of patch {n} names {theirs}, which the patch does not name")
            }
            Mark::Revision {
                theirs,
                ours: Some(o),
            } => format!("the commit of patch {n} names {theirs}, where the patch names {o}"),
        }
    }
}

/// Which case lets Move HEAD replace HEAD's commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    /// HEAD is exactly the commit stacked last left it at, in this checkout
    /// on this stack: Move HEAD replaces it with the stack as it is now,
    /// whatever the stack has become since.
    AsLeft,
    /// HEAD is on the stack, its commits the stack's first patches, with
    /// nothing above them and no mark.
    OnStack,
    /// A branch or tag points to HEAD (`Head::refs`): it keeps HEAD's
    /// commits as they are, so Move HEAD may put HEAD at any patch, from
    /// wherever HEAD is.
    Kept,
}

/// What Move HEAD may do from where HEAD is: the case that lets it, else
/// why it is refused; and how many patches HEAD keeps as they are in the
/// checkout, up to and including its last commit marked `!`, below which
/// it goes nowhere (none when no commit is so marked).
#[derive(Debug, Clone, PartialEq)]
pub struct Moves {
    pub case: std::result::Result<Case, String>,
    pub locked: usize,
}

impl Moves {
    /// Whether HEAD may be moved to the place with `n` patches.
    pub fn to(&self, n: usize) -> bool {
        self.case.is_ok() && n >= self.locked
    }

    /// Whether a file may be edited by hand in this checkout, moved to the
    /// patch for the edit and back: only while Move HEAD may move HEAD,
    /// and no commit is marked `!`.
    pub fn edits_here(&self) -> bool {
        self.case.is_ok() && self.locked == 0
    }
}

impl Head {
    /// Where it is in git's words: `on main at 1a2b3c4d5e6f`, `detached at
    /// 1a2b3c4d5e6f`.
    pub fn git_said(&self) -> String {
        let short = &self.commit[..12.min(self.commit.len())];
        match &self.branch {
            Some(b) => format!("on {b} at {short}"),
            None => format!("detached at {short}"),
        }
    }

    /// The branch HEAD is on, else its commit, short.
    pub fn on(&self) -> String {
        self.branch
            .clone()
            .unwrap_or_else(|| self.commit[..8.min(self.commit.len())].to_string())
    }

    /// How many of the stack's patches it has, if it is on the stack.
    pub fn patches(&self) -> Option<usize> {
        match &self.at {
            At::Stack(on) => Some(on.commits.len()),
            At::Elsewhere => None,
        }
    }

    /// The mark of the commit of patch `k` (from 0), if it has one.
    pub fn mark(&self, k: usize) -> Option<&Mark> {
        let At::Stack(on) = &self.at else { return None };
        on.marks
            .iter()
            .find(|(at, _, _)| *at == k)
            .map(|(_, _, m)| m)
    }

    /// Whether it is in sync with a stack of `n` patches: on its top, each
    /// patch a commit with the patch's message, its trailer naming the
    /// revision too, and no commit above.
    pub fn in_sync(&self, n: usize) -> bool {
        matches!(&self.at, At::Stack(on) if on.commits.len() == n && on.marks.is_empty() && on.above.is_empty())
    }

    /// How many patches HEAD keeps as they are, up to and including its
    /// last commit marked `!`: none when no commit is.
    pub fn locked(&self) -> usize {
        let At::Stack(on) = &self.at else { return 0 };
        on.marks
            .iter()
            .filter(|(_, _, m)| matches!(m, Mark::Revision { .. }))
            .map(|(k, _, _)| k + 1)
            .max()
            .unwrap_or(0)
    }

    /// Why HEAD goes nowhere below its last commit marked `!`, said, if one
    /// is: `HEAD is locked below patch 2: the commit of patch 2 names D34,
    /// which the patch does not name`.
    pub fn lock_said(&self) -> Option<String> {
        let n = self.locked();
        let m = self.mark(n.checked_sub(1)?)?;
        Some(format!("HEAD is locked below patch {n}: {}", m.said(n - 1)))
    }

    /// What Move HEAD may do from here, stacked having last left HEAD at
    /// commit `left` in this checkout on this stack, if it did.
    pub fn moves(&self, left: Option<&str>) -> Moves {
        let locked = self.locked();
        let case = if left == Some(self.commit.as_str()) {
            Ok(Case::AsLeft)
        } else {
            match &self.at {
                At::Stack(on) if on.above.is_empty() && on.marks.is_empty() => Ok(Case::OnStack),
                _ if !self.refs.is_empty() => Ok(Case::Kept),
                At::Stack(on) => Err(not_made(on)),
                At::Elsewhere => Err(format!(
                    "HEAD is not on the stack's base, nor where stacked last left it: {ONLY}"
                )),
            }
        };
        Moves { case, locked }
    }

    /// The branches and tags that point to it, said: `the branch main`,
    /// `the branch main and the tag v1`; none if none does.
    pub fn refs_said(&self) -> Option<String> {
        let (mut branches, mut tags) = (Vec::new(), Vec::new());
        for r in &self.refs {
            match (r.strip_prefix("refs/heads/"), r.strip_prefix("refs/tags/")) {
                (Some(b), _) => branches.push(b.to_string()),
                (_, Some(t)) => tags.push(t.to_string()),
                _ => {}
            }
        }
        let kind = |names: Vec<String>, one: &str, many: &str| match names.len() {
            0 => None,
            1 => Some(format!("the {one} {}", names[0])),
            _ => Some(format!("the {many} {}", and(&names))),
        };
        let said: Vec<String> = [
            kind(branches, "branch", "branches"),
            kind(tags, "tag", "tags"),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!said.is_empty()).then(|| and(&said))
    }

    /// That the branches and tags that point to it do, said with its verb:
    /// `the branch main points`, `the branch main and the tag v1 point`;
    /// none if none does.
    pub fn refs_point(&self) -> Option<String> {
        let said = self.refs_said()?;
        Some(format!(
            "{said} {}",
            if self.refs.len() == 1 {
                "points"
            } else {
                "point"
            }
        ))
    }

    /// How many of HEAD's commits a move to the place with `n` patches
    /// keeps as they are: those up to and including the last marked `!`,
    /// then those after it that are their patch, message too, up to the
    /// place.
    fn keeps(&self, n: usize) -> usize {
        let At::Stack(on) = &self.at else { return 0 };
        let mut keep = self.locked();
        while keep < on.commits.len() && keep < n && self.mark(keep).is_none() {
            keep += 1;
        }
        keep
    }

    /// Where it is on stack `name`, said: `at patch 2 of s, then 1 commit
    /// not in the stack`, `not on s`.
    pub fn said(&self, name: &str) -> String {
        let At::Stack(on) = &self.at else {
            return format!("not on {name}: the stack's base is not below it");
        };
        let mut out = format!("at {}", place(name, on.commits.len()));
        if !on.above.is_empty() {
            let n = on.above.len();
            out += &format!(
                ", then {n} commit{} not in the stack",
                if n == 1 { "" } else { "s" }
            );
        }
        out
    }
}

/// When Move HEAD moves HEAD, said after why it does not.
pub const ONLY: &str = "Move HEAD moves HEAD only when HEAD is on the stack with no marks, or as stacked last left it, or when a branch or tag points to HEAD";

/// Why Move HEAD does not replace the commits of `on`, HEAD not where
/// stacked last left it: what of them stacked did not make.
fn not_made(on: &OnStack) -> String {
    let mut what = Vec::new();
    if !on.above.is_empty() {
        let n = on.above.len();
        let (commits, are) = if n == 1 {
            ("1 commit".to_string(), "is")
        } else {
            (format!("{n} commits"), "are")
        };
        let after = match on.commits.len() {
            0 => "the base".to_string(),
            k => format!("patch {k}"),
        };
        what.push(format!("{commits} after {after} {are} not the stack's"));
    }
    let messages: Vec<usize> = on
        .marks
        .iter()
        .filter(|(_, _, m)| *m == Mark::Message)
        .map(|(k, _, _)| *k)
        .collect();
    if !messages.is_empty() {
        let (s, have) = if messages.len() == 1 {
            ("", "has")
        } else {
            ("s", "have")
        };
        what.push(format!(
            "the commit{s} of {} {have} a message other than the stack's",
            patches_said(&messages)
        ));
    }
    for (k, _, m) in on.marks.iter().filter(|(_, _, m)| *m != Mark::Message) {
        what.push(m.said(*k));
    }
    format!(
        "HEAD has commits stacked did not make, as {}: {ONLY}",
        and(&what)
    )
}

/// `a`, `a and b`, `a, b and c`.
pub fn and(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `the base of s`, `patch 2 of s`: HEAD's place with `n` of stack `name`'s
/// patches.
pub fn place(name: &str, n: usize) -> String {
    match n {
        0 => format!("the base of {name}"),
        n => format!("patch {n} of {name}"),
    }
}

/// `patch 2`, `patches 2 and 3`, `patches 1, 2 and 4`: places from 0.
pub fn patches_said(places: &[usize]) -> String {
    let n: Vec<String> = places.iter().map(|k| (k + 1).to_string()).collect();
    match n.as_slice() {
        [one] => format!("patch {one}"),
        [rest @ .., last] => format!("patches {} and {last}", rest.join(", ")),
        [] => "no patch".into(),
    }
}

/// Where HEAD is in the checkout at `here`, against stack `name`: none if
/// `here` is no checkout of the stack's repository, or the stack has no
/// base.
pub fn find(db: &Db, name: &str, here: &Path) -> Result<Option<Head>> {
    let s = db.stack(name)?;
    let patches: Vec<&Patch> = s.patches.iter().map(|id| db.patch(id)).collect();
    of_stack(
        db.repo.as_deref(),
        s,
        &patches,
        &Recorded::of(db, &patches),
        here,
    )
}

/// As `find`, of stack `s` of `patches`, the commits recorded as them
/// `recorded`.
pub fn of_stack(
    repo: Option<&Path>,
    s: &Stack,
    patches: &[&Patch],
    recorded: &Recorded,
    here: &Path,
) -> Result<Option<Head>> {
    let Ok((repo, base)) = ops::base_in(repo, s) else {
        return Ok(None);
    };
    let Ok(dir) = git::checkout_of(&repo, here) else {
        return Ok(None);
    };
    Ok(Some(locate(&dir, &base, patches, recorded)?))
}

/// HEAD's commits since the stack's base read as a stack, for the stack
/// diff from the stack to HEAD that the middle draws on HEAD's line
/// (`as_stack`): each commit a patch, bottom first. A commit that is its
/// patch (`on_stack`) is the stack's patch itself, its mark kept; a commit
/// HEAD alone has, a patch made of it (`git format-patch`), of the change
/// of the patch it is a version of when it is recorded as one
/// (`Recorded::version_of`), else of the patch of the same title not taken
/// yet, else of a change of its own: so that the stack diff tells a patch
/// whose code differs from its commit by its interdiff, and a commit only
/// HEAD has as a patch added.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AsStack {
    /// The commit of the stack's base, as the checkout has it.
    pub base: String,
    /// HEAD's commits, bottom first: each one's patch, its commit and the
    /// commit under it, its first parent.
    pub patches: Vec<Patch>,
    pub commits: Vec<String>,
    pub parents: Vec<String>,
    /// Of those, the places (from 0) whose commit is marked, and the mark
    /// as the patches pane draws it (`Mark::sign`).
    pub marks: Vec<(usize, &'static str)>,
    /// How many of HEAD's own commits are past the first `READ`, and left
    /// out.
    pub left_out: usize,
}

/// How many of the commits HEAD alone has are read as patches for the
/// stack diff to HEAD (`AsStack`): the first, from the bottom.
pub const READ: usize = 50;

/// The change of a patch made of commit `sha` that no patch of the stack is
/// a version of (`AsStack`): of its own.
pub fn own_change(sha: &str) -> String {
    format!("head:{sha}")
}

/// HEAD `h` read as a stack against the stack of `patches` on `base`, the
/// commits recorded as them `recorded` (`AsStack`): in three git commands
/// at most. None when HEAD is not on the stack's base.
pub fn as_stack(
    h: &Head,
    base: &str,
    patches: &[&Patch],
    recorded: &Recorded,
) -> Result<Option<AsStack>> {
    let At::Stack(on) = &h.at else {
        return Ok(None);
    };
    let mut out = AsStack {
        base: git::rev_parse(&h.dir, base)?,
        ..AsStack::default()
    };
    let mut below = out.base.clone();
    for (k, sha) in on.commits.iter().enumerate() {
        out.patches.push(patches[k].clone());
        out.commits.push(sha.clone());
        out.parents.push(std::mem::replace(&mut below, sha.clone()));
    }
    out.marks = on.marks.iter().map(|(k, _, m)| (*k, m.sign())).collect();
    let read = &on.above[..on.above.len().min(READ)];
    out.left_out = on.above.len() - read.len();
    let Some(last) = read.last() else {
        return Ok(Some(out));
    };
    let range = format!("{below}..{last}");
    // Each commit's first parent; a merge, which no mail is made of, left
    // out.
    let parents: HashMap<String, String> = git(&h.dir, &["rev-list", "--parents", &range])?
        .lines()
        .filter_map(|l| {
            let mut shas = l.split_whitespace();
            Some((shas.next()?.to_string(), shas.next()?.to_string()))
        })
        .collect();
    let (mail, _) = git::format_patch(&h.dir, &range)?;
    let drafts = if mail.trim().is_empty() {
        vec![]
    } else {
        crate::mbox::parse_mbox(&mail)?
    };
    let mut taken: HashSet<String> = out.patches.iter().map(|p| p.change.clone()).collect();
    for d in drafts {
        let Some(sha) = d.commit.clone() else {
            continue;
        };
        let theirs = recorded
            .version_of(&sha, patches)
            .or_else(|| {
                patches
                    .iter()
                    .copied()
                    .find(|p| p.title() == d.title() && !taken.contains(&p.change))
            })
            .filter(|p| !taken.contains(&p.change));
        let change = theirs.map_or_else(|| own_change(&sha), |p| p.change.clone());
        taken.insert(change.clone());
        // Its patch's message and diff: the patch itself, on another parent.
        out.patches.push(match theirs {
            Some(p) if p.message == d.message && p.diff == d.diff => p.clone(),
            _ => Patch::new(change, d.author, d.date, d.message, d.diff),
        });
        out.parents
            .push(parents.get(&sha).cloned().unwrap_or_else(|| below.clone()));
        below = sha.clone();
        out.commits.push(sha);
    }
    Ok(Some(out))
}

/// The stack diff from the stack of `patches` to HEAD read as a stack,
/// `a` (`history::patches_diff`), what changed in each new version under
/// it: a commit that is its patch one line, its mark said in the place of
/// none (`Diffed::Patch::mark`).
pub fn stack_diff(a: &AsStack, patches: &[&Patch]) -> Vec<crate::history::Diffed> {
    let heads: Vec<&Patch> = a.patches.iter().collect();
    let mut diff = crate::history::patches_diff(vec![], patches, &heads, true);
    for d in &mut diff {
        if let crate::history::Diffed::Patch {
            at,
            added: false,
            changed: false,
            was: None,
            mark,
            ..
        } = d
        {
            *mark = a.marks.iter().find(|(k, _)| k + 1 == *at).map(|(_, m)| *m);
        }
    }
    diff
}

/// Commit `sha` of the repository at `dir` as an ask's prompt says it: its
/// subject and author, and where it stands against the stack of `patches`
/// on `base`, the commits recorded as them `recorded`, as HEAD would stand
/// there (`on_stack`); none when the repository does not have it. Read in
/// three git commands at most.
pub fn standing(
    dir: &Path,
    base: &str,
    sha: &str,
    patches: &[&Patch],
    recorded: &Recorded,
) -> Option<(String, String, String)> {
    let said = git(
        dir,
        &[
            "log",
            "-1",
            "--no-show-signature",
            "--format=%s%x00%an <%ae>",
            &format!("{sha}^{{commit}}"),
            "--",
        ],
    )
    .ok()?;
    let (subject, author) = said.trim_end().split_once('\0')?;
    let at = match at_commit(dir, base, sha, patches, recorded) {
        Err(e) => format!("not placed against the stack: {}", e.0),
        Ok(At::Elsewhere) => {
            "on another base than the stack's: the stack's base is not below it".to_string()
        }
        Ok(At::Stack(on)) => {
            let after = match on.commits.len() {
                0 => "at the stack's base".to_string(),
                n => format!("after patch {n}"),
            };
            match on.above.len() {
                0 if on.commits.is_empty() => "the stack's base itself".to_string(),
                0 => format!(
                    "on the stack: the commit of patch {}, the patches up to it its commits",
                    on.commits.len()
                ),
                k => format!(
                    "a commit of its own, not the stack's: forked from the stack {after}, with {k} commit{} of its own up to it",
                    if k == 1 { "" } else { "s" }
                ),
            }
        }
    };
    Some((subject.to_string(), author.to_string(), at))
}

/// Where HEAD is in the checkout at `here` on stack `name` of `db`, and
/// what Move HEAD may do from there: none if `here` is no checkout of the
/// stack's repository.
pub fn moves_of(db: &Db, name: &str, here: &Path) -> Result<Option<(Head, Moves)>> {
    let Some(h) = find(db, name, here)? else {
        return Ok(None);
    };
    let moves = h.moves(db.moved(name, &h.dir));
    Ok(Some((h, moves)))
}

/// Where HEAD is at `dir`, against the stack of `patches` on `base`, the
/// commits recorded as them `recorded`.
fn locate(dir: &Path, base: &str, patches: &[&Patch], recorded: &Recorded) -> Result<Head> {
    let commit = git::rev_parse(dir, "HEAD")?;
    let branch = match git::head_of(dir)? {
        git::Head::Branch(b) => Some(b),
        git::Head::Commit(_) => None,
    };
    let at = at_commit(dir, base, &commit, patches, recorded)?;
    let refs = git(
        dir,
        &[
            "for-each-ref",
            "--points-at",
            &commit,
            "--format=%(refname)",
            "refs/heads",
            "refs/tags",
        ],
    )?
    .lines()
    .filter(|l| !l.is_empty())
    .map(String::from)
    .collect();
    Ok(Head {
        dir: dir.to_path_buf(),
        branch,
        commit,
        at,
        refs,
    })
}

/// Where commit `commit` of the checkout at `dir` is against the stack of
/// `patches` on `base`, as HEAD would be there (`on_stack`): on another
/// base when the checkout cannot read the base.
fn at_commit(
    dir: &Path,
    base: &str,
    commit: &str,
    patches: &[&Patch],
    recorded: &Recorded,
) -> Result<At> {
    match git::rev_parse(dir, base) {
        Ok(base) => on_stack(dir, &base, commit, patches, recorded),
        Err(_) => Ok(At::Elsewhere),
    }
}

/// HEAD at commit `head` against the stack of `patches` on commit `base`,
/// at `dir`: the one rule every reader of HEAD goes through. HEAD's
/// commits since the base, in one `git rev-list`, each in the place of a
/// patch from the bottom: a commit recorded as that patch is it, by its
/// hash alone (`Recorded`); one not recorded is it when git writes the
/// same diff of it as of a commit recorded as the patch (`same_diffs`),
/// read only then; or, that failing, when its message is the patch's and
/// git writes the patch's own diff of it (`as_patches`).
/// The first commit that is not its patch, and those after it, are HEAD's
/// own.
fn on_stack(
    dir: &Path,
    base: &str,
    head: &str,
    patches: &[&Patch],
    recorded: &Recorded,
) -> Result<At> {
    if head == base {
        return Ok(At::Stack(OnStack::default()));
    }
    if git(dir, &["merge-base", "--is-ancestor", base, head]).is_err() {
        return Ok(At::Elsewhere);
    }
    let all: Vec<String> = git(
        dir,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            &format!("{base}..{head}"),
        ],
    )?
    .lines()
    .map(String::from)
    .collect();
    // By their hashes: the commits not recorded as their patch compared by
    // their diffs with those that are, at once; those still not their
    // patch, with the patch itself, by message, then diff.
    let upto = all.len().min(patches.len());
    let mut unsure: Vec<(usize, &str, Vec<String>)> = Vec::new();
    for (k, sha) in all.iter().enumerate().take(upto) {
        let theirs = recorded.commits(patches[k]);
        if !theirs.contains(sha) {
            unsure.push((k, sha, theirs));
        }
    }
    let asked: Vec<(usize, &str, &[String])> = unsure
        .iter()
        .filter(|(_, _, t)| !t.is_empty())
        .map(|(k, sha, t)| (*k, *sha, t.as_slice()))
        .collect();
    let mut same = same_diffs(dir, &asked)?;
    let unsure: HashSet<usize> = unsure.iter().map(|(k, _, _)| *k).collect();
    let messages = match unsure.iter().any(|k| !same.contains(k)) {
        true => commit_messages(dir, &all[..upto])?,
        false => HashMap::new(),
    };
    let left: Vec<usize> = (0..upto)
        .filter(|k| unsure.contains(k) && !same.contains(k))
        .collect();
    same.extend(as_patches(dir, &left, &all, patches, &messages)?);
    let n = (0..upto)
        .find(|k| unsure.contains(k) && !same.contains(k))
        .unwrap_or(upto);
    let messages = match messages.is_empty() {
        true => commit_messages(dir, &all[..n])?,
        false => messages,
    };
    let mut on = OnStack::default();
    for (k, sha) in all[..n].iter().enumerate() {
        let m = messages.get(sha).cloned().unwrap_or_default();
        if let Some(mark) = mark(&patches[k].message, &m) {
            on.marks.push((k, norm(&m), mark));
        }
        on.commits.push(sha.clone());
    }
    // The rest forks from the stack: what of it the patches pane draws, and
    // the view of why Move HEAD does not move HEAD lists, by subject.
    on.above = all[on.commits.len()..].to_vec();
    on.subjects = subjects(dir, &on.above[..on.above.len().min(SHOWN)])?;
    Ok(At::Stack(on))
}

/// The subject of each of `shas`, in their order.
fn subjects(dir: &Path, shas: &[String]) -> Result<Vec<String>> {
    if shas.is_empty() {
        return Ok(vec![]);
    }
    let mut args = vec!["log", "--no-walk=unsorted", "--format=%s"];
    args.extend(shas.iter().map(String::as_str));
    Ok(git(dir, &args)?.lines().map(String::from).collect())
}

/// Of `unsure`, each a place (from 0), the commit of HEAD's there, not
/// recorded as the patch there, and the commits that are: the places
/// whose commit git writes the same diff of as of one of those, the
/// latest `COMPARED` of them that the checkout has. Each diff as `git
/// diff-tree -p` writes it, git's own context and order of files, compared
/// as text, white space too, but its `index` lines and the text after a
/// hunk's `@@ … @@` (`as_compared`): the same commit signed again, or
/// amended to its patch's diff, is the patch. Two git commands, none when
/// nothing is unsure.
fn same_diffs(dir: &Path, unsure: &[(usize, &str, &[String])]) -> Result<HashSet<usize>> {
    if unsure.is_empty() {
        return Ok(HashSet::new());
    }
    // Those of the recorded commits the checkout has: a commit recorded in
    // another checkout may not be in this one.
    let mut theirs: Vec<&str> = Vec::new();
    for (_, _, recorded) in unsure {
        for c in recorded.iter().rev().take(COMPARED) {
            if !theirs.contains(&c.as_str()) {
                theirs.push(c);
            }
        }
    }
    let asked: String = theirs.iter().map(|c| format!("{c}\n")).collect();
    let types = git_in(
        dir,
        &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
        Some(&asked),
    )?;
    let had: HashSet<&str> = types
        .lines()
        .filter_map(|l| l.strip_suffix(" commit"))
        .collect();
    let mut shas: Vec<&str> = Vec::new();
    for c in unsure
        .iter()
        .map(|(_, sha, _)| *sha)
        .chain(theirs.iter().copied().filter(|c| had.contains(c)))
    {
        if !shas.contains(&c) {
            shas.push(c);
        }
    }
    let diffs = diffs_of(dir, &shas)?;
    Ok(unsure
        .iter()
        .filter(|(_, sha, recorded)| {
            let Some(ours) = diffs.get(*sha) else {
                return false;
            };
            recorded
                .iter()
                .rev()
                .take(COMPARED)
                .any(|c| c.as_str() != *sha && diffs.get(c.as_str()) == Some(ours))
        })
        .map(|(k, _, _)| *k)
        .collect())
}

/// Of `places`, each a place (from 0) whose commit of `all` is not
/// recorded as its patch of `patches` nor has the diff of one that is,
/// those whose commit is the patch all the same: its message the patch's,
/// as compared (`mark` gives none), and git writing the diff the patch
/// holds of it (`diffs_of`, each compared as `as_compared`). The commit
/// made again, its hash all that differs, as the same edit made by hand
/// in the checkout and in stacked. The messages `messages`; the diffs in
/// one git command, of those whose message is the patch's alone, none when
/// none is.
fn as_patches(
    dir: &Path,
    places: &[usize],
    all: &[String],
    patches: &[&Patch],
    messages: &HashMap<String, String>,
) -> Result<HashSet<usize>> {
    let asked: Vec<usize> = places
        .iter()
        .copied()
        .filter(|k| {
            messages
                .get(&all[*k])
                .is_some_and(|m| mark(&patches[*k].message, m).is_none())
        })
        .collect();
    if asked.is_empty() {
        return Ok(HashSet::new());
    }
    let shas: Vec<&str> = asked.iter().map(|k| all[*k].as_str()).collect();
    let diffs = diffs_of(dir, &shas)?;
    Ok(asked
        .into_iter()
        .filter(|k| {
            let ours: Vec<&str> = patches[*k].diff.lines().collect();
            diffs
                .get(all[*k].as_str())
                .is_some_and(|d| d.trim_end() == as_compared(&ours).trim_end())
        })
        .collect())
}

/// The diff of each of `shas` against its parent, in one `git diff-tree
/// -p`, as compared (`as_compared`), by sha: as git writes it whatever its
/// settings say of colours, an external diff, text conversions or the
/// prefixes of the files' paths, a binary file's change whole, a file
/// renamed said so, as `git format-patch` writes a patch's diff.
fn diffs_of<'a>(dir: &Path, shas: &[&'a str]) -> Result<HashMap<&'a str, String>> {
    let asked: String = shas.iter().map(|c| format!("{c}\n")).collect();
    let args = [
        "diff-tree",
        "-p",
        "--always",
        "--stdin",
        "-M",
        "--binary",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];
    let out = git_in(dir, &args, Some(&asked))?;
    // Each commit's diff after a line of its sha, in the order asked.
    let mut diffs: HashMap<&str, Vec<&str>> = HashMap::new();
    let (mut next, mut at) = (0, None);
    for line in out.lines() {
        if shas.get(next) == Some(&line) {
            at = Some(shas[next]);
            next += 1;
            diffs.entry(shas[next - 1]).or_default();
        } else if let Some(sha) = at {
            diffs.entry(sha).or_default().push(line);
        }
    }
    Ok(diffs
        .into_iter()
        .map(|(sha, lines)| (sha, as_compared(&lines)))
        .collect())
}

/// The lines of a diff as `same_diffs` compares them: its `index` lines
/// left out, which name the files' blobs, and the text after a hunk's
/// `@@ … @@`, which git takes from the code around it.
fn as_compared(lines: &[&str]) -> String {
    let mut out = String::new();
    for l in lines {
        if l.starts_with("index ") {
            continue;
        }
        match l
            .strip_prefix("@@ ")
            .and_then(|rest| rest.find(" @@").map(|end| &rest[..end]))
        {
            Some(ranges) => out += &format!("@@ {ranges} @@"),
            None => out.push_str(l),
        }
        out.push('\n');
    }
    out
}

/// The message of each of `shas`, by sha.
fn commit_messages(dir: &Path, shas: &[String]) -> Result<HashMap<String, String>> {
    if shas.is_empty() {
        return Ok(HashMap::new());
    }
    let mut args = vec!["log", "--no-walk=unsorted", "--format=%H%x00%B%x00"];
    args.extend(shas.iter().map(String::as_str));
    let out = git(dir, &args)?;
    let parts: Vec<&str> = out.split('\0').collect();
    Ok(parts
        .chunks(2)
        .filter(|c| c.len() == 2)
        .map(|c| (c[0].trim().to_string(), c[1].to_string()))
        .collect())
}

/// A commit of the checkout read whole, as `git show` shows it: its sha,
/// its message as taken (`norm`), and its diff, empty for a merge or a
/// commit that changes nothing. A diff of more lines than `DIFF_LINES` is
/// not kept: how many lines it has is, instead (`cut`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Commit {
    pub sha: String,
    pub message: String,
    pub diff: String,
    pub cut: Option<usize>,
}

/// How many lines a commit's diff read whole (`Commit`) may have to be
/// kept: the view of why Move HEAD does not move HEAD draws it then.
pub const DIFF_LINES: usize = 2000;

/// HEAD and the stack's base, HEAD not on it (`At::Elsewhere`), as git says
/// it cheaply: HEAD's subject; the base's, if the checkout has the base;
/// the commit the two share last, if they share one, with how many commits
/// HEAD has since it, then how many the base has; and HEAD's latest commits
/// since it (sharing none, its latest), newest first, each its sha and
/// subject, as many as `SUBJECTS`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Apart {
    pub subject: String,
    pub base: Option<String>,
    pub shared: Option<(String, usize, usize)>,
    pub latest: Vec<(String, String)>,
}

/// What the view of why Move HEAD does not move HEAD reads of the checkout
/// (`read`): the first commits only the checkout has, as many as `SHOWN`,
/// each read whole; or, HEAD not on the stack's base, how the two stand.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Read {
    pub own: Vec<Commit>,
    pub apart: Option<Apart>,
}

/// What the view of why Move HEAD does not move HEAD reads of the checkout
/// of HEAD `h`, the stack's base being `base` (`Read`): from the shas
/// `h` has, in a git command or two.
pub fn read(h: &Head, base: &str) -> Result<Read> {
    Ok(match &h.at {
        At::Stack(on) => Read {
            own: read_whole(&h.dir, &on.above[..on.above.len().min(SHOWN)])?,
            apart: None,
        },
        At::Elsewhere => Read {
            own: vec![],
            apart: Some(apart(&h.dir, &h.commit, base)?),
        },
    })
}

/// Each of `shas` read whole, in their order (`Commit`), in one `git log`:
/// as git shows a commit, whatever its settings say of colours,
/// signatures, an external diff, or the prefixes of the files' paths.
fn read_whole(dir: &Path, shas: &[String]) -> Result<Vec<Commit>> {
    if shas.is_empty() {
        return Ok(vec![]);
    }
    let mut args = vec![
        "log",
        "-p",
        "--no-walk=unsorted",
        "--no-color",
        "--no-ext-diff",
        "--no-show-signature",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--format=%x00%H%x00%B%x00",
    ];
    args.extend(shas.iter().map(String::as_str));
    let out = git(dir, &args)?;
    // Each commit is its sha, its message, then its diff, after a NUL each.
    let parts: Vec<&str> = out.split('\0').collect();
    Ok(parts
        .get(1..)
        .unwrap_or_default()
        .chunks(3)
        .filter(|c| c.len() == 3)
        .map(|c| {
            let diff = c[2].trim_start_matches('\n');
            let n = diff.lines().count();
            let (diff, cut) = if n > DIFF_LINES {
                (String::new(), Some(n))
            } else {
                (diff.to_string(), None)
            };
            Commit {
                sha: c[0].trim().to_string(),
                message: norm(c[1]),
                diff,
                cut,
            }
        })
        .collect())
}

/// HEAD at commit `head` and the stack's base `base` apart, in the checkout
/// at `dir` (`Apart`).
fn apart(dir: &Path, head: &str, base: &str) -> Result<Apart> {
    let subject = |rev: &str| -> Result<String> {
        Ok(git(
            dir,
            &["log", "-1", "--no-show-signature", "--format=%s", rev],
        )?
        .trim_end()
        .to_string())
    };
    let mut a = Apart {
        subject: subject(head)?,
        ..Apart::default()
    };
    let Ok(base) = git::rev_parse(dir, base) else {
        return Ok(a);
    };
    a.base = Some(subject(&base)?);
    let shared = git(dir, &["merge-base", head, &base])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let (n, since) = (SUBJECTS.to_string(), format!("{base}..{head}"));
    let mut latest = vec!["log", "--no-show-signature", "-n", &n, "--format=%H%x00%s"];
    match shared {
        Some(s) => {
            // HEAD's own since, then the base's.
            let counts = git(
                dir,
                &[
                    "rev-list",
                    "--left-right",
                    "--count",
                    &format!("{head}...{base}"),
                ],
            )?;
            let mut each = counts.split_whitespace().map(|c| c.parse().unwrap_or(0));
            a.shared = Some((s, each.next().unwrap_or(0), each.next().unwrap_or(0)));
            latest.push(&since);
        }
        None => latest.push(head),
    }
    a.latest = git(dir, &latest)?
        .lines()
        .filter_map(|l| l.split_once('\0'))
        .map(|(sha, s)| (sha.to_string(), s.to_string()))
        .collect();
    Ok(a)
}

/// A message as taken: each line's end trimmed, no blank line at either
/// end.
fn norm(m: &str) -> String {
    let lines: Vec<&str> = m.lines().map(str::trim_end).collect();
    let start = lines
        .iter()
        .position(|l| !l.is_empty())
        .unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(start, |e| e + 1);
    lines[start..end].join("\n")
}

/// A message as compared with another: as taken (`norm`), empty lines in
/// a row within it one, as `git am` leaves them. Two messages that differ
/// by no more than that are the same, as HEAD moved by stacked, which
/// applies patches with `git am`, has them; each is written as it is.
fn compared(m: &str) -> String {
    let taken = norm(m);
    let mut lines: Vec<&str> = Vec::new();
    for l in taken.split('\n') {
        if !(l.is_empty() && lines.last().is_some_and(|p| p.is_empty())) {
            lines.push(l);
        }
    }
    lines.join("\n")
}

/// Whether two messages are the same, as compared (`compared`): what a
/// commit marked has, taken into its patch, unmarks it.
pub fn same_message(a: &str, b: &str) -> bool {
    compared(a) == compared(b)
}

/// The mark of a commit whose message is `theirs`, its patch's `ours`, if
/// it has one: `!` when it names a revision the patch does not, else `≠`
/// when the two say otherwise, as compared (`compared`).
fn mark(ours: &str, theirs: &str) -> Option<Mark> {
    #[cfg(feature = "moz-phab")]
    if let Some(t) = revision_named(theirs) {
        let o = revision_named(ours);
        if o.as_deref() != Some(t.as_str()) {
            return Some(Mark::Revision { theirs: t, ours: o });
        }
    }
    (compared(ours) != compared(theirs)).then_some(Mark::Message)
}

/// What the mark `m` of the commit of patch `k` (from 0) says of the two
/// messages, the patch's `ours` and the commit's `theirs`, as `stacked
/// head` lists it: `patch 3 names D12 in the stack and D34 in your
/// workspace's commit` when the two differ by the revision they name, or
/// would but for it; else `the message of patch 3 differs from its
/// commit's: "Bug 3 - other words"`, its first line.
pub fn mark_said(k: usize, ours: &str, theirs: &str, m: &Mark) -> String {
    let n = k + 1;
    match (m, named_alone(ours, theirs)) {
        (Mark::Revision { theirs: t, ours: o }, _) => {
            format!(
                "patch {n} names {} in the stack and {t} in your workspace's commit",
                o.as_deref().unwrap_or("no revision")
            )
        }
        (Mark::Message, Some(o)) => {
            format!("patch {n} names {o} in the stack and no revision in your workspace's commit")
        }
        (Mark::Message, None) => format!(
            "the message of patch {n} differs from its commit's: \"{}\"",
            theirs.lines().next().unwrap_or("")
        ),
    }
}

/// The revision patch message `ours` names, when commit message `theirs`
/// is the same but for that trailer, which it has not.
#[cfg(feature = "moz-phab")]
fn named_alone(ours: &str, theirs: &str) -> Option<String> {
    (compared(&without_trailer(ours)) == compared(&without_trailer(theirs)))
        .then(|| revision_named(ours))
        .flatten()
}

/// Without the moz-phab feature, no message names a revision.
#[cfg(not(feature = "moz-phab"))]
fn named_alone(_: &str, _: &str) -> Option<String> {
    None
}

/// Message `m` without the trailer moz-phab writes to name its revision
/// (`progress::revision_trailers`).
#[cfg(feature = "moz-phab")]
fn without_trailer(m: &str) -> String {
    let trailers = crate::progress::revision_trailers(m);
    let kept: Vec<&str> = m
        .split('\n')
        .enumerate()
        .filter(|(i, _)| !trailers.contains(i))
        .map(|(_, l)| l)
        .collect();
    kept.join("\n")
}

/// The revision the trailer moz-phab writes in message `m` names, `D123`,
/// if it has that trailer (`progress::revision_trailers`).
#[cfg(feature = "moz-phab")]
fn revision_named(m: &str) -> Option<String> {
    let at = *crate::progress::revision_trailers(m).last()?;
    m.split('\n').nth(at).map(revision_of)
}

/// The revision trailer `line` names: `D123`, after its link's last slash.
#[cfg(feature = "moz-phab")]
fn revision_of(line: &str) -> String {
    let line = line.trim();
    line.rsplit('/').next().unwrap_or(line).to_string()
}

/// Whether the lines of a message, `lines`, end in a paragraph of trailers
/// after an empty line: each of its lines a trailer (`trailer`). A submit
/// to Phabricator puts a new revision's trailer there, as moz-phab does.
#[cfg(feature = "moz-phab")]
pub(crate) fn ends_in_trailers(lines: &[&str]) -> bool {
    let start = lines
        .iter()
        .rposition(|l| l.trim().is_empty())
        .map(|e| e + 1);
    start.is_some_and(|s| s < lines.len() && lines[s..].iter().all(|l| trailer(l)))
}

/// Whether `line` of a message is a trailer: a key, `: ` and a value, the
/// key a letter, then letters, digits, hyphens and spaces, as in
/// `Reviewed-by: ann`.
pub(crate) fn trailer(line: &str) -> bool {
    line.split_once(": ").is_some_and(|(key, _)| {
        key.starts_with(|c: char| c.is_ascii_alphabetic())
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == ' ')
    })
}

/// The checkout at `here`, a checkout of stack `s`'s repository, made sure
/// of before HEAD is moved: nothing of yours uncommitted to carry along. No
/// agent works there: every ask works in a worktree of its own.
fn ready(repo: Option<&Path>, s: &Stack, here: &Path, nothing: &str) -> Result<(PathBuf, String)> {
    let (repo, base) = ops::base_in(repo, s)?;
    let dir = git::checkout_of(&repo, here)?;
    if git::unfinished_tracked(&dir)? {
        return err(format!(
            "{} has uncommitted changes: commit or stash them first; {nothing}",
            dir.display()
        ));
    }
    Ok((dir, base))
}

/// HEAD of the checkout at `here` moved to stack `name` with its first `n`
/// patches applied, as Move HEAD moves it: only as `Head::moves` lets it,
/// HEAD as stacked last left it, on the stack with no mark, or a branch or
/// tag pointing to it, and to no
/// place below its last commit marked `!`; else refused, with why. Detached
/// there, the commits the checkout has that are kept (`Head::keeps`) taken
/// as they are, the rest applied as commits (unsigned); the branch it was
/// on as it was; and where it left HEAD remembered. What came of it, said.
pub fn move_to(path: &Path, name: &str, here: &Path, n: usize) -> Result<String> {
    let db = Db::load(path)?;
    let s = db.stack(name)?.clone();
    if n > s.patches.len() {
        return err(format!("{name} has {} patches", s.patches.len()));
    }
    let (dir, base) = ready(db.repo.as_deref(), &s, here, "HEAD did not move")?;
    let patches: Vec<&Patch> = s.patches.iter().map(|id| db.patch(id)).collect();
    let head = locate(&dir, &base, &patches, &Recorded::of(&db, &patches))?;
    let moves = head.moves(db.moved(name, &dir));
    if let Err(why) = &moves.case {
        return err(format!("{why}; HEAD did not move"));
    }
    if n < moves.locked {
        return err(format!(
            "{}, and Move HEAD keeps every commit up to it as it is; HEAD did not move",
            head.lock_said().unwrap_or_default()
        ));
    }
    put(path, name, &dir, &base, &patches, &head, n)
}

/// HEAD of the checkout at `here` following stack `name` to its top as a
/// review closes: only from `seen`, the commit it was at when it was seen
/// in sync with the stack before the review changed it; else refused.
/// Moved as `move_to` moves it, the commits marked `!` kept too, and where
/// it left HEAD remembered. What came of it, said.
pub fn follow(path: &Path, name: &str, here: &Path, seen: &str) -> Result<String> {
    let db = Db::load(path)?;
    let s = db.stack(name)?.clone();
    let (dir, base) = ready(db.repo.as_deref(), &s, here, "HEAD did not move")?;
    let patches: Vec<&Patch> = s.patches.iter().map(|id| db.patch(id)).collect();
    let head = locate(&dir, &base, &patches, &Recorded::of(&db, &patches))?;
    if head.commit != seen {
        return err("HEAD moved since it was seen in sync with the stack; HEAD did not move");
    }
    put(path, name, &dir, &base, &patches, &head, s.patches.len())
}

/// HEAD at `head`, in the checkout at `dir`, moved to the place with `n`
/// of `patches` on `base`: detached at the last commit it keeps
/// (`Head::keeps`), else at the base, the patches after it applied
/// (`git::am_commits`: the same patch on the same parent the same commit);
/// the branch it was on as it was, HEAD back where it was if a patch does
/// not apply. Each commit made recorded as its patch, and where it left
/// HEAD remembered, for stack `name` in the database at `path`.
fn put(
    path: &Path,
    name: &str,
    dir: &Path,
    base: &str,
    patches: &[&Patch],
    head: &Head,
    n: usize,
) -> Result<String> {
    let keep = head.keeps(n);
    let start = match (&head.at, keep) {
        (At::Stack(on), k) if k > 0 => on.commits[k - 1].clone(),
        _ => git::rev_parse(dir, base)?,
    };
    let there = place(name, n);
    if keep == n && start == head.commit {
        return Ok(format!("HEAD is at {there} already, on {}", head.on()));
    }
    let back = git::head_of(dir)?;
    git(dir, &["switch", "--quiet", "--detach", &start])?;
    let made = match git::am_commits(dir, &start, &patches[keep..n]) {
        Ok(made) => made,
        Err(e) => {
            let _ = git::back_to(dir, &back);
            return err(format!("{}; HEAD is back where it was", e.0));
        }
    };
    let mut said = match &head.branch {
        Some(b) => format!("HEAD is at {there}, detached: {b} is as it was"),
        None => format!("HEAD is at {there}, detached"),
    };
    // Each commit made recorded as its patch, and where HEAD was left.
    let left = git::rev_parse(dir, "HEAD").and_then(|c| {
        Db::edit(path, |db| {
            let mut parent = start.clone();
            for (p, commit) in patches[keep..n].iter().zip(&made) {
                db.add_commit(&p.id, &parent, commit)?;
                parent = commit.clone();
            }
            db.set_moved(name, dir, &c)
        })
    });
    if let Err(e) = left {
        said += &format!("; stacked could not remember where it left HEAD: {}", e.0);
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_compared_without_the_blanks_at_its_ends() {
        assert_eq!(
            norm("Bug 1 - two  \n\nBecause.\n\n"),
            "Bug 1 - two\n\nBecause."
        );
        assert_eq!(norm("\n\nBug 1\n"), "Bug 1");
        assert_eq!(norm(""), "");
    }

    /// The trailer moz-phab writes.
    const TRAILER: &str = "Differential Revision: https://phabricator.services.mozilla.com/D123";

    #[test]
    fn empty_lines_in_a_row_are_one_as_git_am_leaves_them() {
        // Two empty lines under the title, then one of spaces: one, as git
        // am leaves them; as taken, they stay.
        let run = "Bug 1 - two\n\n\n  \nBecause.";
        assert_eq!(
            (compared(run), norm(run)),
            (
                "Bug 1 - two\n\nBecause.".to_string(),
                "Bug 1 - two\n\n\n\nBecause.".to_string()
            )
        );
        assert_eq!(mark(run, "Bug 1 - two\n\nBecause.\n"), None);
        // A real difference beside them is one still, on either side.
        assert_eq!(mark(run, "Bug 1 - two\n\nWhy."), Some(Mark::Message));
        assert_eq!(
            mark("Bug 1 - two\n\nBecause.", "Bug 1 - two\n\n\nWhy."),
            Some(Mark::Message)
        );
    }

    #[cfg(feature = "moz-phab")]
    #[test]
    fn a_commit_naming_a_revision_its_patch_does_not_is_marked_so_whatever_else_differs() {
        let bare = "Bug 1 - two\n\nBecause.";
        let with = |d: &str| format!("{bare}\n\n{}", TRAILER.replace("D123", d));
        let named = |theirs: &str, ours: Option<&str>| {
            Some(Mark::Revision {
                theirs: theirs.into(),
                ours: ours.map(String::from),
            })
        };
        assert_eq!(mark(&with("D123"), &with("D123")), None);
        assert_eq!(mark(bare, &format!("{bare}\n")), None);
        // The commit names one, the patch none or another: `!`, whatever
        // else they say.
        assert_eq!(mark(bare, &with("D123")), named("D123", None));
        assert_eq!(mark(&with("D12"), &with("D34")), named("D34", Some("D12")));
        assert_eq!(
            mark("Bug 1 - two\n\nWhy.", &with("D34")),
            named("D34", None)
        );
        let signed = format!("{bare}\n\nReviewed-by: ann");
        assert_eq!(
            mark(&signed, &format!("{signed}\n{TRAILER}")),
            named("D123", None)
        );
        // The patch alone names one: its message differs, `≠`.
        assert_eq!(mark(&with("D123"), bare), Some(Mark::Message));
        // The same line in the middle of the message is not the trailer.
        assert_eq!(
            mark(bare, &format!("Bug 1 - two\n\n{TRAILER}\n\nBecause.")),
            Some(Mark::Message)
        );
        // As `stacked head` lists them.
        let said =
            |ours: &str, theirs: &str| mark_said(2, ours, theirs, &mark(ours, theirs).unwrap());
        assert_eq!(
            said(&with("D12"), &with("D34")),
            "patch 3 names D12 in the stack and D34 in your workspace's commit"
        );
        assert_eq!(
            said(bare, &with("D34")),
            "patch 3 names no revision in the stack and D34 in your workspace's commit"
        );
        assert_eq!(
            said(&with("D12"), bare),
            "patch 3 names D12 in the stack and no revision in your workspace's commit"
        );
        assert_eq!(
            said(&with("D12"), "Bug 1 - other\n\nWhy."),
            "the message of patch 3 differs from its commit's: \"Bug 1 - other\""
        );
    }

    /// HEAD at commit `c`, on the stack with `commits`, `marks` and
    /// `above`.
    fn head(c: &str, commits: &[&str], marks: Vec<(usize, Mark)>, above: &[&str]) -> Head {
        Head {
            dir: PathBuf::new(),
            branch: None,
            commit: c.into(),
            at: At::Stack(OnStack {
                commits: commits.iter().map(|s| s.to_string()).collect(),
                marks: marks
                    .into_iter()
                    .map(|(k, m)| (k, "theirs".into(), m))
                    .collect(),
                above: above.iter().map(|s| s.to_string()).collect(),
                subjects: vec![],
            }),
            refs: vec![],
        }
    }

    fn d34(ours: Option<&str>) -> Mark {
        Mark::Revision {
            theirs: "D34".into(),
            ours: ours.map(String::from),
        }
    }

    #[test]
    fn move_head_replaces_commits_as_stacked_left_them_or_on_the_stack_with_no_mark() {
        // On the stack, no mark: anywhere, the identical commits kept.
        let h = head("b", &["a", "b"], vec![], &[]);
        let m = h.moves(None);
        assert_eq!(
            (m.case.clone(), m.locked, m.to(0), m.edits_here()),
            (Ok(Case::OnStack), 0, true, true)
        );
        assert_eq!((h.keeps(1), h.keeps(2)), (1, 2));
        assert!(h.in_sync(2) && !h.in_sync(3));
        // A commit of its own above: refused, unless stacked left it there.
        let h = head("c", &["a", "b"], vec![], &["c"]);
        let own = format!(
            "HEAD has commits stacked did not make, as 1 commit after patch 2 is not the stack's: {ONLY}"
        );
        assert_eq!(
            (h.moves(None).case, h.moves(Some("b")).case),
            (Err(own.clone()), Err(own))
        );
        assert_eq!(h.moves(Some("c")).case, Ok(Case::AsLeft));
        // A message other than the stack's: the same; as stacked left it,
        // the commit is made again from its patch.
        let h = head(
            "d",
            &["a", "b"],
            vec![(0, Mark::Message), (1, Mark::Message)],
            &["c", "d"],
        );
        assert_eq!(
            h.moves(None).case,
            Err(format!(
                "HEAD has commits stacked did not make, as 2 commits after patch 2 are not the stack's and the commits of patches 1 and 2 have a message other than the stack's: {ONLY}"
            ))
        );
        let h = head("b", &["a", "b"], vec![(1, Mark::Message)], &[]);
        assert_eq!((h.moves(Some("b")).case, h.keeps(2)), (Ok(Case::AsLeft), 1));
        // Elsewhere: as stacked left it alone.
        let elsewhere = Head {
            at: At::Elsewhere,
            ..head("x", &[], vec![], &[])
        };
        assert_eq!(
            elsewhere.moves(None).case,
            Err(format!(
                "HEAD is not on the stack's base, nor where stacked last left it: {ONLY}"
            ))
        );
        assert_eq!(
            (elsewhere.moves(Some("x")).case, elsewhere.keeps(2)),
            (Ok(Case::AsLeft), 0)
        );
    }

    #[test]
    fn move_head_moves_head_from_anywhere_a_branch_or_tag_points_to() {
        let tagged = |h: Head, refs: &[&str]| Head {
            refs: refs.iter().map(|r| r.to_string()).collect(),
            ..h
        };
        // Commits of its own above, another message: kept by the branch
        // HEAD is on, or a tag.
        let h = tagged(
            head("d", &["a", "b"], vec![(0, Mark::Message)], &["c", "d"]),
            &["refs/heads/main"],
        );
        assert_eq!((h.moves(None).case, h.keeps(2)), (Ok(Case::Kept), 0));
        assert_eq!(
            (h.refs_said().as_deref(), h.refs_point().as_deref()),
            (Some("the branch main"), Some("the branch main points"))
        );
        let h = tagged(h, &["refs/heads/a", "refs/tags/v1", "refs/tags/v2"]);
        assert_eq!(
            h.refs_point().as_deref(),
            Some("the branch a and the tags v1 and v2 point")
        );
        // Elsewhere too.
        let elsewhere = tagged(
            Head {
                at: At::Elsewhere,
                ..head("x", &[], vec![], &[])
            },
            &["refs/tags/v1"],
        );
        assert_eq!(elsewhere.moves(None).case, Ok(Case::Kept));
        // As stacked left it, or on the stack with no mark, said so still.
        assert_eq!(
            tagged(head("b", &["a", "b"], vec![], &[]), &["refs/heads/main"])
                .moves(None)
                .case,
            Ok(Case::OnStack)
        );
        assert_eq!(
            tagged(head("c", &["a", "b"], vec![], &["c"]), &["refs/heads/main"])
                .moves(Some("c"))
                .case,
            Ok(Case::AsLeft)
        );
        // A commit marked `!` locks HEAD below it all the same.
        let m = tagged(
            head("c", &["a", "b", "c"], vec![(1, d34(None))], &[]),
            &["refs/tags/v1"],
        )
        .moves(None);
        assert_eq!(
            (m.case.clone(), m.locked, m.to(1), m.to(2), m.edits_here()),
            (Ok(Case::Kept), 2, false, true, false)
        );
        // None: refused, as ever.
        assert_eq!(head("x", &[], vec![], &[]).refs_said(), None);
    }

    #[test]
    fn a_commit_marked_bang_keeps_every_commit_up_to_it_and_head_nowhere_below() {
        // Patch 2's commit names D34, which the patch does not: locked
        // below patch 2, whatever the case.
        let h = head(
            "c",
            &["a", "b", "c"],
            vec![(0, Mark::Message), (1, d34(None)), (2, Mark::Message)],
            &[],
        );
        assert_eq!(h.locked(), 2);
        assert_eq!(
            h.lock_said().as_deref(),
            Some(
                "HEAD is locked below patch 2: the commit of patch 2 names D34, which the patch does not name"
            )
        );
        assert!(h.moves(None).case.is_err());
        // As stacked left it: from patch 2 up, the commits up to it kept as
        // they are, patch 1's other message too; patch 3's made again.
        let m = h.moves(Some("c"));
        assert_eq!((m.case.clone(), m.locked), (Ok(Case::AsLeft), 2));
        assert_eq!(
            (m.to(1), m.to(2), m.to(4), m.edits_here()),
            (false, true, true, false)
        );
        assert_eq!((h.keeps(2), h.keeps(3), h.keeps(4)), (2, 2, 2));
        // The commits after it that are their patches, kept too.
        let h = head("d", &["a", "b", "c", "d"], vec![(1, d34(Some("D12")))], &[]);
        assert_eq!((h.keeps(2), h.keeps(3), h.keeps(4)), (2, 3, 4));
        assert_eq!(
            h.lock_said().as_deref(),
            Some(
                "HEAD is locked below patch 2: the commit of patch 2 names D34, where the patch names D12"
            )
        );
        // The last of two.
        let h = head(
            "c",
            &["a", "b", "c"],
            vec![(0, d34(None)), (2, d34(None))],
            &[],
        );
        assert_eq!(h.locked(), 3);
        let why = h.moves(None).case.unwrap_err();
        assert!(why.contains("the commit of patch 1 names D34, which the patch does not name and the commit of patch 3 names D34"), "{why}");
        // No `!`, nothing locked.
        assert_eq!(
            head("b", &["a", "b"], vec![(1, Mark::Message)], &[]).lock_said(),
            None
        );
    }

    #[cfg(not(feature = "moz-phab"))]
    #[test]
    fn without_moz_phab_the_trailer_is_compared_as_any_line() {
        let with = format!("Bug 1 - two\n\nBecause.\n\n{TRAILER}");
        assert_eq!(mark("Bug 1 - two\n\nBecause.", &with), Some(Mark::Message));
        assert_eq!(
            mark_said(0, "Bug 1 - two\n\nBecause.", &with, &Mark::Message),
            "the message of patch 1 differs from its commit's: \"Bug 1 - two\""
        );
    }

    #[test]
    fn places_are_said_from_one() {
        assert_eq!(patches_said(&[1]), "patch 2");
        assert_eq!(patches_said(&[0, 2]), "patches 1 and 3");
        assert_eq!(patches_said(&[0, 1, 3]), "patches 1, 2 and 4");
        assert_eq!(place("s", 0), "the base of s");
        assert_eq!(place("s", 2), "patch 2 of s");
    }

    #[test]
    fn a_diff_is_compared_without_its_index_lines_nor_the_text_after_a_hunk_s_ranges() {
        let diff = |index: &str, after: &str, line: &str| {
            let text = format!(
                "diff --git a/a.txt b/a.txt\nindex {index} 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@{after}\n a\n{line}\n"
            );
            as_compared(&text.lines().collect::<Vec<_>>())
        };
        assert_eq!(
            diff("1111111..2222222", "", "+b"),
            diff("3333333..4444444", " fn main() {", "+b")
        );
        assert_eq!(
            diff("1111111..2222222", "", "+b"),
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n a\n+b\n"
        );
        // White space is code.
        assert_ne!(
            diff("1111111..2222222", "", "+b"),
            diff("1111111..2222222", "", "+b ")
        );
    }
}
