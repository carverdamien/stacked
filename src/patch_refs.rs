//! The patches a comment names by their place in the stack: `@p2`, patch 2
//! of the stack, from the bottom, as its name is on it now; `@p2@s120`, a
//! patch that has left the stack, patch 2 of the stack as it was before
//! @120 of its history took it out; and `@p2@wRUN`, a patch the stack never
//! held, patch 2 of the stack the agent's work of run RUN makes, as a reply
//! asked on that work names it while the work is not in the stack. Enter
//! on a line naming one goes to the patch; for one that left, to @120 in
//! the stack's history; for one of work, to that work, as it was.
//!
//! The numbers stay true as the stack changes: a save that moves a stack's
//! name to another stack (an edit, an undo, a redo, a stack picked from the
//! tree) writes again each comment of that stack that names a patch, its
//! numbers those of the patches in the stack it is on now, found by their
//! change (`Db`'s renumbering). A patch gone from it is named as one that
//! left, by its number then and the record that took it out; back in the
//! stack, as an undo brings it or accepted work makes it, it is named by
//! its number again. The comments that name a patch are kept in the
//! checkpoint, so that a save reads no other comment.

use std::ops::Range;

/// Where a patch named that is not in the stack is: of the stack before a
/// record of its history, by that record's rev; or of the stack the work of
/// a run makes, by the run's id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Left {
    At(usize),
    Work(String),
}

/// A patch named in a text: where, in bytes, its number, and, for one not
/// in the stack, where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub at: Range<usize>,
    pub n: usize,
    pub left: Option<Left>,
}

impl Mention {
    /// As it is written: `@p2`, `@p2@s120`, `@p2@wRUN`.
    pub fn said(n: usize, left: Option<&Left>) -> String {
        match left {
            Some(Left::At(rev)) => format!("@p{n}@s{rev}"),
            Some(Left::Work(run)) => format!("@p{n}@w{run}"),
            None => format!("@p{n}"),
        }
    }
}

/// Whether `c` is of a word: a mention is not one inside it.
fn wordy(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// The number `s` starts with, from 1, and how long it is written: none
/// when it does not start with one, or a word runs on after it.
fn number(s: &str) -> Option<(usize, usize)> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    let n: usize = s[..digits].parse().ok()?;
    (n > 0 && !wordy(s[digits..].chars().next())).then_some((n, digits))
}

/// The id of a run `s` starts with, as ids are written (letters, digits,
/// `-` and `_`, not ending with `-`), and how long it is.
fn run_id(s: &str) -> Option<&str> {
    let len = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
        .unwrap_or(s.len());
    let id = s[..len].trim_end_matches('-');
    (!id.is_empty()).then_some(id)
}

/// The patches `text` names: `@p2`, `@p2@s120`, `@p2@wRUN`. Not `@param`,
/// nor `@p0`, nor an address's `x@p2`.
pub fn mentions(text: &str) -> Vec<Mention> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(k) = text[from..].find("@p") {
        let at = from + k;
        from = at + 2;
        if wordy(text[..at].chars().next_back()) {
            continue;
        }
        let Some((n, len)) = number(&text[at + 2..]) else {
            continue;
        };
        let mut end = at + 2 + len;
        let mut left = None;
        // `@p2@sx`: the patch alone, its `@s` part not a rev.
        if let Some(rest) = text[end..].strip_prefix("@s")
            && let Some((rev, len)) = number(rest)
        {
            left = Some(Left::At(rev));
            end += 2 + len;
        } else if let Some(run) = text[end..].strip_prefix("@w").and_then(run_id) {
            left = Some(Left::Work(run.to_string()));
            end += 2 + run.len();
        }
        out.push(Mention {
            at: at..end,
            n,
            left,
        });
        from = end;
    }
    out
}

/// `text`, each patch it names written as `f` gives it, or as it was where
/// `f` gives none.
pub fn rewrite(text: &str, mut f: impl FnMut(&Mention) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for m in mentions(text) {
        if let Some(new) = f(&m) {
            out.push_str(&text[at..m.at.start]);
            out.push_str(&new);
            at = m.at.end;
        }
    }
    out.push_str(&text[at..]);
    out
}

