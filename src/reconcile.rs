//! Reconcile with HEAD: the patches whose commits in your checkout are
//! marked, `≠` or `!` (`head::Mark`), each take their commit's whole
//! message as a new version, in one edit stacked makes, with no agent: the
//! only way a commit's message goes into the stack. And, HEAD holding the
//! whole stack and then commits of its own (`OnStack::above`), those
//! commits taken into it, on top, a new patch each, in the same edit. It is
//! asked from the menu of a patch marked, or of HEAD's row, and joins the
//! queue as an edit
//! of the agent's does (`ask::claim`): at its turn, it is made at once, from
//! the stack the edits before it make, chained on the last of them waiting
//! for your review as edits are (`Job::after`), and it waits for your
//! review in turn. Edits asked after it do not start before it is
//! accepted or rejected: they then go on from the stack that decision
//! leaves. Answers go at once, as ever. The work it chained on accepted,
//! it goes on from the stack that made; rejected, it is dropped, and made
//! again at its next turn. While it waits its turn, you may drop it
//! (`drop_waiting`), as if it was never asked: what waits after it goes on.
//!
//! Its review shows what it takes from your checkout, each new version's
//! message compared with the patch's where their lines wrap aside, and a
//! comment of stacked's says what to run in your checkout should you
//! reject it: the commits reworded to the stack's messages there instead;
//! of the commits it adds, that they stay your checkout's alone. Accepted,
//! the marks are gone, and HEAD is on the stack; rejected, nothing changes
//! in the stack, and the marks stay.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::db::{Db, Error, Result, Run, RunState, Stack, err, now};
use crate::head::{At, OnStack, patches_said};
use crate::held::{Change, Held, Review};
use crate::mbox::Draft;

/// What a reconcile's run is, as `Run::what` says it.
pub const WHAT: &str = "reconcile";

/// What a reconcile takes, as it was asked: from the commits of HEAD of
/// the checkout whose top is `checkout`, each one's message; and the
/// commits HEAD has on top of the whole stack, each as a new patch
/// (`adds`, none in a reconcile a stacked of before asked). Made, the
/// landed work it went on from, guessing it is accepted, while that work
/// waits for your review: its change is made from the stack that work
/// makes, and reviewed after it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Job {
    pub takes: Vec<Take>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adds: Vec<Add>,
    pub checkout: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// The message a patch takes: its change, its place (from 0) as it was
/// asked, the commit of HEAD's whose message it takes and that message,
/// as taken; whether the commit is HEAD itself; and the commit's parent
/// (none in a reconcile a stacked of before asked).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Take {
    pub change: String,
    pub at: usize,
    pub commit: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub head: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub parent: String,
}

/// A commit HEAD has on top of the whole stack, taken as a new patch on
/// top of it: the commit and its parent, and what git gives of it, as an
/// import reads a commit (`import::read_range`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Add {
    pub commit: String,
    pub parent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub message: String,
    pub diff: String,
}

/// What Reconcile with HEAD would take of `on`, HEAD against a stack of
/// `n` patches: the places of the patches marked, and how many commits it
/// takes as new patches on top, those HEAD has after the whole stack.
/// Commits HEAD has after only some of the stack's patches are not taken:
/// they fork from it.
pub fn offered(on: &OnStack, n: usize) -> (Vec<usize>, usize) {
    let marked = on.marks.iter().map(|(k, _, _)| *k).collect();
    let adds = if on.commits.len() == n {
        on.above.len()
    } else {
        0
    };
    (marked, adds)
}

/// What it takes, said: the messages of the patches at `marked`, and
/// `adds` commits as new patches after the `n` of the stack. `the commit
/// messages of patch 1 taken from HEAD`, `HEAD's 2 commits on top of the
/// stack taken as patches 4 and 5`, or both.
pub fn said(marked: &[usize], n: usize, adds: usize) -> String {
    match parts(marked, n, adds) {
        (Some(m), None) => format!("{m} taken from HEAD"),
        (None, Some((c, p))) => format!("{c} taken as {p}"),
        (Some(m), Some((c, p))) => format!("{m}, and {c} as {p}, taken from HEAD"),
        (None, None) => "nothing taken from HEAD".into(),
    }
}

