//! A new database from an old one, the start of its history left out: what
//! there was before a rev is the new file's start, as if it had always been
//! so, and every record from that rev on follows, its revs made the new
//! file's. The old file is only read; the new one is written whole, read
//! back, and checked to hold every stack as the old one does.
//!
//! The start holds each stack as it was (and any earlier state a later
//! record names: the parent of a later edit, where an undo goes, where an
//! ask started), the patches they need, the comments as they stood, the
//! read marks standing, each stack's filter, where stacked last left HEAD
//! of each checkout, the commits of your checkout recorded as the patches
//! it holds, what stands of each revision read from Phabricator,
//! each repository read from it, when a submit changed a revision since
//! it was last read, the worktrees kept for you (the cache of git's locks
//! of them), and the runs still going (with what their agent had written)
//! or whose worktree is kept. Runs that had landed, earlier states no one
//! names, earlier versions of comments: that is the history left out.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use crate::db::{
    Db, Error, Head, Mark, Note, Record, Result, Run, RunState, Stack, VERSION, err, now,
};

/// What a trim made.
#[derive(Debug, Clone, PartialEq)]
pub struct Trimmed {
    /// The first rev of the old file's history kept.
    pub from: usize,
    /// How many records the new file has, and the old had.
    pub records: usize,
    pub was: usize,
    pub stacks: Vec<String>,
    /// The lines of the old file kept that could not be read, left out.
    pub broken: usize,
}

impl Trimmed {
    pub fn said(&self, dst: &Path) -> String {
        let mut said = format!(
            "wrote {}: {} records, of {}; the history from @{} on, before it its start; stacks {}",
            dst.display(),
            self.records,
            self.was,
            self.from,
            if self.stacks.is_empty() {
                "none".to_string()
            } else {
                self.stacks.join(", ")
            }
        );
        if self.broken > 0 {
            said += &format!("; {} lines that could not be read left out", self.broken);
        }
        said
    }
}

/// The new file's records, as they are made: what each old rev is now.
struct New {
    records: Vec<Record>,
    revs: HashMap<usize, usize>,
    patches: HashSet<String>,
}

impl New {
    /// Adds `rec`, the old file's `old` if it was one of its: its new rev.
    fn push(&mut self, rec: Record, old: Option<usize>) -> usize {
        self.records.push(rec);
        let rev = self.records.len();
        if let Some(o) = old {
            self.revs.insert(o, rev);
        }
        rev
    }

    fn rev(&self, old: usize) -> Option<usize> {
        self.revs.get(&old).copied()
    }

    /// Adds the patches `ids` of `db` the new file does not have yet.
    fn patches(&mut self, db: &Db, ids: &[String]) {
        for id in ids {
            if self.patches.insert(id.clone()) {
                self.records.push(Record::Patch(db.patch(id).clone()));
            }
        }
    }
}

/// The revs a record names.
fn named(rec: &Record) -> Vec<usize> {
    match rec {
        Record::Stack(s) => s.parent.into_iter().collect(),
        Record::Head(h) => h.rev.into_iter().collect(),
        Record::Run(r) => {
            let mut out: Vec<usize> = r.rev.into_iter().collect();
            if let Some(from) = r
                .ask
                .as_ref()
                .and_then(|a| a.get("from"))
                .and_then(|f| f.as_u64())
            {
                out.push(from as usize);
            }
            // A try push: the stack it pushes.
            #[cfg(feature = "try-push")]
            out.extend(r.push.as_ref().map(|p| p.rev));
            // A lint job: the stack it lints, once it runs.
            out.extend(r.lint.as_ref().and_then(|j| j.rev));
            out
        }
        Record::Read(m) => m.undo.into_iter().collect(),
        _ => vec![],
    }
}

/// The patches a run's ask names: the one it changes, the commits it made.
fn run_patches(r: &Run) -> Vec<String> {
    // Those of its change waiting for review.
    let mut out: Vec<String> = r
        .held
        .iter()
        .flat_map(|h| h.stack.iter())
        .flat_map(|c| c.patches.clone())
        .collect();
    let Some(a) = &r.ask else { return out };
    if let Some(id) = a
        .get("patch")
        .and_then(|p| p.get(0))
        .and_then(|p| p.as_str())
    {
        out.push(id.to_string());
    }
    for c in a
        .get("commits")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
    {
        if let Some(id) = c.get(1).and_then(|p| p.as_str()) {
            out.push(id.to_string());
        }
    }
    out
}

