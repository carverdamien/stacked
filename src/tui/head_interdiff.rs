//! HEAD's interdiff, which the middle shows while the patches pane's
//! cursor is on HEAD's line: the stack diff from the stack to HEAD, HEAD's
//! commits since the stack's base read as a stack (`head::as_stack`),
//! drawn as History… draws a stack diff (`interdiffs::stack_stops`), in the
//! view `1` sets, each file of a change whole with `3`. Worked out away
//! from the screen with HEAD's check (`HeadDiff`), and drawn from what it
//! stored, nothing read meanwhile. Its lines are rows of the middle
//! (`rows::commit_rows`), each with the key of the line of the stack diff
//! it shows, on HEAD's commit (`diff::commit_line_key`): Enter writes a
//! comment there as on a line of a patch, the comments under their lines,
//! and one on its header is on HEAD's commit as a whole.

use super::change::{Changed, Near, On};
use super::*;
use crate::rows::{Drawn, commit_rows};

/// The two stacks HEAD's interdiff compares, as it names them.
pub(super) const NAMES: (&str, &str) = ("the stack", "HEAD");

/// HEAD `h` as a comment on its commit as a whole says where it is:
/// `HEAD on main at 810f54d6c5b4`.
pub(super) fn head_said(h: &crate::head::Head) -> String {
    format!("HEAD {}", h.git_said())
}

impl App {
    /// The stack diff to HEAD worked out with HEAD's check, while it is of
    /// HEAD's commit as last looked at and of the stack as it is: or why
    /// HEAD's commits could not be read. None while it is being worked out.
    fn head_read(&self) -> Option<&std::result::Result<super::HeadStack, String>> {
        let seen = self.head.as_ref().filter(|h| h.name == self.stack)?;
        let rev = self.db.head(&self.stack).map(|(r, _)| r);
        let d = seen.diff.as_ref().filter(|d| {
            d.rev == rev && Some(d.commit.as_str()) == seen.head.as_ref().map(|h| h.commit.as_str())
        })?;
        Some(&d.read)
    }

    /// What the middle's rows of HEAD's interdiff are built from, beyond
    /// what every row is (`rebuild`): the view of its interdiffs, each file
    /// of a change whole or not, its lines, the changes read, and the stack
    /// diff itself. Empty while the middle shows no HEAD.
    pub(super) fn head_drawn_key(&self) -> String {
        if self.head_shown().is_none() {
            return String::new();
        }
        let read = self
            .head
            .as_ref()
            .and_then(|h| h.diff.as_ref())
            .map_or(0, |d| Arc::as_ptr(d) as usize);
        format!(
            "{:?}\0{}\0{:?}\0{}\0{read}\0{:?}",
            self.inter_in(self.mid_w),
            self.change_whole,
            self.inter_lines,
            self.changes.ended(),
            self.head_read().map(|r| r.is_ok())
        )
    }

    /// The middle's rows on HEAD's line, `width` wide, with `notes`, the
    /// stack's comments on HEAD's commit, under their lines: its header, a
    /// comment on it being on HEAD's commit as a whole; then the stack diff
    /// from the stack to HEAD as History… draws one, in the view of the
    /// interdiffs the middle is wide enough for; or, HEAD on another base,
    /// that it is, naming both commits; or that its commits are being read,
    /// or could not be.
    pub(super) fn head_rows(&self, width: usize, notes: &[&Note], deco: &Deco) -> Vec<Row> {
        let Some(h) = self.head_here() else {
            return vec![];
        };
        let said = |text: &str| -> Vec<Drawn> {
            wrap(text, width.saturating_sub(1).max(20))
                .into_iter()
                .map(|l| Drawn {
                    parts: vec![(format!(" {l}"), color::meta())],
                    ..Default::default()
                })
                .collect()
        };
        let lines = match (&h.at, self.head_read()) {
            (crate::head::At::Elsewhere, _) => {
                let base = self
                    .current()
                    .and_then(|s| s.base.clone())
                    .unwrap_or_default();
                said(&format!(
                    "HEAD is on another base than the stack. HEAD is at commit {}, and the stack's base, commit {}, is not below it, so there is no stack diff from the stack to HEAD to draw. A comment on this line is on HEAD's commit as a whole.",
                    &h.commit[..12.min(h.commit.len())],
                    &base[..12.min(base.len())]
                ))
            }
            (_, None) => said("HEAD's commits are being read."),
            (_, Some(Err(why))) => said(&format!("HEAD's commits could not be read: {why}.")),
            (_, Some(Ok(read))) => self.head_lines(&h.commit, read, width),
        };
        let said = head_said(h);
        let head = format!(" {said}: the stack diff from the stack to HEAD");
        commit_rows(
            (&head, &crate::diff::commit_key(&h.commit), &said),
            &lines,
            notes,
            width,
            deco,
        )
    }