/// As the stack's history says the operation: `take the commit messages
/// of patch 1 from HEAD`, `take HEAD's 2 commits on top of the stack as
/// patches 4 and 5`, or both.
fn op_said(marked: &[usize], n: usize, adds: usize) -> String {
    match parts(marked, n, adds) {
        (Some(m), None) => format!("take {m} from HEAD"),
        (None, Some((c, p))) => format!("take {c} as {p}"),
        (Some(m), Some((c, p))) => format!("take {m}, and {c} as {p}, from HEAD"),
        (None, None) => "take nothing from HEAD".into(),
    }
}

/// The messages taken (`the commit messages of patch 1`), and the commits
/// added with the places they take (`HEAD's 2 commits on top of the
/// stack`, `patches 4 and 5`).
fn parts(marked: &[usize], n: usize, adds: usize) -> (Option<String>, Option<(String, String)>) {
    let messages =
        (!marked.is_empty()).then(|| format!("the commit messages of {}", patches_said(marked)));
    let added = (adds > 0).then(|| {
        let commits = if adds == 1 {
            "commit".to_string()
        } else {
            format!("{adds} commits")
        };
        (
            format!("HEAD's {commits} on top of the stack"),
            patches_said(&(n..n + adds).collect::<Vec<_>>()),
        )
    });
    (messages, added)
}

/// Whether run `r` is a reconcile's.
pub fn is(r: &Run) -> bool {
    r.what == WHAT
}

/// The reconcile of stack `name` under way, if there is one: waiting its
/// turn, or made and waiting for your review. One at a time.
pub fn pending<'a>(db: &'a Db, name: &str) -> Option<&'a Run> {
    db.live_runs()
        .into_iter()
        .find(|r| r.stack == name && is(r))
}

/// Whether the reconcile of stack `name` is made and waits for your
/// review: edits asked meanwhile wait for it.
pub fn reviewing(db: &Db, name: &str) -> bool {
    pending(db, name).is_some_and(|r| r.state != RunState::Started)
}

/// The reconciles waiting their turn, the first asked first: each its run,
/// and its stack.
pub fn waiting(db: &Db) -> Vec<(String, String)> {
    db.live_runs()
        .into_iter()
        .filter(|r| is(r) && r.state == RunState::Started)
        .map(|r| (r.id.clone(), r.stack.clone()))
        .collect()
}

/// What `pending` says of a reconcile under way, `r`: why another is not
/// asked now.
fn under_way(r: &Run) -> String {
    match r.state {
        RunState::Started => "Reconcile with HEAD waits its turn already: one at a time".into(),
        _ => "Reconcile with HEAD waits for your review already: review it first".into(),
    }
}

/// Why Reconcile with HEAD is not asked of stack `name` now, if it is not:
/// it cannot change, or one is under way.
pub fn not_now(db: &Db, name: &str) -> Option<String> {
    if let Err(e) = db.writable(name) {
        return Some(e.0);
    }
    pending(db, name).map(under_way)
}

