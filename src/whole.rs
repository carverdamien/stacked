//! The files a patch changes, whole, as the middle shows them after `3`:
//! each file as the patch leaves it, the lines it removes in their place,
//! the lines in no hunk between its hunks' lines. The files are read from
//! the check's own index (`check::versions`: no checkout, the repository
//! only read), once for each patch, as a patch never changes, in a thread of
//! their own: the screen does not wait on them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::check::Sides;
use crate::db::Patch;
use crate::diff::FileDiff;

/// Each file a patch changes, before and after it, by the path it names
/// after.
pub type Files = HashMap<String, Sides>;

/// What reading a patch's files came to: the files, or why they could not
/// be read.
pub type Read = std::result::Result<Arc<Files>, String>;

/// The most lines a file shown whole may have, on either side: a longer
/// one is shown as its hunks, a note saying so.
pub const MOST_LINES: usize = 20_000;

/// The most lines a patch's files shown whole may have together: a file
/// that would take them past it is shown as its hunks, a note saying so.
pub const MOST_IN_PATCH: usize = 50_000;

/// A line of a file shown whole: one in no hunk, by its numbers before and
/// after the patch, and its text, the origin's space not in it; or line
/// `line` of hunk `hunk`, as the hunks show it.
#[derive(Debug, Clone, PartialEq)]
pub enum Line<'a> {
    Outside {
        old_no: usize,
        new_no: usize,
        text: &'a str,
    },
    In {
        hunk: usize,
        line: usize,
    },
}

/// Whether file `fd`'s diff is of a file that is not text: git's word that
/// it differs, or its binary patch.
pub fn binary(fd: &FileDiff) -> bool {
    fd.header
        .iter()
        .any(|l| l.starts_with("Binary files ") || l.starts_with("GIT binary patch"))
}

/// File `fd`'s lines whole, from `sides`, the file before and after the
/// patch: its hunks' lines in their place, and between them the lines in
/// no hunk, as the file after the patch has them (as the file before has
/// them, for a file the patch deletes). None for a file that is not text,
/// and for one that does not fit its hunks, as a side shorter than they
/// say would not.
pub fn lines<'a>(fd: &'a FileDiff, sides: &'a Sides) -> Option<Vec<Line<'a>>> {
    if binary(fd) {
        return None;
    }
    let deleted = fd.header.iter().any(|l| l.starts_with("deleted file mode"));
    // The side the lines in no hunk are read from, and whether it is the
    // new one.
    let (from, new) = match (&sides.new, &sides.old) {
        (Some(n), _) => (n, true),
        (None, Some(o)) if deleted => (o, false),
        _ => return None,
    };
    let mut out = Vec::new();
    // The next line of each side not shown yet, from 1.
    let (mut old_at, mut new_at) = (1usize, 1usize);
    // The lines `old_no` and `new_no` on, `n` of them, in no hunk.
    let gap = |out: &mut Vec<Line<'a>>, old_no: usize, new_no: usize, n: usize| -> Option<()> {
        for k in 0..n {
            let no = if new { new_no + k } else { old_no + k };
            let text = from.get(no.checked_sub(1)?)?;
            out.push(Line::Outside {
                old_no: old_no + k,
                new_no: new_no + k,
                text,
            });
        }
        Some(())
    };
    for (h, hunk) in fd.hunks.iter().enumerate() {
        let first = hunk.lines.first()?;
        // As many lines on each side as its header says: git's `\` line
        // counts on neither. A side with none starts after its line
        // `start` (`@@ -5,0 +6,2 @@` adds two lines after line 5).
        let old_n = hunk
            .lines
            .iter()
            .filter(|l| matches!(l.origin, ' ' | '-'))
            .count();
        let new_n = hunk
            .lines
            .iter()
            .filter(|l| matches!(l.origin, ' ' | '+'))
            .count();
        let old_first = if old_n > 0 {
            first.old_no
        } else {
            first.old_no + 1
        };
        let new_first = if new_n > 0 {
            first.new_no
        } else {
            first.new_no + 1
        };
        // The lines between it and the hunk before: the same on both sides.
        let (old_gap, new_gap) = (
            old_first.checked_sub(old_at)?,
            new_first.checked_sub(new_at)?,
        );
        if old_gap != new_gap {
            return None;
        }
        gap(&mut out, old_at, new_at, new_gap)?;
        out.extend((0..hunk.lines.len()).map(|line| Line::In { hunk: h, line }));
        old_at = old_first + old_n;
        new_at = new_first + new_n;
    }
    // After the last hunk, the rest of the file: as long on the other side,
    // when it is there.
    let rest = (from.len() + 1).checked_sub(if new { new_at } else { old_at })?;
    let other = if new {
        sides
            .old
            .as_ref()
            .map(|o| (o.len() + 1).checked_sub(old_at))
    } else {
        None
    };
    if other.is_some_and(|n| n != Some(rest)) {
        return None;
    }
    gap(&mut out, old_at, new_at, rest)?;
    Some(out)
}