/// What a mention says once the stack its name is on goes from holding the
/// changes `was`, bottom first, to holding those of `now`, by the record at
/// `rev`: a patch still there named by its place now, one gone named as
/// left at `rev`; one not in the stack before (`m.left`), whose change
/// `gone` gives, named by its place again once there. None when it stays
/// as it is.
pub fn renumbered(
    m: &Mention,
    was: &[String],
    now: &[String],
    rev: usize,
    gone: impl FnOnce(&Left, usize) -> Option<String>,
) -> Option<String> {
    let place = |c: &str| now.iter().position(|x| x == c).map(|k| k + 1);
    let new = match &m.left {
        None => {
            let change = was.get(m.n - 1)?;
            match place(change) {
                Some(k) => Mention::said(k, None),
                None => Mention::said(m.n, Some(&Left::At(rev))),
            }
        }
        Some(left) => Mention::said(place(&gone(left, m.n)?)?, None),
    };
    (new != Mention::said(m.n, m.left.as_ref())).then_some(new)
}

/// What a mention the agent wrote reading the stack of the work of run
/// `run`, whose changes are `work`, bottom first, says in the stack as it
/// holds the changes `now`: a patch of the work there named by its place
/// in it, one only the work has as of the work (`@p2@wRUN`). None when it
/// stays as it is: one already not of the stack, or past the work's.
pub fn of_work(m: &Mention, work: &[String], now: &[String], run: &str) -> Option<String> {
    if m.left.is_some() {
        return None;
    }
    let change = work.get(m.n - 1)?;
    let new = match now.iter().position(|x| x == change) {
        Some(k) => Mention::said(k + 1, None),
        None => Mention::said(m.n, Some(&Left::Work(run.to_string()))),
    };
    (new != Mention::said(m.n, None)).then_some(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Vec<(&str, usize, Option<Left>)> {
        mentions(text)
            .into_iter()
            .map(|m| (&text[m.at], m.n, m.left))
            .collect()
    }

    #[test]
    fn mentions_name_a_patch_in_the_stack_one_that_left_it_or_one_of_work() {
        assert_eq!(
            said("see @p2, and @p10."),
            vec![("@p2", 2, None), ("@p10", 10, None)]
        );
        assert_eq!(
            said("(@p3@s120)"),
            vec![("@p3@s120", 3, Some(Left::At(120)))]
        );
        assert_eq!(
            said("@p3@wrun-landed-, @p1@wkmnop."),
            vec![
                ("@p3@wrun-landed", 3, Some(Left::Work("run-landed".into()))),
                ("@p1@wkmnop", 1, Some(Left::Work("kmnop".into())))
            ]
        );
        // A word, or none of them.
        assert_eq!(said("@param @p0 x@p2 @p2x @p"), vec![]);
        // The `@s` part not a rev, the `@w` part no run: the patch alone.
        assert_eq!(
            said("@p2@sx @p2@s0 @p2@w."),
            vec![("@p2", 2, None), ("@p2", 2, None), ("@p2", 2, None)]
        );
        // The `@r` of a reference is another mention.
        assert_eq!(said("@r1 @p1"), vec![("@p1", 1, None)]);
    }

    #[test]
    fn renumbered_follows_each_patch_by_its_change() {
        let s = |v: &[&str]| v.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        let (was, now) = (s(&["a", "b", "c"]), s(&["x", "a", "c"]));
        let text = "@p1 @p2 @p3 @p9";
        // b left, at @40; a and c moved up; the 9th is no patch: as it was.
        let out = rewrite(text, |m| renumbered(m, &was, &now, 40, |_, _| None));
        assert_eq!(out, "@p2 @p2@s40 @p3 @p9");
        // Undone: b back, as it was.
        let gone = |left: &Left, n: usize| (*left == Left::At(40)).then(|| was[n - 1].clone());
        assert_eq!(
            rewrite(&out, |m| renumbered(m, &now, &was, 41, gone)),
            "@p1 @p2 @p3 @p9"
        );
    }

    #[test]
    fn of_work_names_a_patch_only_the_work_has_as_of_the_work() {
        let s = |v: &[&str]| v.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        // The work added w under a, and dropped b.
        let (work, now) = (s(&["w", "a", "c"]), s(&["a", "b", "c"]));
        let out = rewrite("@p1 @p2 @p3 @p9 @p1@s4", |m| of_work(m, &work, &now, "r1"));
        assert_eq!(out, "@p1@wr1 @p1 @p3 @p9 @p1@s4");
        // The work accepted: w is there, by its place.
        let gone =
            |left: &Left, n: usize| (*left == Left::Work("r1".into())).then(|| work[n - 1].clone());
        assert_eq!(
            rewrite(&out, |m| renumbered(m, &now, &work, 9, gone)),
            "@p1 @p2 @p3 @p9 @p1@s4"
        );
    }
}