/// Reconcile with HEAD asked of stack `name`, HEAD of the checkout at
/// `here`: each patch whose commit is marked to take its commit's message,
/// and the commits HEAD has on top of the whole stack to be taken as new
/// patches, read from the checkout now. Queued as an edit is (`ask::launch`
/// makes it at its turn). Not of a stack that cannot change, nor while one
/// is under way, nor with nothing to take. The run.
pub fn ask(db_path: &Path, name: &str, here: &Path) -> Result<String> {
    let db = Db::load(db_path)?;
    let s = db.stack(name)?.clone();
    let Some(h) = crate::head::find(&db, name, here)? else {
        return err(format!(
            "{} is not a checkout of {name}'s repository",
            here.display()
        ));
    };
    let At::Stack(on) = &h.at else {
        return err(nothing(None, s.patches.len()));
    };
    let (marked, n_adds) = offered(on, s.patches.len());
    if marked.is_empty() && n_adds == 0 {
        return err(nothing(Some(on), s.patches.len()));
    }
    // The parent of the bottom commit: the stack's base.
    let base = crate::ops::base_of(&s)
        .and_then(|(_, b)| crate::git::rev_parse(&h.dir, &b))
        .unwrap_or_default();
    let takes: Vec<Take> = on
        .marks
        .iter()
        .filter_map(|(k, message, _)| {
            Some(Take {
                change: db.patch(s.patches.get(*k)?).change.clone(),
                at: *k,
                commit: on.commits[*k].clone(),
                message: message.clone(),
                head: on.commits[*k] == h.commit,
                parent: match *k {
                    0 => base.clone(),
                    k => on.commits[k - 1].clone(),
                },
            })
        })
        .collect();
    let adds = match n_adds {
        0 => vec![],
        _ => read_adds(&h.dir, on.commits.last().unwrap_or(&base), &on.above)?,
    };
    let request = said(&marked, s.patches.len(), adds.len());
    let checkout = h.dir.to_string_lossy().into_owned();
    Db::edit(db_path, |db| {
        if let Some(why) = not_now(db, name) {
            return err(why);
        }
        let id = crate::db::unique();
        db.add_run(Run {
            id: id.clone(),
            what: WHAT.into(),
            stack: name.into(),
            state: RunState::Started,
            request,
            reconcile: Some(Box::new(Job {
                takes,
                adds,
                checkout,
                after: None,
            })),
            ..Default::default()
        })?;
        Ok(id)
    })
}

/// The commits `above`, bottom first, on `top`, in the checkout at `dir`,
/// read as an import reads them: each a patch to add. Refused should one
/// of them be a merge, which git gives no patch of.
fn read_adds(dir: &Path, top: &str, above: &[String]) -> Result<Vec<Add>> {
    let Some(last) = above.last() else {
        return Ok(vec![]);
    };
    let read = crate::import::read_range(dir, &format!("{top}..{last}"), false, false)?;
    let mut parent = top.to_string();
    let mut out = Vec::new();
    for c in above {
        let Some(d) = read
            .drafts
            .iter()
            .find(|d| d.commit.as_deref() == Some(c.as_str()))
        else {
            return err(format!(
                "HEAD's commit {} is a merge: stacked cannot take it into the stack as a patch",
                &c[..12.min(c.len())]
            ));
        };
        out.push(Add {
            commit: c.clone(),
            parent: std::mem::replace(&mut parent, c.clone()),
            author: d.author.clone(),
            date: d.date.clone(),
            message: d.message.clone(),
            diff: d.diff.clone(),
        });
    }
    Ok(out)
}

/// Why there is nothing to reconcile, HEAD `on` a stack of `n` patches:
/// no commit marked, and no commit of HEAD's own on top of the whole
/// stack, those it has forking from it, if it has some.
pub fn nothing(on: Option<&OnStack>, n: usize) -> String {
    match on {
        Some(on) if !on.above.is_empty() && on.commits.len() < n => {
            let after = match on.commits.len() {
                0 => "at its base".to_string(),
                k => format!("after patch {k}"),
            };
            format!(
                "no commit of HEAD's is marked, and HEAD's own commits fork from the stack {after}: only commits on top of the whole stack are taken"
            )
        }
        Some(_) => NOTHING.into(),
        None => "HEAD is not on the stack: the stack's base is not below it".into(),
    }
}

/// Why there is nothing to reconcile, HEAD on the stack with nothing of
/// its own.
pub const NOTHING: &str = "no commit of HEAD's is marked, and HEAD has no commit on top of the stack: each commit has its patch's message";

/// What a reconcile you dropped before its turn came to: nothing.
pub const DROPPED: &str =
    "you dropped the reconcile with HEAD before its turn: nothing was taken from HEAD";

/// Reconcile `id`, waiting its turn, dropped from the queue as if it was
/// never asked: it ends as failed, `DROPPED` its summary, nothing taken from
/// HEAD and nothing changed in the stack. One made meanwhile, waiting for
/// your review, or over, stays as it is. The run as it is then, and whether
/// it was dropped. What waited behind it is started by the caller
/// (`ask::launch`).
pub fn drop_waiting(db_path: &Path, id: &str) -> Result<(Run, bool)> {
    Db::edit(db_path, |db| {
        let r = db
            .run(id)
            .cloned()
            .ok_or_else(|| Error(format!("no run {id}")))?;
        if !is(&r) {
            return err(format!("run {id} is not a reconcile with HEAD"));
        }
        if r.state != RunState::Started {
            return Ok((r, false));
        }
        let r = Run {
            state: RunState::Failed,
            summary: DROPPED.into(),
            ..r
        };
        db.add_run(r.clone())?;
        Ok((r, true))
    })
}