/// How many lines of context a comment on a line in no hunk has on each
/// side, in the hunk of its own the hunks show it in: git's own.
pub const AROUND: usize = 3;

/// A file drawn as its hunks, with the hunks of its comments on lines in
/// no hunk: a hunk's header, which names the patch's hunks it holds (none,
/// for a hunk of comments alone), or one of its lines.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown<'a> {
    Header { text: String, hunks: Vec<usize> },
    Line(Line<'a>),
}

/// File `fd`'s hunks, from `sides`, with a hunk for the lines in no hunk
/// that `on` names, by their numbers as the patch leaves the file: each
/// with at most `AROUND` lines in no hunk above and below it, its header
/// as git writes one, `@@ -OLD,N +NEW,N @@` and the line above that begins
/// with a letter, `_` or `$`, as git's own rule finds it. A hunk of them
/// that meets one of the patch's, or another, joins it as git joins hunks:
/// one header, counted again, that hunk's own text after it when the
/// patch's hunk comes first. The patch's hunks that none meets, as the
/// diff has them. None when no line of `on` is in no hunk, or the file
/// cannot be shown whole (`lines`).
pub fn with_comments<'a>(
    fd: &'a FileDiff,
    sides: &'a Sides,
    on: &[usize],
) -> Option<Vec<Shown<'a>>> {
    let lines = lines(fd, sides)?;
    // Of `on`, the lines in no hunk: one in a hunk is shown there already.
    let on: Vec<usize> = lines
        .iter()
        .filter_map(|l| match l {
            Line::Outside { new_no, .. } if on.contains(new_no) => Some(*new_no),
            _ => None,
        })
        .collect();
    let near = |n: usize| on.iter().any(|&m| m.abs_diff(n) <= AROUND);
    let shown: Vec<bool> = lines
        .iter()
        .map(|l| match l {
            Line::In { .. } => true,
            Line::Outside { new_no, .. } => near(*new_no),
        })
        .collect();
    if !lines
        .iter()
        .zip(&shown)
        .any(|(l, s)| *s && matches!(l, Line::Outside { .. }))
    {
        return None;
    }
    let from = sides.new.as_ref().or(sides.old.as_ref())?;
    // A line's numbers, and whether it counts on each side.
    let numbers = |l: &Line| match l {
        Line::Outside { old_no, new_no, .. } => (*old_no, *new_no, true, true),
        Line::In { hunk, line } => {
            let x = &fd.hunks[*hunk].lines[*line];
            (
                x.old_no,
                x.new_no,
                matches!(x.origin, ' ' | '-'),
                matches!(x.origin, ' ' | '+'),
            )
        }
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !shown[i] {
            i += 1;
            continue;
        }
        let end = (i..lines.len()).find(|&j| !shown[j]).unwrap_or(lines.len());
        let run = &lines[i..end];
        let hunks: Vec<usize> = run
            .iter()
            .filter_map(|l| match l {
                Line::In { hunk, .. } => Some(*hunk),
                _ => None,
            })
            .fold(Vec::new(), |mut v, h| {
                if v.last() != Some(&h) {
                    v.push(h);
                }
                v
            });
        if !run.iter().any(|l| matches!(l, Line::Outside { .. })) {
            // The patch's hunks alone: as the diff has them.
            for l in run {
                if let Line::In { hunk, line: 0 } = l {
                    out.push(Shown::Header {
                        text: fd.hunks[*hunk].header.clone(),
                        hunks: vec![*hunk],
                    });
                }
                out.push(Shown::Line(l.clone()));
            }
            i = end;
            continue;
        }
        let (mut old, mut new) = ((None, 0), (None, 0));
        for l in run {
            let (o, n, on_old, on_new) = numbers(l);
            if on_old {
                old = (old.0.or(Some(o)), old.1 + 1);
            }
            if on_new {
                new = (new.0.or(Some(n)), new.1 + 1);
            }
        }
        let (first_old, first_new, ..) = numbers(&run[0]);
        let side = |(start, n): (Option<usize>, usize), first: usize| match n {
            1 => format!("{}", start.unwrap_or(first)),
            _ => format!("{},{n}", start.unwrap_or(first.saturating_sub(1))),
        };
        let after = match &run[0] {
            // The patch's hunk first: its own text after the `@@`.
            Line::In { hunk, .. } => {
                let h = &fd.hunks[*hunk].header;
                h.get(2..)
                    .and_then(|r| r.find("@@"))
                    .map_or(String::new(), |at| h[2 + at + 2..].to_string())
            }
            Line::Outside { .. } => funcname(
                from,
                if sides.new.is_some() {
                    first_new
                } else {
                    first_old
                },
            ),
        };
        out.push(Shown::Header {
            text: format!(
                "@@ -{} +{} @@{after}",
                side(old, first_old),
                side(new, first_new)
            ),
            hunks,
        });
        out.extend(run.iter().cloned().map(Shown::Line));
        i = end;
    }
    Some(out)
}