    /// The lines of stack diff `diff` from the stack to HEAD, read as `a`,
    /// HEAD's commit `sha`, its lines' keys `keys`, as History… draws a stack
    /// diff, `width` wide: each stop of the cursor
    /// (`interdiffs::stack_stops`) folded to the pane, keyed by the line of
    /// the stack diff it shows on HEAD's commit;
    /// and, past the commits of HEAD's own read, how many more it has.
    fn head_lines(
        &self,
        sha: &str,
        (a, diff, keys): &super::HeadStack,
        width: usize,
    ) -> Vec<Drawn> {
        let v = self.inter_in(self.mid_w);
        self.inter_w.set(self.mid_w);
        let changes = self.head_changes(a, diff, v);
        let key = |k: usize| crate::diff::commit_line_key(sha, &keys[k].1);
        let mut out = Vec::new();
        for stop in interdiffs::stack_stops(
            diff,
            v,
            NAMES,
            width,
            &changes,
            (self.change_whole, self.only_changed()),
        ) {
            let last = stop.shows.last().copied();
            let shows: Vec<String> = stop.shows.iter().map(|&k| key(k)).collect();
            for (j, parts) in stop
                .lines
                .iter()
                .flat_map(|p| fold_parts(p, width, 6))
                .enumerate()
            {
                out.push(Drawn {
                    parts,
                    cont: j > 0,
                    key: last.map(key),
                    file: last.map_or(String::new(), |k| keys[k].0.clone()),
                    preview: last.map_or(String::new(), |k| keys[k].2.clone()),
                    shows: shows.clone(),
                });
            }
        }
        if a.left_out > 0 {
            let n = a.left_out;
            out.push(Drawn {
                parts: vec![(
                    format!(
                        " … and {n} more commit{} of HEAD's own, past the first {} read here.",
                        plural(n),
                        crate::head::READ
                    ),
                    color::dim(),
                )],
                ..Default::default()
            });
        }
        out
    }

    /// Of stack diff `diff` from the stack to HEAD read as `a`, drawn in
    /// view `v`, the change of each patch whose commit's code differs, as
    /// the screens of interdiffs read one (`patches_changes`): the patch on
    /// the stack's base under the patches below it, the commit on its own
    /// parent. Nothing read on the screen's thread: the bases are those
    /// HEAD's check read.
    fn head_changes(
        &self,
        a: &crate::head::AsStack,
        diff: &[Diffed],
        v: InterLayout,
    ) -> HashMap<usize, (Changed, Near)> {
        let Some(s) = self.current() else {
            return HashMap::new();
        };
        let Some(repo) = self.db.repo_str() else {
            return HashMap::new();
        };
        let patches: Vec<&Patch> = s.patches.iter().map(|id| self.db.patch(id)).collect();
        let heads: Vec<&Patch> = a.patches.iter().collect();
        let old_on = |i: usize| {
            Ok(On {
                repo: repo.clone(),
                base: a.base.clone(),
                below: s.patches[..i].to_vec(),
                id: s.patches[i].clone(),
                raw: None,
            })
        };
        let new_on = |i: usize| {
            Ok(On {
                repo: repo.clone(),
                base: a.parents[i].clone(),
                below: vec![],
                id: a.patches[i].id.clone(),
                raw: Some(a.patches[i].diff.clone()),
            })
        };
        self.patches_changes(
            diff,
            (&patches, &heads),
            (&old_on, &new_on),
            [NAMES.0, NAMES.1],
            v,
        )
    }
}