/// Under the lock, from `ask::claim`: reconcile `id`'s turn come, made at
/// once, from the stack the work `after` makes, if it is chained on that
/// work, else from the stack as it is. Each patch it takes a message for
/// that is there, its message another, a new version; then it waits for
/// your review. With none, it lands with nothing to review, as said.
/// Whether it added patches: what its operations need is then worked out
/// by the caller, the lock given back (`held::work_out`).
pub(crate) fn make(db: &mut Db, id: &str, after: Option<String>) -> Result<bool> {
    let r = db
        .run(id)
        .cloned()
        .ok_or_else(|| Error(format!("no run {id}")))?;
    let job = r
        .reconcile
        .clone()
        .ok_or_else(|| Error(format!("run {id} is not a reconcile")))?;
    let Some((rev, now_s)) = db.head(&r.stack).map(|(rev, s)| (rev, s.clone())) else {
        let summary = format!("the stack {} is gone: nothing was taken", r.stack);
        return db
            .add_run(Run {
                state: RunState::Failed,
                summary,
                ..r
            })
            .map(|_| false);
    };
    // The work it goes on from gone meanwhile: from the stack as it is.
    let (from, after) = match after.and_then(|a| Some((crate::ask::work_stack(db, &a).ok()?, a))) {
        Some((s, a)) => (s, Some(a)),
        None => (now_s, None),
    };
    let mut patches = from.patches.clone();
    let (mut done, mut places) = (Vec::new(), Vec::new());
    for t in &job.takes {
        let Some(k) = patches.iter().position(|p| db.patch(p).change == t.change) else {
            continue;
        };
        let old = db.patch(&patches[k]).clone();
        if crate::head::same_message(&old.message, &t.message) {
            continue;
        }
        let new = db.add_patch(crate::ops::revise(
            &old,
            Draft {
                message: t.message.clone(),
                ..Draft::from(&old)
            },
        ))?;
        // The commit is the new version: its diff the patch's, its message
        // the one taken. Recorded so, HEAD has it as the patch once the
        // change is accepted.
        db.add_commit(&new, &t.parent, &t.commit)?;
        done.push(format!("edit {} as {}", &old.id[..8], &new[..8]));
        patches[k] = new;
        places.push(k);
    }
    places.sort_unstable();
    // HEAD's commits on top of the whole stack, each a new patch on top, the
    // commit recorded as it, as the messages taken are.
    let n = patches.len();
    for a in &job.adds {
        let draft = Draft {
            commit: None,
            author: a.author.clone(),
            date: a.date.clone(),
            message: a.message.clone(),
            diff: a.diff.clone(),
        };
        let new = db.add_patch(crate::ops::new_patch(draft))?;
        db.add_commit(&new, &a.parent, &a.commit)?;
        done.push(format!("add {}", &new[..8]));
        patches.push(new);
    }
    if places.is_empty() && job.adds.is_empty() {
        let summary =
            "nothing to take from HEAD: each patch has its commit's message already".to_string();
        return db
            .add_run(Run {
                state: RunState::Done,
                summary,
                ..r
            })
            .map(|_| false);
    }
    let what = said(&places, n, job.adds.len());
    let of = patches_said(
        &places
            .iter()
            .copied()
            .chain(n..n + job.adds.len())
            .collect::<Vec<_>>(),
    );
    // What each operation needs: one that takes a message alone, its diff
    // as it was, needs none, told with no check (`Ops::needs`), here under
    // the lock as the change is made. A patch added is checked, which reads
    // the repository: worked out once the lock is given back
    // (`held::work_out`, from `ask::launch`), none stored meanwhile.
    let next = Stack {
        patches: patches.clone(),
        ..from.clone()
    };
    let adds = !job.adds.is_empty();
    let needs = (!adds).then(|| crate::operations::of(db, &from, &next).needs(db));
    let held = Held {
        at: now(),
        stack: Some(Change {
            patches,
            base: from.base.clone(),
            op: format!(
                "{}: {}",
                op_said(&places, n, job.adds.len()),
                done.join("; ")
            ),
            of: of.clone(),
            from: after.is_none().then_some(rev),
        }),
        needs,
        ..Default::default()
    };
    db.add_run(Run {
        state: RunState::Done,
        summary: format!("{what}, to review"),
        held: Some(held),
        reconcile: Some(Box::new(Job { after, ..*job })),
        ..r
    })
    .map(|_| adds)
}