/// The hunk a comment on line `n` of file `fd`, in no hunk, is shown in
/// (`with_comments`), as a diff writes it: for the agent's prompt.
pub fn quoted(fd: &FileDiff, sides: &Sides, n: usize) -> Option<String> {
    let mut hunks: Vec<(String, bool)> = Vec::new();
    for s in with_comments(fd, sides, &[n])? {
        match s {
            Shown::Header { text, .. } => hunks.push((text, false)),
            Shown::Line(l) => {
                let (text, here) = match l {
                    Line::Outside { new_no, text, .. } => (format!(" {text}"), new_no == n),
                    Line::In { hunk, line } => (fd.hunks[hunk].lines[line].text.clone(), false),
                };
                let last = hunks.last_mut()?;
                last.0 += &format!("\n{text}");
                last.1 |= here;
            }
        }
    }
    hunks
        .into_iter()
        .find(|(_, here)| *here)
        .map(|(text, _)| text)
}

/// The line of file `fd` in no hunk whose key is `key` (`diff::file_line_key`),
/// from `sides`: its number as the patch leaves the file. None when the
/// file as the patch leaves it has no such line, or when that line is in a
/// hunk.
pub fn outside_line(fd: &FileDiff, sides: &Sides, mode: &str, key: &str) -> Option<usize> {
    let new = sides.new.as_ref()?;
    let n = crate::diff::file_line_keys(mode, &fd.path, new)
        .iter()
        .position(|k| k == key)?
        + 1;
    lines(fd, sides)?
        .iter()
        .any(|l| matches!(l, Line::Outside { new_no, .. } if *new_no == n))
        .then_some(n)
}

/// What git writes after a hunk's `@@` by its own rule, for a hunk whose
/// first line is line `first` of `file`: the closest line above it that
/// begins with a letter, `_` or `$`, a space before it, at most 80
/// characters of it; nothing when there is none.
fn funcname(file: &[String], first: usize) -> String {
    (1..first)
        .rev()
        .filter_map(|n| file.get(n - 1))
        .find(|l| l.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '$'))
        .map_or(String::new(), |l| {
            format!(" {}", l.chars().take(80).collect::<String>().trim_end())
        })
}

/// The files of patches as they are read: a repository, a base, and the
/// patches up to the one whose files they are.
pub type Job = (PathBuf, String, Vec<Patch>);

/// The files the last of `patches` changes, before and after it, read on
/// `base` in `repo` with the patches below applied.
pub fn read(repo: &std::path::Path, base: &str, patches: &[&Patch]) -> Read {
    crate::check::versions(repo, base, patches)
        .map(Arc::new)
        .map_err(|e| e.0)
}