/// `r` with its revs the new file's.
fn run_now(r: &Run, new: &New) -> Run {
    let mut r = r.clone();
    r.rev = r.rev.and_then(|old| new.rev(old));
    if let Some(serde_json::Value::Object(a)) = &mut r.ask
        && let Some(from) = a.get("from").and_then(|f| f.as_u64())
        && let Some(to) = new.rev(from as usize)
    {
        a.insert("from".into(), to.into());
    }
    #[cfg(feature = "try-push")]
    if let Some(p) = &mut r.push
        && let Some(to) = new.rev(p.rev)
    {
        p.rev = to;
    }
    if let Some(j) = &mut r.lint
        && let Some(to) = j.rev.and_then(|old| new.rev(old))
    {
        j.rev = Some(to);
    }
    r
}

/// Writes at `dst` (which must not be there) the database at `src` with its
/// history before rev `from` left out, `from` the end (the last rev and
/// one) to keep only what is there now.
pub fn trim(src: &Path, dst: &Path, from: Option<usize>) -> Result<Trimmed> {
    if dst.exists() {
        return err(format!(
            "{} is there already: a trim writes a new file",
            dst.display()
        ));
    }
    // Read under its lock, shared, as every read of a database: its last
    // record whole.
    if let Err(e) = std::fs::metadata(src) {
        return err(format!("{}: {e}", src.display()));
    }
    let bytes = Db::bytes(src)?;
    let all = Db::from_bytes(src, &bytes)?;
    let len = all.end_rev();
    let from = from.unwrap_or(len + 1);
    if from < 1 || from > len + 1 {
        return err(format!(
            "@{from} is not a rev of {} (its last is @{len})",
            src.display()
        ));
    }
    // The state just before `from`: the file read up to the end of the
    // record before it (checkpoints' lines take no rev).
    let cut = all
        .end_of(from - 1)
        .map_or(0, |end| (end as usize).min(bytes.len()));
    let before = Db::from_bytes(src, &bytes[..cut])?;
    let later = &all.records()[from - 1..];

    // The runs kept: going at the cut, or with records after it.
    let mut kept_runs: BTreeSet<String> = later
        .iter()
        .filter_map(|r| match r {
            Record::Run(r) => Some(r.id.clone()),
            Record::Event { run, .. } => Some(run.clone()),
            _ => None,
        })
        .collect();
    for r in before.runs() {
        if r.state == RunState::Started || crate::held::waiting(&before, r) {
            kept_runs.insert(r.id.clone());
        }
    }
    // And those whose worktree is kept for you: their comments stay locked.
    for (_, run) in before.git_worktree_locked_cache() {
        kept_runs.insert(run.to_string());
    }
    // The earlier states something kept names: later records, kept runs.
    let mut wanted: BTreeSet<usize> = later.iter().flat_map(named).filter(|&r| r < from).collect();
    for id in &kept_runs {
        if let Some(r) = before.run(id) {
            wanted.extend(
                named(&Record::Run(r.clone()))
                    .into_iter()
                    .filter(|&r| r < from),
            );
        }
    }
    let heads: BTreeMap<String, Option<usize>> = before
        .names()
        .into_iter()
        .map(|n| (n.to_string(), before.head(n).map(|(r, _)| r)))
        .collect();
    let mut nodes: BTreeSet<usize> = heads.values().flatten().copied().collect();
    nodes.extend(
        wanted
            .iter()
            .filter(|&&r| matches!(before.rev(r), Some(Record::Stack(_)))),
    );

    let mut new = New {
        records: vec![Record::Stacked { version: VERSION }],
        revs: HashMap::new(),
        patches: HashSet::new(),
    };
    // The stacks, in the order they were made, a parent that is kept kept
    // as one; then each name moved where it was.
    let mut last_of: HashMap<String, usize> = HashMap::new();
    for &old in &nodes {
        let Ok(s) = before.node(old) else { continue };
        new.patches(&before, &s.patches);
        let parent = s.parent.and_then(|p| new.rev(p));
        let op = if heads.get(&s.name) == Some(&Some(old)) {
            format!("{} (the start of a trimmed history)", s.op)
        } else {
            s.op.clone()
        };
        new.push(
            Record::Stack(Stack {
                parent,
                op,
                ..s.clone()
            }),
            Some(old),
        );
        last_of.insert(s.name.clone(), old);
    }
    for (name, head) in &heads {
        let Some(&last) = last_of.get(name) else {
            continue;
        };
        if *head != Some(last) {
            new.push(
                Record::Head(Head {
                    name: name.clone(),
                    rev: head.and_then(|h| new.rev(h)),
                    op: "the start of a trimmed history".into(),
                    time: now(),
                }),
                None,
            );
        }
    }
    // The comments as they stood, on what is kept.
    let mut changes: HashSet<String> = heads.keys().map(|n| crate::db::stack_change(n)).collect();
    for id in &new.patches {
        changes.insert(before.patch(id).change.clone());
    }
    for r in later {
        match r {
            Record::Patch(p) => {
                changes.insert(p.change.clone());
            }
            Record::Stack(s) => {
                changes.insert(crate::db::stack_change(&s.name));
            }
            _ => {}
        }
    }
    let mut notes: Vec<&Note> = changes.iter().flat_map(|c| before.notes(c)).collect();
    notes.sort_by_key(|n| {
        before
            .note_history(&n.change, &n.id)
            .last()
            .map_or(0, |(r, _)| *r)
    });
    for n in notes {
        new.push(Record::Comment(n.clone()), None);
        // Collapsed, it stays so.
        if before.collapsed(&n.change, &n.id) {
            new.push(
                Record::Collapse {
                    change: n.change.clone(),
                    id: n.id.clone(),
                    collapsed: true,
                },
                None,
            );
        }
    }
    // Each stack's filter and choices; the read marks standing.
    for name in heads.keys() {
        if let Some(show) = before.view(name) {
            new.push(
                Record::View {
                    stack: name.clone(),
                    show: show.to_string(),
                },
                None,
            );
        }
        for (of, pick) in before.choices(name) {
            new.push(
                Record::Choice {
                    stack: name.clone(),
                    of: of.to_string(),
                    pick: pick.to_string(),
                },
                None,
            );
        }
        // Where stacked last left HEAD of each checkout.
        for (checkout, commit) in before.moved_all(name) {
            new.push(
                Record::Moved {
                    stack: name.clone(),
                    checkout: checkout.to_string(),
                    commit: commit.to_string(),
                },
                None,
            );
        }
    }
    let mut marked: Vec<(usize, &Mark)> = changes.iter().flat_map(|c| before.marks(c)).collect();
    marked.sort_by_key(|(r, _)| *r);
    for (old, m) in marked {
        new.push(Record::Read(m.clone()), Some(old));
    }
    // What stands of each revision read from Phabricator, its state and its
    // comments each read when they were, the raw diff its state names, and
    // when a fetch last read it.
    let mut fetched: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for link in before.stored_revisions() {
        for r in before.revision_records(link) {
            new.push(Record::Revision(r), None);
        }
        if let Some((s, _)) = before.revision_state(link)
            && let Some(raw) = before.raw_diff(link, s.diff)
        {
            new.push(
                Record::RawDiff {
                    link: link.to_string(),
                    diff: s.diff,
                    raw: raw.to_string(),
                },
                None,
            );
        }
        if let Some(time) = before.fetched(link) {
            fetched.entry(time).or_default().push(link.to_string());
        }
    }
    for (time, links) in fetched {
        new.push(Record::Fetched { links, time }, None);
    }
    // Each repository a submit read from Phabricator, as it was read.
    for r in before.repositories() {
        new.push(Record::Repository(r.clone()), None);
    }
    // Each revision a submit changed since a read last stored it, and when:
    // after every read, so that what is stored of it stays read before that
    // submit. A submit a read came after says nothing more, and is left out.
    for (link, time) in before.submitted_all_unread() {
        new.push(
            Record::Submitted {
                link: link.to_string(),
                time,
            },
            None,
        );
    }
    // Each worktree kept for you, as it stands.
    for (worktree, run) in before.git_worktree_locked_cache() {
        new.push(
            Record::GitWorktreeLockedCache {
                worktree: worktree.to_string(),
                run: run.to_string(),
                locked: true,
            },
            None,
        );
    }
    // The runs kept, as they stood, and what their agent had written.
    for id in &kept_runs {
        let Some(r) = before.run(id) else { continue };
        new.patches(&before, &run_patches(r));
        new.push(Record::Run(run_now(r, &new)), None);
        // Its review as saved, what it holds waiting.
        if let Some(review) = before.review(id) {
            new.push(
                Record::Review {
                    run: id.clone(),
                    review: review.clone(),
                },
                None,
            );
        }
        for e in before.events(id) {
            new.push(
                Record::Event {
                    run: id.clone(),
                    event: e.clone(),
                },
                None,
            );
        }
    }
    // The commits of your checkout recorded as patches, of the patches the
    // new file holds: those of its start, and those the history kept names.
    let mut held: HashSet<&str> = new.patches.iter().map(String::as_str).collect();
    let mut named_later: Vec<String> = Vec::new();
    for rec in later {
        match rec {
            Record::Patch(p) => named_later.push(p.id.clone()),
            Record::Stack(s) => named_later.extend(s.patches.iter().cloned()),
            Record::Run(r) => named_later.extend(run_patches(r)),
            _ => {}
        }
    }
    held.extend(named_later.iter().map(String::as_str));
    let carried: Vec<Record> = before
        .commit_records()
        .iter()
        .filter(|c| held.contains(c.patch.as_str()))
        .map(|c| Record::Commit {
            patch: c.patch.clone(),
            parent: c.parent.clone(),
            commit: c.commit.clone(),
        })
        .collect();
    for rec in carried {
        new.push(rec, None);
    }
    // Then the history kept, its revs the new file's.
    let mut broken = 0;
    for (k, rec) in later.iter().enumerate() {
        let old = from + k;
        let rec =
            match rec {
                Record::Stacked { .. } => continue,
                Record::Broken => {
                    broken += 1;
                    continue;
                }
                Record::Patch(p) => {
                    if !new.patches.insert(p.id.clone()) {
                        continue;
                    }
                    Record::Patch(p.clone())
                }
                Record::Stack(s) => {
                    new.patches(&all, &s.patches);
                    Record::Stack(Stack {
                        parent: s.parent.and_then(|p| new.rev(p)),
                        ..s.clone()
                    })
                }
                Record::Head(h) => Record::Head(Head {
                    rev: match h.rev {
                        Some(r) => Some(new.rev(r).ok_or_else(|| {
                            Error(format!("@{old} names @{r}, which is not kept"))
                        })?),
                        None => None,
                    },
                    ..h.clone()
                }),
                Record::Run(r) => {
                    new.patches(&all, &run_patches(r));
                    Record::Run(run_now(r, &new))
                }
                Record::Read(m) => match m.undo {
                    Some(u) => match new.rev(u) {
                        Some(to) => Record::Read(Mark {
                            undo: Some(to),
                            ..m.clone()
                        }),
                        // A mark left out is taken back already.
                        None => continue,
                    },
                    None => Record::Read(m.clone()),
                },
                Record::Event { run, .. } if !kept_runs.contains(run) => continue,
                other => other.clone(),
            };
        new.push(rec, Some(old));
    }

    // Written whole, then read back: every stack as it was, or no file.
    let mut text = String::new();
    for (i, r) in new.records.iter().enumerate() {
        match r {
            // The header: of the fixed length.
            Record::Stacked { .. } if i == 0 => text.push_str(&crate::db::header_line()),
            r => text.push_str(&serde_json::to_string(r).map_err(|e| Error(e.to_string()))?),
        }
        text.push('\n');
    }
    let mut f = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(|e| Error(format!("{}: {e}", dst.display())))?;
    f.write_all(text.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e| Error(format!("{}: {e}", dst.display())))?;
    let check = || -> Result<Vec<String>> {
        let made = Db::load(dst)?;
        if let Some(w) = made.warnings.first() {
            return err(format!("it does not read back: {w}"));
        }
        let mut names = Vec::new();
        for s in all.stacks() {
            let ok = made
                .stack(&s.name)
                .is_ok_and(|m| m.patches == s.patches && m.base == s.base);
            if !ok {
                return err(format!("{} is not as it was", s.name));
            }
            names.push(s.name.clone());
        }
        if made.stacks().len() != names.len() {
            return err("it has stacks the old file does not");
        }
        Ok(names)
    };
    match check() {
        Ok(stacks) => Ok(Trimmed {
            from,
            records: new.records.len(),
            was: len,
            stacks,
            broken,
        }),
        Err(e) => {
            let _ = std::fs::remove_file(dst);
            err(format!(
                "trimming {} failed: {}; nothing written",
                src.display(),
                e.0
            ))
        }
    }
}