/// The reconciles waiting for your review that go on from landed work
/// `id`, guessing it is accepted.
pub(crate) fn going_on_from<'a>(db: &'a Db, id: &str) -> Vec<&'a Run> {
    db.live_runs()
        .into_iter()
        .filter(|r| is(r) && crate::held::waiting(db, r) && after(r) == Some(id))
        .collect()
}

/// The landed work reconcile `r` goes on from, if it is chained on some.
pub(crate) fn after(r: &Run) -> Option<&str> {
    r.reconcile.as_ref()?.after.as_deref()
}

/// Landed work `id` accepted, its change now the stack at `rev`: the
/// reconciles that went on from it go on from that stack.
pub(crate) fn followed(db: &mut Db, id: &str, rev: usize) -> Result<()> {
    for r in going_on_from(db, id)
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let (Some(mut h), Some(mut job)) = (r.held.clone(), r.reconcile.clone()) else {
            continue;
        };
        if let Some(c) = h.stack.as_mut() {
            c.from = Some(rev);
        }
        job.after = None;
        db.add_run(Run {
            held: Some(h),
            reconcile: Some(job),
            ..r
        })?;
    }
    Ok(())
}

/// Landed work `id` rejected, sent back or edited by hand (`why`): the
/// reconciles that went on from it dropped, each asked again, to be made
/// at its next turn from the stack that leaves. How many.
pub(crate) fn dropped(db: &mut Db, id: &str, why: &str) -> Result<usize> {
    let runs: Vec<Run> = going_on_from(db, id).into_iter().cloned().collect();
    for r in &runs {
        let v = db.review(&r.id).cloned().unwrap_or_default();
        db.set_review(&r.id, Review { closed: true, ..v })?;
        db.add_run(Run {
            summary: format!("dropped: the work it went on from was {why}; asked again"),
            ..r.clone()
        })?;
        let job = r.reconcile.as_deref().map(|j| Job {
            after: None,
            ..j.clone()
        });
        db.add_run(Run {
            id: crate::db::unique(),
            what: WHAT.into(),
            stack: r.stack.clone(),
            state: RunState::Started,
            request: r.request.clone(),
            reconcile: job.map(Box::new),
            ..Default::default()
        })?;
    }
    Ok(runs.len())
}

/// What stacked's comment in the review of reconcile `job` says: should
/// you reject it, what to run in your checkout to give its commits the
/// stack's messages instead, a line for each, from the top down, each a
/// command and what to do then; and, of the commits it adds, that they stay
/// your checkout's alone.
pub fn comment(job: &Job) -> Vec<String> {
    let mut out = Vec::new();
    if !job.takes.is_empty() {
        out.push(
            "If you reject this, the stack keeps its messages and the marks stay. To give your checkout the stack's messages instead, reword these commits there, from the top down, each to its patch's message as the stack has it: the diff shows it."
                .to_string(),
        );
    }
    let mut takes: Vec<&Take> = job.takes.iter().collect();
    takes.sort_by_key(|t| std::cmp::Reverse(t.at));
    for t in takes {
        let short = &t.commit[..12.min(t.commit.len())];
        out.push(match t.head {
            true => format!("Patch {}, commit {short}, HEAD itself: `git commit --amend`, then write the stack's message of patch {}.", t.at + 1, t.at + 1),
            false => format!(
                "Patch {}, commit {short}: `git rebase -i {short}^`, mark the commit `reword`, then write the stack's message of patch {}.",
                t.at + 1,
                t.at + 1
            ),
        });
    }
    if !job.takes.is_empty() {
        out.push(format!(
            "Run them in {}. Once the messages are the same, the marks are gone.",
            job.checkout
        ));
    }
    if !job.adds.is_empty() {
        let (commits, they, stay, are, them) = match job.adds.len() {
            1 => ("commit".to_string(), "it", "stays", "is", "it"),
            n => (format!("{n} commits"), "they", "stay", "are", "them"),
        };
        out.push(format!(
            "If you reject this, the stack does not take HEAD's {commits} on top of it: {they} {stay} in your checkout alone, as {they} {are}, and Move HEAD does not move HEAD away from {them} while no branch or tag points to HEAD. There is nothing to run."
        ));
    }
    out
}