/// The files of the patches shown whole, by key (`reading::key`, as their
/// blocks are kept): those read, kept for as long as the editor runs, and
/// those being read, each in a thread of its own.
#[derive(Default)]
pub struct Reader {
    read: HashMap<String, Read>,
    going: HashMap<String, std::thread::JoinHandle<Read>>,
}

impl Reader {
    /// Whether the files of `key` are read, or being read.
    pub fn known(&self, key: &str) -> bool {
        self.read.contains_key(key) || self.going.contains_key(key)
    }

    /// Whether the files of `key` are being read.
    pub fn going(&self, key: &str) -> bool {
        self.going.get(key).is_some_and(|h| !h.is_finished())
    }

    /// The files of `key`, if read, or why they could not be.
    pub fn peek(&self, key: &str) -> Option<Read> {
        self.read.get(key).cloned()
    }

    /// The files of `key`, if read by now, or why they could not be; else
    /// they are read with what `job` gives, if they are not being read
    /// already, and None meanwhile. With nothing to read them from, `job`
    /// says why.
    pub fn get(
        &mut self,
        key: &str,
        job: impl FnOnce() -> std::result::Result<Job, String>,
    ) -> Option<Read> {
        if let Some(r) = self.read.get(key) {
            return Some(r.clone());
        }
        if let Some(h) = self.going.get(key) {
            if !h.is_finished() {
                return None;
            }
            let r = self
                .going
                .remove(key)
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err("reading them failed".into()));
            self.read.insert(key.into(), r.clone());
            return Some(r);
        }
        match job() {
            Err(why) => {
                self.read.insert(key.into(), Err(why.clone()));
                Some(Err(why))
            }
            Ok((repo, base, patches)) => {
                let h = std::thread::spawn(move || {
                    read(&repo, &base, &patches.iter().collect::<Vec<_>>())
                });
                self.going.insert(key.into(), h);
                None
            }
        }
    }

    /// Waits for every read to end.
    pub fn wait(&mut self) {
        for (key, h) in self.going.drain() {
            self.read.insert(
                key,
                h.join()
                    .unwrap_or_else(|_| Err("reading them failed".into())),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::parse_diff;

    fn lines_of(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    /// What `lines` makes of `diff` and the file before and after it: each
    /// line in no hunk as `=N text`, each of a hunk as the diff writes it.
    fn shown(diff: &str, old: Option<&str>, new: Option<&str>) -> Option<Vec<String>> {
        let fd = &parse_diff(diff, "m")[0];
        let sides = Sides {
            old: old.map(lines_of),
            new: new.map(lines_of),
        };
        let ls = lines(fd, &sides)?;
        Some(
            ls.iter()
                .map(|l| match l {
                    Line::Outside { new_no, text, .. } => format!("={new_no} {text}"),
                    Line::In { hunk, line } => fd.hunks[*hunk].lines[*line].text.clone(),
                })
                .collect(),
        )
    }

    #[test]
    fn a_file_whole_has_its_lines_in_no_hunk_between_its_hunks() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let new = "1\nTWO\n3\n4\n5\n6\n7\n8\nNINE\n10\n";
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n 1\n-2\n+TWO\n 3\n@@ -8,3 +8,3 @@\n 8\n-9\n+NINE\n 10\n";
        assert_eq!(
            shown(diff, Some(old), Some(new)).unwrap(),
            [
                " 1", "-2", "+TWO", " 3", "=4 4", "=5 5", "=6 6", "=7 7", " 8", "-9", "+NINE",
                " 10"
            ]
        );
        // The file's end, after the last hunk; its start, before the first.
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -4,3 +4,3 @@\n 4\n-5\n+FIVE\n 6\n";
        let new = old.replace("5\n", "FIVE\n");
        let got = shown(diff, Some(old), Some(&new)).unwrap();
        assert_eq!(got[..4], ["=1 1", "=2 2", "=3 3", " 4"]);
        assert_eq!(got[6..], [" 6", "=7 7", "=8 8", "=9 9", "=10 10"]);
        assert_eq!(got.len(), 11, "ten lines and the one removed");
    }

    #[test]
    fn a_file_added_or_deleted_is_its_one_hunk_and_one_renamed_whole_is_all_outside() {
        let added = "diff --git a/f b/f\nnew file mode 100644\n--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+a\n+b\n";
        assert_eq!(shown(added, None, Some("a\nb\n")).unwrap(), ["+a", "+b"]);
        let deleted = "diff --git a/f b/f\ndeleted file mode 100644\n--- a/f\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n";
        assert_eq!(shown(deleted, Some("a\nb\n"), None).unwrap(), ["-a", "-b"]);
        // Renamed, and not changed: no hunk, every line outside.
        let renamed = "diff --git a/f b/g\nsimilarity index 100%\nrename from f\nrename to g\n";
        assert_eq!(
            shown(renamed, Some("a\nb\n"), Some("a\nb\n")).unwrap(),
            ["=1 a", "=2 b"]
        );
        // Not text: as its hunks.
        let binary = "diff --git a/f b/f\nindex 1..2 100644\nBinary files a/f and b/f differ\n";
        assert_eq!(shown(binary, None, None), None);
        assert_eq!(
            shown(binary, Some("a\n"), Some("a\n")),
            None,
            "git says it is not text"
        );
    }

    #[test]
    fn a_hunk_with_no_line_on_a_side_and_no_newline_at_the_end_fit_the_file() {
        // `-U0`: two lines added after line 2, none removed; line 4 removed,
        // none added.
        let old = "1\n2\n3\n4\n5\n";
        let new = "1\n2\nx\ny\n3\n5\n";
        let diff =
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,0 +3,2 @@\n+x\n+y\n@@ -4 +5,0 @@\n-4\n";
        assert_eq!(
            shown(diff, Some(old), Some(new)).unwrap(),
            ["=1 1", "=2 2", "+x", "+y", "=5 3", "-4", "=6 5"]
        );
        // git's `\` line, under the last line of each side.
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,2 +2,2 @@\n 2\n-3\n\\ No newline at end of file\n+THREE\n\\ No newline at end of file\n";
        let got = shown(diff, Some("1\n2\n3"), Some("1\n2\nTHREE")).unwrap();
        assert_eq!(
            got,
            [
                "=1 1",
                " 2",
                "-3",
                "\\ No newline at end of file",
                "+THREE",
                "\\ No newline at end of file"
            ]
        );
    }

    /// A file of 40 lines, `l1` to `l40`, its patch changing lines 2 and
    /// 38: two hunks, lines 1 to 5 and 35 to 40.
    fn forty() -> (FileDiff, Sides) {
        let old: Vec<String> = (1..=40).map(|n| format!("l{n}")).collect();
        let mut new = old.clone();
        new[1] = "L2".into();
        new[37] = "L38".into();
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,5 +1,5 @@\n l1\n-l2\n+L2\n l3\n l4\n l5\n\
@@ -35,6 +35,6 @@ l34\n l35\n l36\n l37\n-l38\n+L38\n l39\n l40\n";
        (
            parse_diff(diff, "m").remove(0),
            Sides {
                old: Some(old),
                new: Some(new),
            },
        )
    }

    /// What `with_comments` shows of `forty` with comments on lines `on`:
    /// each header, each line as the diff writes it, a line in no hunk as
    /// ` text`.
    fn with(on: &[usize]) -> Option<Vec<String>> {
        let (fd, sides) = forty();
        let shown = with_comments(&fd, &sides, on)?;
        Some(
            shown
                .iter()
                .map(|s| match s {
                    Shown::Header { text, hunks } => format!("{text} {hunks:?}"),
                    Shown::Line(Line::Outside { text, .. }) => format!(" {text}"),
                    Shown::Line(Line::In { hunk, line }) => {
                        fd.hunks[*hunk].lines[*line].text.clone()
                    }
                })
                .collect(),
        )
    }

    #[test]
    fn a_comment_on_a_line_in_no_hunk_has_a_hunk_of_its_own_three_lines_each_side() {
        let got = with(&[20]).unwrap();
        let at = got.iter().position(|l| l.starts_with("@@ -17")).unwrap();
        // Its header as git writes one, the line above that begins with a
        // letter after it; no `+` and no `-`.
        assert_eq!(
            got[at..at + 8],
            [
                "@@ -17,7 +17,7 @@ l16 []",
                " l17",
                " l18",
                " l19",
                " l20",
                " l21",
                " l22",
                " l23"
            ]
        );
        assert_eq!(
            got[at + 8],
            "@@ -35,6 +35,6 @@ l34 [1]",
            "the patch's own hunks as the diff has them"
        );
        assert_eq!(got[0], "@@ -1,5 +1,5 @@ [0]");
        assert_eq!(got.len(), 7 + 8 + 8);
        // None when no comment is on a line in no hunk.
        assert_eq!(with(&[3]), None, "line 3 is in the first hunk");
        assert_eq!(with(&[]), None);
    }

    #[test]
    fn a_comment_hunk_joins_one_it_meets_and_two_close_comments_share_one() {
        // Line 8: lines 5 to 11, which meets the first hunk (1 to 5): one
        // hunk, counted again, its own text after it.
        let got = with(&[8]).unwrap();
        assert_eq!(got[0], "@@ -1,11 +1,11 @@ [0]");
        assert_eq!(
            got[1..13].iter().filter(|l| l.starts_with('@')).count(),
            0,
            "{got:#?}"
        );
        assert_eq!(got[12], " l11");
        // Lines 20 and 26: 17 to 29, one hunk.
        let got = with(&[20, 26]).unwrap();
        let heads: Vec<&String> = got.iter().filter(|l| l.starts_with("@@")).collect();
        assert_eq!(
            heads,
            [
                "@@ -1,5 +1,5 @@ [0]",
                "@@ -17,13 +17,13 @@ l16 []",
                "@@ -35,6 +35,6 @@ l34 [1]"
            ]
        );
        // Lines 31: 28 to 34, which meets the second hunk from above: its
        // header counted from 28, the text found above it.
        let got = with(&[31]).unwrap();
        let heads: Vec<&String> = got.iter().filter(|l| l.starts_with("@@")).collect();
        assert_eq!(
            heads,
            ["@@ -1,5 +1,5 @@ [0]", "@@ -28,13 +28,13 @@ l27 [1]"]
        );
        // At the file's ends, fewer lines: a file whose only hunk is in its
        // middle, a comment on line 1.
        let (_, sides) = forty();
        let mid = parse_diff("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -35,6 +35,6 @@ l34\n l35\n l36\n l37\n-l38\n+L38\n l39\n l40\n", "m").remove(0);
        let new = {
            let mut n = sides.new.clone().unwrap();
            n[1] = "l2".into();
            n
        };
        let sides = Sides {
            old: sides.old,
            new: Some(new),
        };
        let shown = with_comments(&mid, &sides, &[1]).unwrap();
        assert_eq!(
            shown[0],
            Shown::Header {
                text: "@@ -1,4 +1,4 @@".into(),
                hunks: vec![]
            },
            "nothing above line 1"
        );
    }

    #[test]
    fn the_line_of_a_comment_in_no_hunk_is_found_by_its_key_and_quoted_in_its_hunk() {
        let (fd, sides) = forty();
        let keys = crate::diff::file_line_keys("m", "f", sides.new.as_ref().unwrap());
        assert_eq!(outside_line(&fd, &sides, "m", &keys[19]), Some(20));
        assert_eq!(
            outside_line(&fd, &sides, "m", &keys[2]),
            None,
            "line 3 is in a hunk"
        );
        assert_eq!(outside_line(&fd, &sides, "m", "m\0f\0=\00\0nothing"), None);
        assert_eq!(
            quoted(&fd, &sides, 20).unwrap(),
            "@@ -17,7 +17,7 @@ l16\n l17\n l18\n l19\n l20\n l21\n l22\n l23"
        );
    }

    #[test]
    fn a_file_that_does_not_fit_its_hunks_is_not_shown_whole() {
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -4,3 +4,3 @@\n 4\n-5\n+FIVE\n 6\n";
        // Shorter than the hunk says, or longer on one side than the other.
        assert_eq!(shown(diff, Some("1\n2\n"), Some("1\n2\n")), None);
        assert_eq!(
            shown(
                diff,
                Some("1\n2\n3\n4\n5\n6\n"),
                Some("1\n2\n3\n4\nFIVE\n6\n7\n")
            ),
            None
        );
    }
}