/// What the review calls stacked's comment on reconcile `job`: what to run
/// should you reject it, when it takes messages; else what rejecting it
/// leaves.
pub fn comment_title(job: &Job) -> &'static str {
    match job.takes.is_empty() {
        true => "what rejecting it leaves",
        false => "what to run if you reject it",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_takes_is_said_messages_commits_or_both() {
        assert_eq!(
            said(&[0], 3, 0),
            "the commit messages of patch 1 taken from HEAD"
        );
        assert_eq!(
            said(&[], 3, 2),
            "HEAD's 2 commits on top of the stack taken as patches 4 and 5"
        );
        assert_eq!(
            said(&[], 3, 1),
            "HEAD's commit on top of the stack taken as patch 4"
        );
        assert_eq!(
            said(&[0, 2], 3, 1),
            "the commit messages of patches 1 and 3, and HEAD's commit on top of the stack as patch 4, taken from HEAD"
        );
        assert_eq!(
            op_said(&[], 3, 1),
            "take HEAD's commit on top of the stack as patch 4"
        );
    }

    #[test]
    fn only_commits_on_top_of_the_whole_stack_are_offered() {
        let on = |commits: usize, above: usize| OnStack {
            commits: (0..commits).map(|k| format!("c{k}")).collect(),
            above: (0..above).map(|k| format!("a{k}")).collect(),
            ..Default::default()
        };
        assert_eq!(offered(&on(3, 2), 3), (vec![], 2));
        assert_eq!(offered(&on(2, 2), 3), (vec![], 0), "forked after patch 2");
        assert_eq!(
            nothing(Some(&on(0, 1)), 3),
            "no commit of HEAD's is marked, and HEAD's own commits fork from the stack at its base: only commits on top of the whole stack are taken"
        );
        assert_eq!(nothing(Some(&on(3, 0)), 3), NOTHING);
    }

    #[test]
    fn its_comment_on_commits_added_says_they_stay_the_checkout_s() {
        let job = Job {
            adds: vec![Add::default(), Add::default()],
            ..Default::default()
        };
        assert_eq!(
            comment(&job),
            [
                "If you reject this, the stack does not take HEAD's 2 commits on top of it: they stay in your checkout alone, as they are, and Move HEAD does not move HEAD away from them while no branch or tag points to HEAD. There is nothing to run."
            ]
        );
        assert_eq!(comment_title(&job), "what rejecting it leaves");
    }

    #[test]
    fn its_comment_says_what_to_run_from_the_top_down_the_top_commit_amended() {
        let take = |at: usize, commit: &str, head: bool| Take {
            change: format!("c{at}"),
            at,
            commit: commit.into(),
            message: "m".into(),
            head,
            parent: String::new(),
        };
        let job = Job {
            takes: vec![
                take(0, "1a2b3c4d5e6f7a8b", false),
                take(2, "9f8e7d6c5b4a3f2e", true),
            ],
            checkout: "/src".into(),
            ..Default::default()
        };
        assert_eq!(
            comment(&job)[1..],
            [
                "Patch 3, commit 9f8e7d6c5b4a, HEAD itself: `git commit --amend`, then write the stack's message of patch 3.",
                "Patch 1, commit 1a2b3c4d5e6f: `git rebase -i 1a2b3c4d5e6f^`, mark the commit `reword`, then write the stack's message of patch 1.",
                "Run them in /src. Once the messages are the same, the marks are gone.",
            ]
        );
    }
}
