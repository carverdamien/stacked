//! What the middle pane draws, flattened into rows: a patch (its message,
//! then each file's hunks, or each file whole, the comments under the lines
//! they are on), or the stack (its patches, then the stack's own comments);
//! the side-by-side pairing of a patch's rows; and where a row is, to find
//! it again in the rows built otherwise. After self-review's.

use std::collections::{HashMap, HashSet};

use crate::db::{Note, Patch};
use crate::diff::parse_diff;
use crate::thread::{Role, all_turns, thread_turns};
use crate::view::{MSG_PATH, message_keys, mode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    File,
    Hunk,
    Ctx,
    Add,
    Del,
    #[default]
    Meta,
    Msg,
    Comment,
    /// A quiet line of a comment: one of claude's stream, under the turns
    /// of the comment it is working on; where the comment stands, when its
    /// first line has no room for it; the comment, collapsed.
    Stream,
    Blank,
}

impl Kind {
    /// A line a comment can be on: a line of the message or of the diff,
    /// or a file's name, for the file as a whole (a file's row with a key:
    /// the message's has none).
    pub fn commentable(self) -> bool {
        matches!(
            self,
            Kind::Add | Kind::Del | Kind::Ctx | Kind::Msg | Kind::File
        )
    }
}

/// Who wrote the comment a row is part of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum By {
    You,
    Agent,
    Reviewer,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub kind: Kind,
    pub text: String,
    /// The line's key, on a line a comment can be on.
    pub key: Option<String>,
    /// The comment's id, on its rows.
    pub note: Option<String>,
    /// Who wrote it: its comment's opener on its head, the turn's author on
    /// a turn's rows.
    pub by: Option<By>,
    /// The first row of a comment.
    pub head: bool,
    /// The row naming who said a turn of a comment's thread, over what they
    /// said.
    pub who: bool,
    /// A line of the agent's stream, under the turns of the comment it is
    /// working on, over its references.
    pub stream: bool,
    /// The turn of its comment's thread a row shows, of all its turns
    /// (those deleted too), from 0.
    pub turn: Option<usize>,
    pub path: Option<String>,
    /// The line's text, kept with a comment on it.
    pub preview: Option<String>,
    /// The hunk a hunk's header and lines are of: its id.
    pub hunk: Option<String>,
    /// The line of the patch's message it is, from 0.
    pub msg_at: Option<usize>,
    /// The line of the patch's diff it is, from 0.
    pub diff_at: Option<usize>,
    /// The line of the file, as the patch leaves it, it is (or where a line
    /// removed was), from 1.
    pub new_no: Option<usize>,
    /// A changed line marked read, in the reading mode: drawn dim.
    pub read: bool,
    /// A changed line or a line of the message that is blank, which needs
    /// no reading unless the settings say white space does: a line of the
    /// diff when it is white space alone, a line of the message as
    /// `progress::blank_lines` says.
    pub blank: bool,
    /// A changed line that needs no reading, in the reading mode: a blank
    /// one, as the settings have it. Drawn dim, and counted in nothing.
    pub free: bool,
    /// A line of a turn of a comment, as markdown reads it: what it says
    /// after the bar's indent, piece by piece, each with what it is.
    pub pieces: crate::markdown::Line,
    /// The line of a turn's text a row of a comment draws, as it is
    /// written, when it is prose, not a line of a code block: every piece
    /// of a line folded has it; a comment collapsed, the first line it
    /// says. Its menu opens its links.
    pub prose: Option<String>,
    /// A reference a turn of the comment attached, under the comment:
    /// Enter previews its lines.
    pub reference: Option<crate::refs::Ref>,
    /// A comment a reference points at, under the comment pointing:
    /// Enter goes to it.
    pub points: Option<(String, String)>,
    /// A web link a reference points at, whole, under the comment: Enter
    /// shows it, and Enter again opens it in the browser.
    pub link: Option<String>,
    /// Work sent back, by its run, a reference points at, under the
    /// comment: Enter opens it, as it was sent back, to read.
    pub work: Option<crate::refs::Work>,
    /// The numbers of the comment's references its text names on this
    /// line: Enter goes to the one, or picks among them.
    pub names: Vec<usize>,
    /// The patches its text names on this line (`patch_refs`), each by its
    /// number and, for one that left the stack, the record that took it
    /// out: Enter goes to the one, or picks among them and the references.
    pub patches: Vec<PatchNamed>,
    /// A piece of a line too wide for the pane, after its first: the same
    /// line, folded, which counts once.
    pub cont: bool,
    /// A line removed or added, the line paired with it almost the same:
    /// what changed in it, as ranges of its characters (`changed_words`).
    pub words: Spans,
    /// A line of a message removed or added, compared with the other
    /// version's word by word, where their lines wrap aside
    /// (`messages::compare`): `words` what only this version has, the rest
    /// drawn as any text, its sign in its line's colour. And whether a break that only this version has follows it,
    /// marked on its last piece.
    pub compared: bool,
    pub broken: bool,
    /// A line of a file that is in no hunk: of the file shown whole, or of
    /// the hunk of a comment on such a line, with the hunks shown. No read
    /// mark goes on it; a comment does, on its key (`diff::file_line_key`),
    /// once its file is read. Drawn dim, as self-review draws the lines it
    /// adds around a hunk.
    pub outside: bool,
    /// A context line of a hunk, its key as a line in no hunk would have it
    /// (`diff::file_line_key`), once its file is read: a comment written on
    /// the line while it was in no hunk shows under it, as one on its own
    /// key does.
    pub also: Option<String>,
    /// A row of the Phabricator line over a patch's message, with the
    /// `moz-phab` feature: the line, which says what Phabricator has of the
    /// patch, or a piece of it folded. Drawn only: no comment goes on it,
    /// nor a read mark; Space there shows what differs, on a screen of its
    /// own.
    pub phab: bool,
    /// A line drawn as it is given, each part in its own style, `text`
    /// what it reads: a line of the stack diff from the stack to HEAD, as
    /// the screens of interdiffs draw it (`commit_rows`).
    pub drawn: Option<Vec<(String, ratatui::style::Style)>>,
}

impl Row {
    /// Whether it is a line under a comment for one of its references.
    pub fn is_reference(&self) -> bool {
        self.reference.is_some() || self.points.is_some() || self.link.is_some()
    }
}

/// What begins each piece of a line of code folded, after the first, in
/// place of the line's `+`, `-` or space.
pub const FOLDED: char = '↪';

/// A diff line, `text`, its `+`, `-` or space first, in pieces of at most
/// `w` characters: each after the first is `↪` and what comes next. As it
/// is when it fits, or the pane is too narrow to fold it.
fn fold_code(text: &str, w: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= w || w < 10 {
        return vec![text.to_string()];
    }
    let mut out = vec![chars[..w].iter().collect::<String>()];
    let mut at = w;
    while at < chars.len() {
        let end = (at + w - 1).min(chars.len());
        out.push(format!(
            "{FOLDED}{}",
            chars[at..end].iter().collect::<String>()
        ));
        at = end;
    }
    out
}

/// What changed in a line: ranges of its characters, from where each
/// starts to where it ends.
pub type Spans = Vec<(usize, usize)>;

/// A line's words, for telling what changed in it: each run of letters,
/// digits and `_`, each run of white space, and each other character.
fn tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut was = None;
    for (i, c) in s.char_indices() {
        let kind = if c.is_alphanumeric() || c == '_' {
            1
        } else if c.is_whitespace() {
            2
        } else {
            0
        };
        if i > start && (kind == 0 || was != Some(kind)) {
            out.push(&s[start..i]);
            start = i;
        }
        was = Some(kind);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// What changed between line `old` and line `new`, as ranges of the
/// characters of each, when the two are almost the same: at least half of
/// what they say the same. Else, or the same altogether, none.
fn word_diff(old: &str, new: &str) -> Option<(Spans, Spans)> {
    let (a, b) = (tokens(old), tokens(new));
    let ops = similar::capture_diff_slices(similar::Algorithm::Myers, &a, &b);
    let width = |t: &[&str]| t.iter().map(|s| s.chars().count()).sum::<usize>();
    let same: usize = ops
        .iter()
        .filter(|o| o.tag() == similar::DiffTag::Equal)
        .map(|o| width(&a[o.old_range()]))
        .sum();
    let all = width(&a) + width(&b);
    if 4 * same < all || 2 * same == all {
        return None;
    }
    // Where each word starts, in characters, and where the last ends.
    let starts = |t: &[&str]| -> Vec<usize> {
        let mut at = vec![0];
        for s in t {
            at.push(at[at.len() - 1] + s.chars().count());
        }
        at
    };
    let (sa, sb) = (starts(&a), starts(&b));
    let (mut was, mut is) = (Vec::new(), Vec::new());
    for o in ops.iter().filter(|o| o.tag() != similar::DiffTag::Equal) {
        let (r, s) = (o.old_range(), o.new_range());
        if !r.is_empty() {
            was.push((sa[r.start], sa[r.end]));
        }
        if !s.is_empty() {
            is.push((sb[s.start], sb[s.end]));
        }
    }
    Some((was, is))
}

/// What changed in each of a hunk's `lines`: each line it removes paired
/// with a line it adds in its place, as the view of two sides pairs them,
/// the removed lines of a run with the added ones after them in turn; for
/// each pair almost the same, the ranges of the characters that changed in
/// each (`word_diff`), its sign first. Else none.
pub fn changed_words(lines: &[crate::diff::Line]) -> Vec<Spans> {
    word_spans(&lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>())
}

/// What changed in each of `lines`, lines of a diff as it is written, each
/// its sign first (an interdiff's, its outer sign): as `changed_words` says,
/// a line's `---` or `+++` header no line removed or added, but the end of
/// a run.
pub fn word_spans(lines: &[&str]) -> Vec<Spans> {
    let sign = |l: &str| match l.chars().next() {
        Some('-') if !l.starts_with("---") => '-',
        Some('+') if !l.starts_with("+++") => '+',
        _ => ' ',
    };
    let mut out = vec![Vec::new(); lines.len()];
    let mut i = 0;
    while i < lines.len() {
        if sign(lines[i]) != '-' {
            i += 1;
            continue;
        }
        let removed = lines[i..].iter().take_while(|l| sign(l) == '-').count();
        let added = lines[i + removed..]
            .iter()
            .take_while(|l| sign(l) == '+')
            .count();
        for k in 0..removed.min(added) {
            let (d, a) = (i + k, i + removed + k);
            if let Some((was, is)) = word_diff(&lines[d][1..], &lines[a][1..]) {
                let signed = |r: Spans| r.into_iter().map(|(s, e)| (s + 1, e + 1)).collect();
                out[d] = signed(was);
                out[a] = signed(is);
            }
        }
        i += removed + added;
    }
    out
}

/// How far in the lines after the first of a line of a message, `text`,
/// folded, start: under its text, its indent kept; a bullet's (`- `, `* `,
/// `+ `, `1. `, `2) `) under what follows the bullet.
pub fn hang(text: &str) -> usize {
    let indent = text.chars().take_while(|c| *c == ' ').count();
    let rest = &text[indent..];
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let mark = match rest[digits..].chars().next() {
        Some('-' | '*' | '+') if digits == 0 => 1,
        Some('.' | ')') if digits > 0 => digits + 1,
        _ => 0,
    };
    indent
        + if mark > 0 && rest[mark..].starts_with(' ') {
            mark + 1
        } else {
            0
        }
}

/// A line of a patch's message, `text`, folded into lines of at most `w`
/// characters, between words: its indent kept, and each line after the
/// first under its text, a bullet's under what follows the bullet (`hang`);
/// a word longer than a line broken where the line ends. As it is when it
/// fits, or the pane is too narrow to fold it.
fn fold_prose(text: &str, w: usize) -> Vec<String> {
    let indent: String = text.chars().take_while(|c| *c == ' ').collect();
    let rest = &text[indent.len()..];
    let hang = hang(text);
    if text.chars().count() <= w || w < hang + 10 {
        return vec![text.to_string()];
    }
    let (first, under) = (w - indent.chars().count(), w - hang);
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    let room = |out: &Vec<String>| if out.is_empty() { first } else { under };
    for word in rest.split_whitespace() {
        let mut word = word.to_string();
        loop {
            let (len, wl) = (line.chars().count(), word.chars().count());
            if (if line.is_empty() { wl } else { len + 1 + wl }) <= room(&out) {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(&word);
                break;
            }
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
                continue;
            }
            // Longer than a line on its own: broken where the line ends.
            let r = room(&out);
            out.push(word.chars().take(r).collect());
            word = word.chars().skip(r).collect();
            if word.is_empty() {
                break;
            }
        }
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    let pad = " ".repeat(hang);
    out.into_iter()
        .enumerate()
        .map(|(k, l)| {
            if k == 0 {
                format!("{indent}{l}")
            } else {
                format!("{pad}{l}")
            }
        })
        .collect()
}

/// A patch a comment names (`patch_refs`): its number, and, for one not in
/// the stack, where it is.
pub type PatchNamed = (usize, Option<crate::patch_refs::Left>);

/// A mention on a piece of a line: where, whether it holds, and the
/// references or the patch it names.
type Spot<'a> = (
    std::ops::Range<usize>,
    bool,
    Option<&'a crate::refs::Names>,
    Option<PatchNamed>,
);

/// `pieces`, a line of a comment's text, its mentions marked as what the
/// comment has (`nums`, its references' numbers) or not, and the patches
/// it names as the stack has them (`held`, how many it holds, none when
/// not known) or not; and the numbers of those references it names that
/// are there, and the patches it names that are.
fn marked(
    pieces: crate::markdown::Line,
    nums: &[usize],
    held: Option<usize>,
) -> (crate::markdown::Line, Vec<usize>, Vec<PatchNamed>) {
    use crate::markdown::Mark;
    let (mut out, mut names, mut named) = (Vec::new(), Vec::new(), Vec::new());
    for (s, m) in pieces {
        // Not in code, nor in a link: there, it is what it says. Each
        // mention: where, whether it holds, and what it names.
        let mut ms: Vec<Spot> = Vec::new();
        let (refs, pats) = match m {
            Mark::Plain | Mark::Strong | Mark::Emph | Mark::Heading => {
                (crate::refs::mentions(&s), crate::patch_refs::mentions(&s))
            }
            _ => (vec![], vec![]),
        };
        for r in &refs {
            ms.push((
                r.at.clone(),
                crate::refs::holds(r, nums),
                Some(&r.names),
                None,
            ));
        }
        for p in pats {
            let holds = p.left.is_some() || held.is_none_or(|k| p.n <= k);
            ms.push((p.at, holds, None, Some((p.n, p.left))));
        }
        if ms.is_empty() {
            out.push((s, m));
            continue;
        }
        ms.sort_by_key(|(at, ..)| at.start);
        let mut at = 0;
        for (span, holds, refs, patch) in ms {
            if span.start < at {
                continue;
            }
            if span.start > at {
                out.push((s[at..span.start].to_string(), m));
            }
            out.push((
                s[span.clone()].to_string(),
                if holds { Mark::Mention } else { Mark::Broken },
            ));
            if holds {
                match refs {
                    Some(crate::refs::Names::All) => names.extend_from_slice(nums),
                    Some(crate::refs::Names::Some(ns)) => names.extend(ns),
                    Some(crate::refs::Names::Bad) | None => {}
                }
                named.extend(patch);
            }
            at = span.end;
        }
        if at < s.len() {
            out.push((s[at..].to_string(), m));
        }
    }
    names.sort_unstable();
    names.dedup();
    let mut patches = Vec::new();
    for p in named {
        if !patches.contains(&p) {
            patches.push(p);
        }
    }
    (out, names, patches)
}

impl Row {
    fn new(kind: Kind, text: impl Into<String>) -> Row {
        Row {
            kind,
            text: text.into(),
            ..Default::default()
        }
    }
}

/// What the rows say beyond the patch and its comments' text: by comment
/// id, where each stands, on its first line, and the lines of claude's
/// stream under one claude is working on; in the reading mode, the lines
/// read.
#[derive(Debug, Default, Clone)]
pub struct Deco {
    pub tags: HashMap<String, String>,
    pub streams: HashMap<String, Vec<String>>,
    pub read: Option<HashSet<String>>,
    /// Whether, reading, changed lines that are empty or white space alone
    /// need reading too.
    pub whitespace: bool,
    /// The comments collapsed by hand, by id: a quiet line each.
    pub collapsed: HashSet<String>,
    /// The turns of a comment being written in the editor, by its id: from
    /// the first, to the one after the last, of all its turns, or to
    /// `usize::MAX` when rewound from the first. The editor shows them, and
    /// its rows do not, but for the references of a turn written again.
    pub writing: HashMap<String, (usize, usize)>,
    /// The comments references point at, by change and id, as their line
    /// under the comment pointing says them.
    pub pointed: HashMap<(String, String), String>,
    /// Each file of the patch shown whole, once read (`whole::lines`), or
    /// why its files could not be read; None, as its hunks.
    pub whole: Option<crate::whole::Read>,
    /// With the hunks shown, the patch's files, once read, for the
    /// comments on lines in no hunk, or why they could not be read; None
    /// while they are read, or when no comment is on such a line.
    pub around: Option<crate::whole::Read>,
    /// The stacks the answer-only asks were asked on that the turns of the
    /// comments shown name (`Turn::stack`), by rev, while the stack has
    /// changed since: how old each is, said (`on the stack 2 edits ago`),
    /// after the agent on the heading of each of those turns. None for a
    /// comment closed.
    pub ages: HashMap<usize, String>,
    /// How many patches the stack holds, which a comment's `@p2` names:
    /// one past them is marked as naming none. None, not known: none is.
    pub patches: Option<usize>,
}

/// `3/10`: how many of `keys` are read, of how many.
fn read_of<'a>(keys: impl IntoIterator<Item = &'a String>, read: &HashSet<String>) -> String {
    let (mut n, mut all) = (0, 0);
    for k in keys {
        all += 1;
        n += read.contains(k) as usize;
    }
    format!("{n}/{all}")
}

pub fn by_of(n: &Note) -> By {
    match n.by.as_deref() {
        None => By::You,
        Some("agent" | "claude") => By::Agent,
        Some(_) => By::Reviewer,
    }
}

/// What a turn of a comment's thread has at its left, in its author's
/// colour: what they said is in the terminal's own, so that no comment
/// reads as code.
pub const BAR: char = '▎';

/// The rows of a comment, its turns folded to `width`, what `deco` says of
/// it on its first line and under it: under its turns, the agent's stream,
/// then its references. Each turn is headed by who said it, the agent's
/// with the model and the effort its run was asked with as far as it says
/// them (`agent(claude-opus-5-5, max)`), and an answer's with how old the
/// stack it was asked on is, as `deco` says it (`agent(max), on the stack 2
/// edits ago`); a comment the agent opened is the agent's comment with
/// that model and at that effort.
pub fn comment_rows(n: &Note, width: usize, deco: &Deco) -> Vec<Row> {
    let by = by_of(n);
    let who = match (&by, n.by.as_deref()) {
        (By::You, _) => "comment".to_string(),
        (By::Agent, _) => {
            crate::thread::named_at("agent's comment", &crate::thread::opened_at(&n.text))
        }
        (_, Some(who)) => format!("{who}'s comment"),
        _ => unreachable!(),
    };
    let row = |kind: Kind, text: String, head: bool| Row {
        note: Some(n.id.clone()),
        by: Some(by.clone()),
        head,
        ..Row::new(kind, text)
    };
    // Collapsed: one quiet line, how it starts and how many turns it has.
    if deco.collapsed.contains(&n.id) {
        let turns = thread_turns(&n.text);
        let first = turns
            .first()
            .map(|t| crate::markdown::first_line(&t.body))
            .unwrap_or_default();
        let more = if turns.len() > 1 {
            format!(" · {} turns", turns.len())
        } else {
            String::new()
        };
        let head = format!("   ▸ {who}: ");
        let room = width
            .saturating_sub(head.chars().count() + more.chars().count())
            .max(10);
        let first = if first.chars().count() > room {
            first.chars().take(room - 1).chain(['…']).collect()
        } else {
            first
        };
        let prose = turns
            .first()
            .and_then(|t| crate::markdown::first_prose(&t.body))
            .map(String::from);
        return vec![Row {
            prose,
            ..row(Kind::Stream, format!("{head}{first}{more}"), true)
        }];
    }
    // Where it stands, on its first line; under it when that is too long.
    let tag = deco
        .tags
        .get(&n.id)
        .map_or(String::new(), |t| format!(" · {t}"));
    let head = format!("   └ {who}{tag}:");
    let mut out = Vec::new();
    if head.chars().count() <= width.max(20) {
        out.push(row(Kind::Comment, head, true));
    } else {
        out.push(row(Kind::Comment, format!("   └ {who}:"), true));
        for part in tag.trim_start_matches(" · ").split(" · ") {
            out.push(row(Kind::Stream, format!("     {part}"), false));
        }
    }
    let hidden = deco
        .writing
        .get(&n.id)
        .copied()
        .unwrap_or((usize::MAX, usize::MAX));
    // The numbers of its references, which mentions in it name.
    let nums = crate::refs::numbers(n);
    // The references the turns attach, each once, by the turn and its author.
    let mut refs: Vec<(usize, By, crate::refs::Pointing)> = Vec::new();
    for (i, t) in all_turns(&n.text).into_iter().enumerate() {
        // Deleted the first way: shown nowhere.
        if t.deleted {
            continue;
        }
        // Who: a reviewer's edit by what it edits, a turn an edit replaces
        // said redacted; an answer asked on a stack the stack has changed
        // since, with how old that stack is.
        let name = match t
            .stack
            .filter(|_| t.role == Role::Agent)
            .and_then(|rev| deco.ages.get(&rev))
        {
            Some(age) => format!("{}, {age}", crate::thread::said_by(&t)),
            None => crate::thread::said_by(&t),
        };
        let author = match t.role {
            Role::You => By::You,
            Role::Agent => By::Agent,
            Role::Reviewer => By::Reviewer,
        };
        // The references it attaches, kept for under the comment. Written
        // in the editor, it is shown there only; written again in its
        // place, it keeps them, and they show here still; rewound from
        // there (to the end), they go with it.
        let writing = (hidden.0..hidden.1).contains(&i);
        let (body, attached) = crate::refs::split(&t.body);
        if !writing || hidden.1 != usize::MAX {
            for r in attached {
                if !refs.iter().any(|(_, _, had)| *had == r) {
                    refs.push((i, author.clone(), r));
                }
            }
        }
        if writing {
            continue;
        }
        // Each turn its author's: their name, then what they said, the bar
        // left of both.
        let of = |r: Row| Row {
            turn: Some(i),
            by: Some(author.clone()),
            ..r
        };
        // Folded where it is longer than the pane, as an edit's may be.
        // A turn of yours that sent work back names the reference to it in
        // its heading: Enter there opens it, as on a line naming it.
        let heading: Vec<usize> = t
            .sent
            .map(|s| s.n)
            .filter(|k| nums.contains(k))
            .into_iter()
            .collect();
        for piece in crate::paint::wrap(&format!("{name}:"), width.saturating_sub(7).max(20)) {
            out.push(Row {
                who: true,
                names: heading.clone(),
                ..of(row(Kind::Comment, format!("     {BAR} {piece}"), false))
            });
        }
        // What they said, read as markdown, each row with the line it is
        // of when that is prose.
        let lines: Vec<&str> = body.lines().collect();
        for (pieces, at) in crate::markdown::drawn(&body, width.saturating_sub(9)) {
            let (pieces, names, patches) = marked(pieces, &nums, deco.patches);
            let line: String = pieces.iter().map(|(s, _)| s.as_str()).collect();
            out.push(Row {
                pieces,
                names,
                patches,
                prose: at.and_then(|k| lines.get(k)).map(|l| l.to_string()),
                ..of(row(Kind::Comment, format!("     {BAR}   {line}"), false))
            });
        }
    }
    // While the agent works on it, the last lines of its stream, under its
    // turns: over its references, as the editor written on it is.
    for line in deco.streams.get(&n.id).into_iter().flatten() {
        let line: String = line.chars().take(width.saturating_sub(7)).collect();
        out.push(Row {
            stream: true,
            ..row(Kind::Stream, format!("     ⋯ {line}"), false)
        });
    }
    // Last, a line for each reference attached to it, by its name, then for
    // each a turn points at: Enter previews lines, goes to a comment, and
    // shows a link whole.
    let attached = n
        .attached
        .iter()
        .filter_map(|a| Some((None, By::You, format!("{} ", a.name()), a.pointer()?)));
    let pointed = refs.into_iter().map(|(i, author, p)| {
        (
            Some(i),
            author,
            p.n.map_or(String::new(), |k| format!("r{k} ")),
            p.to,
        )
    });
    for (turn, author, name, p) in attached.collect::<Vec<_>>().into_iter().chain(pointed) {
        let mut work = None;
        let (said, reference, points, link) = match p {
            crate::refs::Pointer::Lines(r) => {
                (format!("{name}⇢ {}", r.said()), Some(r), None, None)
            }
            crate::refs::Pointer::Comment { change, id } => {
                let what = deco
                    .pointed
                    .get(&(change.clone(), id.clone()))
                    .map_or("a comment that is gone", String::as_str);
                (format!("{name}↗ {what}"), None, Some((change, id)), None)
            }
            // Cut to the pane, its start kept: the site, then the page.
            crate::refs::Pointer::Link(url) => (
                cut(&format!("{name}⇗ {url}"), width.saturating_sub(9)),
                None,
                None,
                Some(url),
            ),
            // Cut to the pane as a link is, its start kept.
            crate::refs::Pointer::Work(w) => {
                let said = cut(
                    &format!("{name}{} {}", crate::refs::WORK_MARK, w.said()),
                    width.saturating_sub(9),
                );
                work = Some(w);
                (said, None, None, None)
            }
        };
        out.push(Row {
            turn,
            by: Some(author),
            pieces: vec![(said.clone(), crate::markdown::Mark::Link)],
            reference,
            points,
            link,
            work,
            ..row(Kind::Comment, format!("     {BAR}   {said}"), false)
        });
    }
    out
}

/// `text`, cut to `room` characters, its start kept, `…` last where it is
/// cut; as it is when it fits, or the room is too small to cut it in.
fn cut(text: &str, room: usize) -> String {
    if text.chars().count() <= room || room < 10 {
        return text.to_string();
    }
    text.chars().take(room - 1).chain(['…']).collect()
}

/// `p`'s diff, parsed: once per patch, as a patch never changes, and the
/// rows of one are built again as comments come and go.
pub fn parsed(p: &Patch) -> std::sync::Arc<Vec<crate::diff::FileDiff>> {
    use std::sync::{Arc, Mutex};
    static PARSED: Mutex<Option<HashMap<String, Arc<Vec<crate::diff::FileDiff>>>>> =
        Mutex::new(None);
    let mut all = PARSED.lock().unwrap();
    all.get_or_insert_with(HashMap::new)
        .entry(p.id.clone())
        .or_insert_with(|| Arc::new(parse_diff(&p.diff, &mode(&p.change))))
        .clone()
}

/// Whether a line that is blank or not, as `blank` says, needs no reading
/// as `deco` has it: reading, a blank line needs none unless the settings
/// say white space does.
fn free(blank: bool, deco: &Deco) -> bool {
    blank && deco.read.is_some() && !deco.whitespace
}

/// Whether line `l` of a diff is a changed line that needs no reading, as
/// `deco` has it: white space alone.
fn free_line(l: &crate::diff::Line, deco: &Deco) -> bool {
    free(crate::diff::white_space(&l.text), deco)
}

/// Line `l` of hunk `hunk` of file `fd`, as its row: keyed, but git's `\`
/// line; what changed in it, `words`; read, and needing no reading, as
/// `deco` says. The same row in the hunks and in the file whole, so that
/// what is on its key is on it in both.
fn hunk_line(
    fd: &crate::diff::FileDiff,
    hunk: &crate::diff::Hunk,
    l: &crate::diff::Line,
    words: Spans,
    deco: &Deco,
) -> Row {
    let kind = match l.origin {
        '+' => Kind::Add,
        '-' => Kind::Del,
        ' ' => Kind::Ctx,
        _ => Kind::Meta,
    };
    let changed_line = matches!(kind, Kind::Add | Kind::Del);
    let blank = changed_line && crate::diff::white_space(&l.text);
    Row {
        key: (kind != Kind::Meta).then(|| l.key.clone()),
        path: Some(fd.path.clone()),
        preview: Some(
            l.text
                .chars()
                .skip(1)
                .collect::<String>()
                .trim()
                .chars()
                .take(80)
                .collect(),
        ),
        hunk: Some(hunk.hid.clone()),
        read: changed_line && deco.read.as_ref().is_some_and(|r| r.contains(&l.key)),
        blank,
        free: free(blank, deco),
        diff_at: Some(l.at),
        new_no: Some(l.new_no.max(1)),
        words,
        ..Row::new(kind, l.text.clone())
    }
}

/// The rows of `p`, with `notes` under their lines and those whose line is
/// gone at the end. A line too wide for `width` is folded: the message's
/// between words, the code's where the pane ends; its comments under its
/// last piece. Its files as their hunks; or, once `deco` has them read,
/// each whole, its hunks' lines in their place and the lines in no hunk
/// between them, but a file too long, or one not text, as its hunks.
/// The comments of what the middle draws, by the key of the line each is
/// on, to put under that line as its rows are built (`put`); then those
/// whose line is not there, after all of them (`gone`).
struct Under<'a> {
    on: HashMap<&'a str, Vec<&'a Note>>,
    placed: HashSet<&'a str>,
}

impl<'a> Under<'a> {
    fn new(notes: &[&'a Note]) -> Under<'a> {
        let mut on: HashMap<&str, Vec<&Note>> = HashMap::new();
        for n in notes {
            on.entry(n.line.as_str()).or_default().push(n);
        }
        Under {
            on,
            placed: HashSet::new(),
        }
    }

    /// The comments on the line of key `key`, under it, but those put
    /// under a line before.
    fn put(&mut self, rows: &mut Vec<Row>, key: Option<&str>, width: usize, deco: &Deco) {
        let Some(ns) = key.and_then(|k| self.on.get(k)) else {
            return;
        };
        for n in ns {
            if self.placed.insert(n.id.as_str()) {
                rows.extend(comment_rows(n, width, deco));
            }
        }
    }

    /// Of `notes`, those put under no line, under a heading, `heading`, each
    /// after what it says of where it was, `was`.
    fn gone(
        &self,
        rows: &mut Vec<Row>,
        notes: &[&Note],
        (heading, was): (&str, &dyn Fn(&Note) -> String),
        width: usize,
        deco: &Deco,
    ) {
        let gone: Vec<&&Note> = notes
            .iter()
            .filter(|n| !self.placed.contains(n.id.as_str()))
            .collect();
        if gone.is_empty() {
            return;
        }
        rows.push(Row::new(Kind::File, heading));
        for n in gone {
            rows.push(Row::new(Kind::Meta, format!("   {}", was(n))));
            rows.extend(comment_rows(n, width, deco));
        }
    }
}

pub fn patch_rows(p: &Patch, notes: &[&Note], width: usize, deco: &Deco) -> Vec<Row> {
    let mut under = Under::new(notes);
    let mut rows = Vec::new();
    let mut line = |rows: &mut Vec<Row>, row: Row| {
        let key = row.key.clone();
        let also = row.also.clone();
        let pieces = match row.kind {
            Kind::Msg => fold_prose(&row.text, width),
            Kind::Add | Kind::Del | Kind::Ctx => fold_code(&row.text, width),
            _ => vec![row.text.clone()],
        };
        // What changed in the line, piece by piece: after the first, each
        // begins with `↪`.
        let mut at = 0;
        for (k, text) in pieces.into_iter().enumerate() {
            let lead = usize::from(k > 0);
            let n = text.chars().count() - lead;
            let words = row
                .words
                .iter()
                .filter_map(|&(s, e)| {
                    let (s, e) = (s.max(at), e.min(at + n));
                    (s < e).then(|| (s - at + lead, e - at + lead))
                })
                .collect();
            rows.push(Row {
                text,
                cont: k > 0,
                words,
                ..row.clone()
            });
            at += n;
        }
        under.put(rows, key.as_deref(), width, deco);
        under.put(rows, also.as_deref(), width, deco);
    };
    let keys = message_keys(p);
    // Reading: the message's lines are read as the diff's changed lines
    // are, its title first; a blank one needs no reading.
    let blank = crate::progress::blank_lines(&p.message);
    let mut label = MSG_PATH.to_string();
    if let Some(read) = &deco.read {
        let to_read: Vec<&String> = keys
            .iter()
            .zip(&blank)
            .filter(|(_, b)| !free(**b, deco))
            .map(|(k, _)| k)
            .collect();
        label += &format!("   read {} lines", read_of(to_read, read));
    }
    rows.push(Row {
        path: Some(MSG_PATH.into()),
        ..Row::new(Kind::File, label)
    });
    for (i, ((text, key), blank)) in p.message.split('\n').zip(keys).zip(blank).enumerate() {
        line(
            &mut rows,
            Row {
                read: deco.read.as_ref().is_some_and(|r| r.contains(&key)),
                blank,
                free: free(blank, deco),
                key: Some(key),
                path: Some(MSG_PATH.into()),
                preview: Some(text.trim().chars().take(80).collect()),
                msg_at: Some(i),
                ..Row::new(Kind::Msg, format!("   {text}"))
            },
        );
    }
    rows.push(Row::new(Kind::Blank, ""));
    let changed = |hunks: &[crate::diff::Hunk]| -> Vec<String> {
        hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .filter(|l| (l.origin == '+' || l.origin == '-') && !free_line(l, deco))
            .map(|l| l.key.clone())
            .collect()
    };
    // What is said of the files not shown whole, folded between words.
    let note = |rows: &mut Vec<Row>, text: String| {
        for (k, piece) in fold_prose(&text, width).into_iter().enumerate() {
            rows.push(Row {
                cont: k > 0,
                ..Row::new(Kind::Meta, piece)
            });
        }
    };
    let whole = match &deco.whole {
        Some(Ok(files)) => Some(files.clone()),
        Some(Err(why)) => {
            note(
                &mut rows,
                format!("   The files could not be read whole, so here are their hunks: {why}."),
            );
            None
        }
        None => None,
    };
    // The files as the patch leaves them, once read, shown whole or not:
    // for the keys of the lines in no hunk, and the hunks of the comments
    // on them. Or why they could not be read.
    let files = whole
        .clone()
        .or_else(|| deco.around.clone().and_then(Result::ok));
    let unread = matches!(&deco.whole, Some(Err(_))) || matches!(&deco.around, Some(Err(_)));
    let m = mode(&p.change);
    // The lines the files shown whole may have yet.
    let mut room = crate::whole::MOST_IN_PATCH;
    for fd in parsed(p).iter() {
        let mut label = fd.path.clone();
        if let Some(read) = &deco.read {
            label += &format!("   read {} lines", read_of(&changed(&fd.hunks), read));
        }
        // Its name: a comment on it is on the file as a whole.
        line(
            &mut rows,
            Row {
                key: Some(crate::diff::file_key(&mode(&p.change), &fd.path)),
                path: Some(fd.path.clone()),
                preview: Some(fd.path.clone()),
                diff_at: Some(fd.at),
                new_no: Some(1),
                ..Row::new(Kind::File, label)
            },
        );
        for (j, h) in fd.header.iter().enumerate().skip(1) {
            if !h.starts_with("--- ") && !h.starts_with("+++ ") {
                rows.push(Row {
                    diff_at: Some(fd.at + j),
                    ..Row::new(Kind::Meta, h.clone())
                });
            }
        }
        let words: Vec<Vec<Spans>> = fd.hunks.iter().map(|h| changed_words(&h.lines)).collect();
        // The file as the patch leaves it, once read: the key of each of
        // its lines as a line in no hunk has it, for its context lines too.
        let sides = files.as_ref().and_then(|f| f.get(&fd.path));
        let keys: Vec<String> = sides
            .and_then(|s| s.new.as_ref())
            .map_or_else(Vec::new, |new| {
                crate::diff::file_line_keys(&m, &fd.path, new)
            });
        let key_at = |n: usize| n.checked_sub(1).and_then(|i| keys.get(i)).cloned();
        let ctx = |row: Row| match row.kind {
            Kind::Ctx => Row {
                also: row.new_no.and_then(key_at),
                ..row
            },
            _ => row,
        };
        let outside = |new_no: usize, text: &str| Row {
            key: key_at(new_no),
            path: Some(fd.path.clone()),
            preview: Some(text.trim().chars().take(80).collect()),
            new_no: Some(new_no),
            outside: true,
            ..Row::new(Kind::Ctx, format!(" {text}"))
        };
        // The comments on lines in no hunk of it.
        let mut mine: Vec<&str> = notes
            .iter()
            .map(|n| n.line.as_str())
            .filter(|k| crate::diff::file_line_of(k) == Some((m.as_str(), fd.path.as_str())))
            .collect();
        mine.sort_unstable();
        mine.dedup();
        // Its file not read yet, or not to be: under its name, each saying
        // why it is not on its line.
        if sides.is_none() {
            for k in &mine {
                let why = match unread {
                    true => {
                        "   On a line in no hunk of this file, which could not be read: here rather than on its line."
                    }
                    false => {
                        "   On a line in no hunk of this file: on its line once the file is read."
                    }
                };
                let pieces = fold_prose(why, width);
                let last = pieces.len() - 1;
                for (j, piece) in pieces.into_iter().enumerate() {
                    let row = Row {
                        cont: j > 0,
                        ..Row::new(Kind::Meta, piece)
                    };
                    match j == last {
                        true => line(
                            &mut rows,
                            Row {
                                key: Some(k.to_string()),
                                ..row
                            },
                        ),
                        false => rows.push(row),
                    }
                }
            }
        }
        // Whole: as long as it is text, fits its hunks, and is not too long.
        let mut said = None;
        let lines = whole.as_ref().and_then(|files| files.get(&fd.path)).and_then(|sides| {
            let n = sides.old.as_ref().map_or(0, Vec::len).max(sides.new.as_ref().map_or(0, Vec::len));
            if n > crate::whole::MOST_LINES {
                said = Some(format!(
                    "   This file has {n} lines, more than the {} a file shown whole may have, so here are its hunks.",
                    crate::whole::MOST_LINES
                ));
                return None;
            }
            let lines = crate::whole::lines(fd, sides);
            match &lines {
                // Not text: as its hunks say it.
                None if crate::whole::binary(fd) || (sides.old.is_none() && sides.new.is_none()) => {}
                None => said = Some("   This file as it was read does not fit its hunks, so here they are.".into()),
                Some(ls) if ls.len() > room => {
                    said = Some(format!(
                        "   With this file, the patch would show more than {} lines whole, so here are its hunks.",
                        crate::whole::MOST_IN_PATCH
                    ));
                    return None;
                }
                Some(ls) => room -= ls.len(),
            }
            lines
        });
        match lines {
            Some(lines) => {
                for l in lines {
                    let row = match l {
                        crate::whole::Line::In { hunk, line: k } => {
                            let h = &fd.hunks[hunk];
                            ctx(hunk_line(fd, h, &h.lines[k], words[hunk][k].clone(), deco))
                        }
                        crate::whole::Line::Outside { new_no, text, .. } => outside(new_no, text),
                    };
                    line(&mut rows, row);
                }
            }
            None => {
                if let Some(said) = said {
                    note(&mut rows, said);
                }
                // The lines in no hunk comments are on, each in a hunk of
                // its own, or in the patch's hunk it meets.
                let on: Vec<usize> = mine
                    .iter()
                    .filter_map(|k| keys.iter().position(|x| x == k))
                    .map(|i| i + 1)
                    .collect();
                let shown = sides
                    .filter(|_| !on.is_empty())
                    .and_then(|s| crate::whole::with_comments(fd, s, &on));
                let header = |rows: &mut Vec<Row>, text: &str, hunks: &[usize]| {
                    let mut label = text.to_string();
                    if let Some(read) = &deco.read {
                        let keys: Vec<String> = hunks
                            .iter()
                            .flat_map(|&h| changed(std::slice::from_ref(&fd.hunks[h])))
                            .collect();
                        label += &format!("   read {} lines", read_of(&keys, read));
                    }
                    // The patch's own hunk, as the diff has it, is at its
                    // line of the diff.
                    let own = hunks
                        .first()
                        .filter(|&&h| fd.hunks[h].header == text)
                        .map(|&h| fd.hunks[h].at);
                    let new_no = text.split(' ').find_map(|w| {
                        w.strip_prefix('+')?
                            .split(',')
                            .next()?
                            .parse::<usize>()
                            .ok()
                    });
                    rows.push(Row {
                        path: Some(fd.path.clone()),
                        hunk: hunks.first().map(|&h| fd.hunks[h].hid.clone()),
                        diff_at: own,
                        new_no: Some(new_no.unwrap_or(1).max(1)),
                        ..Row::new(Kind::Hunk, label)
                    });
                };
                match shown {
                    Some(shown) => {
                        for item in shown {
                            match item {
                                crate::whole::Shown::Header { text, hunks } => {
                                    header(&mut rows, &text, &hunks)
                                }
                                crate::whole::Shown::Line(crate::whole::Line::In {
                                    hunk,
                                    line: k,
                                }) => {
                                    let h = &fd.hunks[hunk];
                                    line(
                                        &mut rows,
                                        ctx(hunk_line(
                                            fd,
                                            h,
                                            &h.lines[k],
                                            words[hunk][k].clone(),
                                            deco,
                                        )),
                                    );
                                }
                                crate::whole::Shown::Line(crate::whole::Line::Outside {
                                    new_no,
                                    text,
                                    ..
                                }) => line(&mut rows, outside(new_no, text)),
                            }
                        }
                    }
                    None => {
                        for (h, hunk) in fd.hunks.iter().enumerate() {
                            header(&mut rows, &hunk.header, &[h]);
                            for (k, l) in hunk.lines.iter().enumerate() {
                                line(
                                    &mut rows,
                                    ctx(hunk_line(fd, hunk, l, words[h][k].clone(), deco)),
                                );
                            }
                        }
                    }
                }
            }
        }
        rows.push(Row::new(Kind::Blank, ""));
    }
    under.gone(
        &mut rows,
        notes,
        (
            "comments on lines this version does not have",
            &|n: &Note| n.where_said(),
        ),
        width,
        deco,
    );
    rows
}

/// A line of the stack diff from the stack to a commit of your checkout,
/// HEAD's, as the middle draws it (`commit_rows`): its parts, each in its
/// style, as the screens of interdiffs draw them; a piece of a line too
/// wide, after its first (`cont`); and, on a line a comment can be on, its
/// key (`diff::commit_line_key`), the file it is in, if any, and what it
/// reads, to say where the comment is; and the keys of every line of the
/// stack diff it shows, two side by side, the comments on any of them
/// under it, where no line before showed them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawn {
    pub parts: Vec<(String, ratatui::style::Style)>,
    pub cont: bool,
    pub key: Option<String>,
    pub file: String,
    pub preview: String,
    pub shows: Vec<String>,
}

/// The rows of the stack diff from the stack to a commit of your checkout,
/// HEAD's read as a stack: its header, `head`, its text, its key
/// (`diff::commit_key`) and what a comment on it says it is on, a comment
/// on it being on the commit as a whole;
/// then its lines as they are drawn, `lines`, the comments of `notes`
/// under their lines, as under a patch's (`patch_rows`), and those whose
/// line it does not have at the end, under a heading saying so.
pub fn commit_rows(
    (head, key, preview): (&str, &str, &str),
    lines: &[Drawn],
    notes: &[&Note],
    width: usize,
    deco: &Deco,
) -> Vec<Row> {
    let mut under = Under::new(notes);
    let mut rows = vec![Row {
        key: Some(key.to_string()),
        preview: Some(preview.chars().take(80).collect()),
        ..Row::new(Kind::File, head)
    }];
    under.put(&mut rows, Some(key), width, deco);
    for (k, d) in lines.iter().enumerate() {
        rows.push(Row {
            key: d.key.clone(),
            path: Some(d.file.clone()).filter(|f| !f.is_empty()),
            preview: d.key.as_ref().map(|_| d.preview.clone()),
            cont: d.cont,
            drawn: Some(d.parts.clone()),
            ..Row::new(
                if d.key.is_some() {
                    Kind::Ctx
                } else {
                    Kind::Meta
                },
                d.parts.iter().map(|(t, _)| t.as_str()).collect::<String>(),
            )
        });
        // A line folded: its comments under its last piece.
        if !lines.get(k + 1).is_some_and(|next| next.cont) {
            for key in &d.shows {
                under.put(&mut rows, Some(key), width, deco);
            }
        }
    }
    rows.push(Row::new(Kind::Blank, ""));
    let was = |n: &Note| match n.file.is_empty() {
        true => n.preview.clone(),
        false => format!("{}: {}", n.file, n.preview),
    };
    under.gone(
        &mut rows,
        notes,
        ("comments on lines this stack diff does not have", &was),
        width,
        deco,
    );
    rows
}

/// The rows of the stack as a whole: what it is, its patches, then its own
/// comments, as many as `notes`, each on a commit of your checkout said on
/// a line over it, HEAD's commit being `head` (`Note::commit_said`).
pub fn stack_rows(
    about: &str,
    titles: &[String],
    notes: &[&Note],
    width: usize,
    deco: &Deco,
    head: Option<&str>,
) -> Vec<Row> {
    let mut rows = vec![Row::new(Kind::File, about)];
    for (i, t) in titles.iter().enumerate() {
        rows.push(Row::new(Kind::Meta, format!("  {:>2} {t}", i + 1)));
    }
    rows.push(Row::new(Kind::Blank, ""));
    if notes.is_empty() {
        rows.push(Row::new(Kind::Meta, "  no comments on the stack itself"));
        return rows;
    }
    rows.push(Row::new(Kind::File, "comments on the stack"));
    for n in notes {
        if n.about.is_some() {
            rows.push(Row::new(Kind::Meta, format!("   about {}", n.preview)));
        }
        if let Some(said) = n.commit_said(head) {
            rows.push(Row::new(Kind::Meta, format!("   on {said}")));
        }
        rows.extend(comment_rows(n, width, deco));
    }
    rows
}

/// One screen line of the side-by-side layout, as row indices: the old and
/// new columns, or a row drawn across the full width.
#[cfg(test)]
mod tests {
    #[test]
    fn what_changed_in_a_line_almost_the_same_as_another_is_told() {
        use super::{tokens, word_diff};
        assert_eq!(
            tokens("let x = f(a_b, 12);"),
            [
                "let", " ", "x", " ", "=", " ", "f", "(", "a_b", ",", " ", "12", ")", ";"
            ]
        );
        // One word in place of three: those, in each.
        let (was, is) = word_diff(
            "    let total = price * count;",
            "    let total = price * quantity + tax;",
        )
        .unwrap();
        assert_eq!((was, is), (vec![(24, 29)], vec![(24, 38)]));
        // Words put in: those alone, none in the line removed.
        let (was, is) = word_diff("\"name\": \"stacked\",", "\"name\": \"stacked-rs\",").unwrap();
        assert_eq!((was, is), (vec![], vec![(16, 19)]));
        // Too different, or the same: nothing.
        assert_eq!(word_diff("fn main() {}", "use std::io;"), None);
        assert_eq!(word_diff("same", "same"), None);
    }

    #[test]
    fn a_hunk_s_lines_removed_are_paired_with_the_lines_added_after_them() {
        let line = |origin: char, text: &str| crate::diff::Line {
            origin,
            text: format!("{origin}{text}"),
            key: String::new(),
            old_no: 0,
            new_no: 0,
            at: 0,
        };
        let lines = [
            line(' ', "fn f() {"),
            line('-', "    a(1);"),
            line('-', "    b(2);"),
            line('-', "    gone();"),
            line('+', "    a(10);"),
            line('+', "    b(2, 3);"),
            line(' ', "}"),
            line('+', "    new();"),
        ];
        let words = super::changed_words(&lines);
        // Each removed line with the added one in its turn, its sign first;
        // what has no pair, and context, nothing.
        assert_eq!(words[1], [(7, 8)], "the 1 of a(1)");
        assert_eq!(words[4], [(7, 9)], "the 10 of a(10)");
        assert_eq!(words[2], Vec::<(usize, usize)>::new(), "b(2) lost nothing");
        assert_eq!(words[5], [(8, 11)], "the , 3 of b(2, 3)");
        for k in [0, 3, 6, 7] {
            assert!(words[k].is_empty(), "{k}");
        }
    }

    #[test]
    fn an_interdiff_s_lines_are_paired_by_their_outer_sign() {
        // Two versions' mails, diffed: the outer sign first, the patch's own
        // after it; the headers no line removed or added.
        let lines = [
            "--- 1234abcd",
            "+++ 5678ef01",
            "@@ -3,3 +3,3 @@",
            "-+    let total = price * count;",
            "++    let total = price * quantity;",
            " +    fine();",
        ];
        let words = super::word_spans(&lines);
        assert!(words[..3].iter().all(Vec::is_empty), "{words:?}");
        assert_eq!(words[3], [(26, 31)], "count");
        assert_eq!(words[4], [(26, 34)], "quantity");
        assert!(words[5].is_empty());
    }

    #[test]
    fn a_turn_wraps_between_words() {
        let said = |text: &str, w: usize| -> Vec<String> {
            crate::markdown::render(text, w)
                .iter()
                .map(|l| l.iter().map(|(s, _)| s.as_str()).collect())
                .collect()
        };
        assert_eq!(
            said("This needs more than the patch: patch 2 says two too", 20),
            ["This needs more than", "the patch: patch 2", "says two too"]
        );
        assert_eq!(
            said("averyveryverylongwordindeed", 10),
            ["averyveryv", "erylongwor", "dindeed"]
        );
        assert_eq!(said("a\n\nb", 10), ["a", "", "b"]);
    }

    #[test]
    fn a_line_of_code_too_wide_is_folded_where_the_pane_ends() {
        use super::fold_code;
        assert_eq!(fold_code("+short", 20), ["+short"]);
        let line = format!("+{}", "abcdefghij".repeat(3));
        let pieces = fold_code(&line, 12);
        assert_eq!(pieces, ["+abcdefghija", "↪bcdefghijab", "↪cdefghij"]);
        // Each as wide as the pane at most, and all of the line in them.
        assert!(pieces.iter().all(|p| p.chars().count() <= 12));
        let back: String = pieces
            .iter()
            .enumerate()
            .map(|(k, p)| {
                if k == 0 {
                    p.clone()
                } else {
                    p.chars().skip(1).collect()
                }
            })
            .collect();
        assert_eq!(back, line);
        // Too narrow to fold: as it is.
        assert_eq!(fold_code(&line, 9), std::slice::from_ref(&line));
    }

    #[test]
    fn a_line_of_the_message_too_wide_is_folded_between_words() {
        use super::fold_prose;
        assert_eq!(fold_prose("   Short.", 40), ["   Short."]);
        assert_eq!(
            fold_prose(
                "   This summary was typed as one long line on Phabricator",
                24
            ),
            [
                "   This summary was",
                "   typed as one long",
                "   line on Phabricator"
            ]
        );
        // A bullet's lines under what follows the bullet.
        assert_eq!(
            fold_prose("   - an item that goes on and on", 20),
            ["   - an item that", "     goes on and on"]
        );
        // A word longer than a line: broken where the line ends.
        assert_eq!(
            fold_prose("   see https://example.com/a/very/long/path/indeed", 20),
            [
                "   see",
                "   https://example.c",
                "   om/a/very/long/pa",
                "   th/indeed"
            ]
        );
        // Too narrow to fold: as it is.
        assert_eq!(fold_prose("   - x y z", 12), ["   - x y z"]);
    }

    #[test]
    fn a_patch_s_lines_too_wide_are_folded_each_piece_the_same_line() {
        use super::{Deco, Kind, Row, patch_rows};
        let diff = format!(
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+{}\n",
            "x".repeat(50)
        );
        let message =
            "Bug 1 - a title\n\nA summary typed as one long line, as Phabricator has them.";
        let p = crate::db::Patch::new("c".into(), None, None, message.into(), diff);
        let rows = patch_rows(&p, &[], 30, &Deco::default());
        let long: Vec<&Row> = rows.iter().filter(|r| r.kind == Kind::Add).collect();
        assert_eq!(long.len(), 2, "{rows:#?}");
        assert_eq!(
            (long[0].cont, long[1].cont, long[0].key.is_some()),
            (false, true, true)
        );
        assert_eq!(
            (&long[0].key, &long[0].diff_at),
            (&long[1].key, &long[1].diff_at)
        );
        assert!(long[1].text.starts_with('↪'), "{}", long[1].text);
        let msg: Vec<&str> = rows
            .iter()
            .filter(|r| r.msg_at == Some(2))
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(
            msg,
            [
                "   A summary typed as one long",
                "   line, as Phabricator has",
                "   them."
            ]
        );
        // A comment on it: under its last piece.
        let key = long[0].key.clone().unwrap();
        let n = crate::db::Note {
            change: "c".into(),
            id: "n".into(),
            line: key.clone(),
            text: "Why so long?".into(),
            ..Default::default()
        };
        let rows = patch_rows(&p, &[&n], 30, &Deco::default());
        let at = rows
            .iter()
            .position(|r| r.note.as_deref() == Some("n"))
            .unwrap();
        assert!(
            rows[at - 1].cont && rows[at - 1].key.as_deref() == Some(key.as_str()),
            "{rows:#?}"
        );
    }

    #[test]
    fn a_comment_on_a_file_s_name_is_on_the_file_as_a_whole() {
        use super::{Deco, Kind, patch_rows};
        let patch = |diff: &str| {
            crate::db::Patch::new("c".into(), None, None, "Bug 1 - t".into(), diff.into())
        };
        let p = patch(
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new\n",
        );
        let rows = patch_rows(&p, &[], 80, &Deco::default());
        let file = rows
            .iter()
            .find(|r| r.kind == Kind::File && r.path.as_deref() == Some("a.txt"))
            .unwrap();
        let key = file.key.clone().unwrap();
        assert_eq!(key, crate::diff::file_key(&crate::view::mode("c"), "a.txt"));
        assert!(
            crate::diff::is_file_key(&key)
                && file.kind.commentable()
                && crate::view::note_keys(&p).contains(&key)
        );
        assert!(!crate::diff::is_file_key(
            rows.iter()
                .find(|r| r.kind == Kind::Add)
                .unwrap()
                .key
                .as_ref()
                .unwrap()
        ));
        // The message's header has none: no comment goes on it.
        assert!(rows[0].kind == Kind::File && rows[0].key.is_none());
        // A comment on it: under its row, over its hunks.
        let n = crate::db::Note {
            change: "c".into(),
            id: key.clone(),
            line: key.clone(),
            file: "a.txt".into(),
            preview: "a.txt".into(),
            text: "Why this file?".into(),
            ..Default::default()
        };
        let rows = patch_rows(&p, &[&n], 80, &Deco::default());
        let at = rows
            .iter()
            .position(|r| r.note.as_deref() == Some(key.as_str()))
            .unwrap();
        assert_eq!(
            (rows[at - 1].kind, rows[at - 1].path.as_deref()),
            (Kind::File, Some("a.txt"))
        );
        // A version that no longer changes the file: gone, said as a whole.
        let p2 =
            patch("diff --git a/b.txt b/b.txt\n--- a/b.txt\n+++ b/b.txt\n@@ -1 +1 @@\n-x\n+y\n");
        let rows = patch_rows(&p2, &[&n], 80, &Deco::default());
        assert!(
            rows.iter().any(|r| r.text == "   a.txt, as a whole"),
            "{rows:#?}"
        );
    }

    #[test]
    fn a_comment_s_stream_is_under_its_turns_over_its_references() {
        use super::{Deco, comment_rows};
        use crate::thread::{Role, append_turn};
        // A comment with a reference attached, the agent's answer pointing
        // at lines, your reply; the agent at work on it.
        let n = crate::db::Note {
            change: "c".into(),
            id: "n".into(),
            text: append_turn(
                &append_turn(
                    "Same as @r1?",
                    Role::Agent,
                    "As @r2 shows.\n\n```refs\nr2 a.txt:2 @1\n```",
                    Some("answer"),
                ),
                Role::You,
                "Which one?",
                None,
            ),
            attached: vec![crate::refs::Attached {
                n: 1,
                to: crate::refs::To::Comment {
                    change: "c".into(),
                    id: "m".into(),
                },
            }],
            ..Default::default()
        };
        let mut deco = Deco::default();
        deco.streams.insert(
            "n".into(),
            vec!["Reading the patch.".into(), "$ git log".into()],
        );
        let rows = comment_rows(&n, 80, &deco);
        let at = |text: &str| {
            rows.iter()
                .position(|r| r.text.contains(text))
                .unwrap_or_else(|| panic!("no {text:?} in {rows:#?}"))
        };
        // Its turns, then the stream, then the references.
        assert!(
            at("Which one?") < at("⋯ Reading the patch.") && at("⋯ $ git log") < at("r1 ↗"),
            "{rows:#?}"
        );
        assert!(at("r1 ↗") < at("r2 ⇢"), "{rows:#?}");
        // Only the lines of the stream are marked so. The references are as
        // they were: the one attached points at a comment, and the agent's
        // is of the turn that attached it.
        let streams: Vec<&str> = rows
            .iter()
            .filter(|r| r.stream)
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(streams, ["     ⋯ Reading the patch.", "     ⋯ $ git log"]);
        assert!(
            rows.iter()
                .filter(|r| r.stream)
                .all(|r| !r.is_reference() && r.turn.is_none() && r.note.as_deref() == Some("n"))
        );
        let refs: Vec<(Option<usize>, bool, bool)> = rows
            .iter()
            .filter(|r| r.is_reference())
            .map(|r| (r.turn, r.points.is_some(), r.reference.is_some()))
            .collect();
        assert_eq!(refs, [(None, true, false), (Some(1), false, true)]);
        // Its last row is a reference's, as when the agent is not at work.
        let quiet = comment_rows(&n, 80, &Deco::default());
        assert_eq!(rows.last(), quiet.last());
        assert_eq!(rows.len(), quiet.len() + 2);
    }

    #[test]
    fn a_web_link_s_line_is_cut_to_the_pane_its_start_kept() {
        use super::{Deco, comment_rows};
        use crate::thread::{Role, append_turn};
        let long = format!("https://example.com/{}", "a/".repeat(40));
        // r1 attached, a link; the agent's reply attaches r2, a link too.
        let n = crate::db::Note {
            change: "c".into(),
            id: "n".into(),
            text: append_turn(
                "See @r1.",
                Role::Agent,
                "And @r2.\n\n```refs\nr2 https://example.com/b\n```",
                Some("answer"),
            ),
            attached: vec![crate::refs::Attached {
                n: 1,
                to: crate::refs::To::Link(long.clone()),
            }],
            ..Default::default()
        };
        let links = |width: usize| -> Vec<(String, Option<String>)> {
            comment_rows(&n, width, &Deco::default())
                .into_iter()
                .filter(|r| r.is_reference())
                .map(|r| (r.text, r.link))
                .collect()
        };
        // Cut to the pane, its start kept; the row holds it whole still, for
        // Enter to show.
        let start: String = format!("r1 ⇗ {long}").chars().take(60 - 9 - 1).collect();
        assert_eq!(
            links(60),
            [
                (format!("     ▎   {start}…"), Some(long.clone())),
                (
                    "     ▎   r2 ⇗ https://example.com/b".to_string(),
                    Some("https://example.com/b".to_string())
                ),
            ]
        );
        assert!(
            links(60)
                .iter()
                .all(|(text, _)| text.chars().count() == 60 || text.ends_with("/b"))
        );
        // Wide enough, whole.
        assert_eq!(links(200)[0].0, format!("     ▎   r1 ⇗ {long}"));
    }

    #[test]
    fn a_row_of_a_comment_s_text_has_the_line_it_draws_when_that_is_prose() {
        use super::{Deco, comment_rows};
        use crate::thread::{Role, append_turn};
        let line = "See https://example.com/a for why, as it says at some length.";
        let n = crate::db::Note {
            change: "c".into(),
            id: "n".into(),
            text: append_turn(
                "Why so loud?",
                Role::Agent,
                &format!("{line}\n```\nhttps://example.com/code\n```"),
                Some("answer"),
            ),
            ..Default::default()
        };
        let rows = comment_rows(&n, 40, &Deco::default());
        let of = |text: &str| {
            rows.iter()
                .find(|r| r.text.contains(text))
                .unwrap_or_else(|| panic!("no {text:?} in {rows:#?}"))
                .prose
                .clone()
        };
        // Each piece of a line folded: the whole line, as it is written.
        assert_eq!(of("Why so loud?").as_deref(), Some("Why so loud?"));
        assert_eq!(
            (
                of("See https://example.com/a").as_deref(),
                of("why, as it says").as_deref()
            ),
            (Some(line), Some(line))
        );
        assert_eq!(
            rows.iter()
                .filter(|r| r.prose.as_deref() == Some(line))
                .count(),
            2,
            "{rows:#?}"
        );
        // A line of a code block, the comment's head, who said each turn:
        // none.
        assert_eq!(of("https://example.com/code"), None);
        assert!(
            rows.iter()
                .filter(|r| r.head || r.who)
                .all(|r| r.prose.is_none()),
            "{rows:#?}"
        );
        // Collapsed: the first line it says, when that is prose.
        let mut deco = Deco::default();
        deco.collapsed.insert("n".into());
        assert_eq!(
            comment_rows(&n, 40, &deco)[0].prose.as_deref(),
            Some("Why so loud?")
        );
        let code = crate::db::Note {
            text: "```\nhttps://example.com/code\n```".into(),
            ..n.clone()
        };
        assert_eq!(comment_rows(&code, 40, &deco)[0].prose, None);
    }

    /// A patch changing f.txt, of 20 lines, at its lines 2 and 18: two
    /// hunks, lines 6 to 14 in none, line 8 long; a comment on the line
    /// added in the first hunk. The files before and after it, and the
    /// comment.
    fn whole_patch() -> (crate::db::Patch, crate::whole::Files, crate::db::Note) {
        let old: Vec<String> = (1..=20)
            .map(|n| {
                if n == 8 {
                    format!("l8 {}", "x".repeat(100))
                } else {
                    format!("l{n}")
                }
            })
            .collect();
        let mut new = old.clone();
        new[1] = "L2".into();
        new[17] = "L18".into();
        let diff = "diff --git a/f.txt b/f.txt\nindex 1..2 100644\n--- a/f.txt\n+++ b/f.txt\n\
@@ -1,5 +1,5 @@\n l1\n-l2\n+L2\n l3\n l4\n l5\n@@ -15,6 +15,6 @@\n l15\n l16\n l17\n-l18\n+L18\n l19\n l20\n";
        let p = crate::db::Patch::new("c".into(), None, None, "t".into(), diff.into());
        let files = crate::whole::Files::from([(
            "f.txt".to_string(),
            crate::check::Sides {
                old: Some(old),
                new: Some(new),
            },
        )]);
        let key = crate::diff::parse_diff(diff, &crate::view::mode("c"))[0].hunks[0].lines[2]
            .key
            .clone();
        let n = crate::db::Note {
            change: "c".into(),
            id: "n".into(),
            line: key,
            text: "Why so loud?".into(),
            ..Default::default()
        };
        (p, files, n)
    }

    #[test]
    fn each_file_whole_keeps_the_rows_of_its_hunks_lines_and_puts_the_others_between() {
        use super::{Deco, Kind, patch_rows};
        let (p, files, n) = whole_patch();
        let hunks = patch_rows(&p, &[&n], 80, &Deco::default());
        let whole = patch_rows(
            &p,
            &[&n],
            80,
            &Deco {
                whole: Some(Ok(std::sync::Arc::new(files))),
                ..Default::default()
            },
        );
        // No hunk's header; the lines of the hunks, and the comment under its
        // line, the very rows the hunks have.
        assert!(whole.iter().all(|r| r.kind != Kind::Hunk), "{whole:#?}");
        // Their context lines, the file read, also keyed as lines in no hunk.
        let mine: Vec<super::Row> = hunks
            .iter()
            .filter(|r| r.kind != Kind::Hunk)
            .cloned()
            .collect();
        let theirs: Vec<super::Row> = whole
            .iter()
            .filter(|r| !r.outside)
            .map(|r| super::Row {
                also: None,
                ..r.clone()
            })
            .collect();
        assert_eq!(mine, theirs);
        let also = |text: &str| {
            whole
                .iter()
                .find(|r| r.text == text)
                .and_then(|r| r.also.clone())
        };
        assert_eq!(
            also(" l3"),
            Some(crate::diff::file_line_key(
                &crate::view::mode("c"),
                "f.txt",
                "l3",
                0
            ))
        );
        assert_eq!(also("+L2"), None, "a changed line has its own key alone");
        // Between them, lines 6 to 14, in no hunk: keyed by the file's
        // lines, in no hunk, the line's number.
        let outside: Vec<(Option<usize>, Option<String>)> = whole
            .iter()
            .filter(|r| r.outside && !r.cont)
            .map(|r| (r.new_no, r.key.clone().filter(|_| r.hunk.is_none())))
            .collect();
        let keys = crate::diff::file_line_keys(
            &crate::view::mode("c"),
            "f.txt",
            &whole_patch().1["f.txt"].new.clone().unwrap(),
        );
        assert_eq!(
            outside,
            (6..=14)
                .map(|n| (Some(n), Some(keys[n - 1].clone())))
                .collect::<Vec<_>>()
        );
        // The long one folded, as the hunks' lines are.
        assert!(
            whole
                .iter()
                .any(|r| r.outside && r.cont && r.new_no == Some(8)),
            "{whole:#?}"
        );
    }

    #[test]
    fn a_comment_on_a_line_in_no_hunk_shows_in_a_hunk_of_its_own_with_the_hunks() {
        use super::{Deco, Kind, patch_rows};
        let (p, files, _) = whole_patch();
        let m = crate::view::mode("c");
        let keys = crate::diff::file_line_keys(&m, "f.txt", files["f.txt"].new.as_ref().unwrap());
        let on = |id: &str, n: usize| crate::db::Note {
            change: "c".into(),
            id: id.into(),
            line: keys[n - 1].clone(),
            file: "f.txt".into(),
            text: "Hm.".into(),
            ..Default::default()
        };
        let (ten, three) = (on("ten", 10), on("three", 3));
        let gone = crate::db::Note {
            line: crate::diff::file_line_key(&m, "f.txt", "no such line", 0),
            ..on("gone", 1)
        };
        let around = Deco {
            around: Some(Ok(std::sync::Arc::new(files))),
            ..Default::default()
        };
        let rows = patch_rows(&p, &[&ten, &three, &gone], 80, &around);
        let at = |text: &str| {
            rows.iter()
                .position(|r| r.text == text && r.note.is_none())
                .unwrap_or_else(|| panic!("{text}: {rows:#?}"))
        };
        // Its hunk: a header as git writes one, three lines each side, in no
        // hunk of the patch, drawn dim, keyed; the comment under its line.
        let h = at("@@ -7,7 +7,7 @@ l6");
        assert_eq!(
            (rows[h].kind, rows[h].hunk.clone(), rows[h].new_no),
            (Kind::Hunk, None, Some(7))
        );
        let lines: Vec<&str> = rows[h + 1..]
            .iter()
            .filter(|r| r.note.is_none() && !r.cont)
            .take(7)
            .map(|r| r.text.as_str())
            .collect();
        assert!(
            lines[0] == " l7" && lines[1].starts_with(" l8 x"),
            "{lines:?}"
        );
        let ten_at = at(" l10");
        assert!(
            rows[ten_at].outside
                && rows[ten_at].key.as_ref() == Some(&keys[9])
                && rows[ten_at].kind.commentable()
        );
        assert_eq!(
            rows[ten_at + 1].note.as_deref(),
            Some("ten"),
            "under its line"
        );
        assert!(rows[at(" l13")].outside);
        assert!(
            rows.iter().all(|r| r.text != " l14" && r.text != " l6"),
            "no more than three lines each side"
        );
        // On a line in a hunk: under it, by the key it also has.
        let three_at = at(" l3");
        assert_eq!(rows[three_at + 1].note.as_deref(), Some("three"));
        // A line the file no longer has: with those whose line is gone.
        let heading = at("comments on lines this version does not have");
        assert!(
            rows[heading..]
                .iter()
                .any(|r| r.note.as_deref() == Some("gone"))
        );
        assert!(
            rows[..heading]
                .iter()
                .all(|r| r.note.as_deref() != Some("gone"))
        );
        // The file not read yet: each under the file's name, saying so; its
        // hunks as the diff has them.
        let rows = patch_rows(&p, &[&ten], 80, &Deco::default());
        let name = rows
            .iter()
            .position(|r| r.kind == Kind::File && r.path.as_deref() == Some("f.txt"))
            .unwrap();
        let said = rows
            .iter()
            .position(|r| r.text.contains("on its line once the file is read"))
            .unwrap();
        assert!(
            said > name && rows[name..said].iter().all(|r| r.kind != Kind::Hunk),
            "under the file's name: {rows:#?}"
        );
        assert_eq!(rows[said + 1].note.as_deref(), Some("ten"));
        assert!(rows.iter().all(|r| !r.outside));
        assert!(!rows.iter().any(|r| r.text.starts_with("comments on lines")));
        // Or unreadable: said so.
        let rows = patch_rows(
            &p,
            &[&ten],
            80,
            &Deco {
                around: Some(Err("no base".into())),
                ..Default::default()
            },
        );
        assert!(
            rows.iter()
                .any(|r| r.text.contains("which could not be read")),
            "{rows:#?}"
        );
    }

    #[test]
    fn a_file_too_long_to_show_whole_has_no_line_in_no_hunk_to_comment_on() {
        use super::{Deco, patch_rows};
        let n = crate::whole::MOST_LINES + 1;
        let old: Vec<String> = (1..=n).map(|k| format!("l{k}")).collect();
        let mut new = old.clone();
        new[1] = "L2".into();
        let diff = "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1,5 +1,5 @@\n l1\n-l2\n+L2\n l3\n l4\n l5\n";
        let p = crate::db::Patch::new("c".into(), None, None, "t".into(), diff.into());
        let files = crate::whole::Files::from([(
            "f.txt".to_string(),
            crate::check::Sides {
                old: Some(old),
                new: Some(new),
            },
        )]);
        let rows = patch_rows(
            &p,
            &[],
            80,
            &Deco {
                whole: Some(Ok(std::sync::Arc::new(files))),
                ..Default::default()
            },
        );
        assert!(
            rows.iter().any(|r| r
                .text
                .contains("more than the 20000 a file shown whole may have")),
            "{rows:#?}"
        );
        assert!(
            rows.iter().all(|r| !r.outside),
            "its hunks alone: no line in no hunk to write on"
        );
    }

    #[test]
    fn a_row_is_found_again_whole_or_in_hunks_and_a_line_in_no_hunk_as_the_closest_in_one() {
        use super::{Deco, Kind, Moved, find, patch_rows, place};
        let (p, files, n) = whole_patch();
        let whole_deco = Deco {
            whole: Some(Ok(std::sync::Arc::new(files))),
            ..Default::default()
        };
        let hunks = patch_rows(&p, &[&n], 80, &Deco::default());
        let whole = patch_rows(&p, &[&n], 80, &whole_deco);
        // Each row of the hunks found again whole, on itself; a hunk's header
        // on its first line. And back.
        for i in 0..hunks.len() {
            let (j, moved) = find(&whole, &place(&hunks, i));
            assert_eq!(moved, None, "{i}");
            match hunks[i].kind {
                Kind::Hunk => assert_eq!(
                    whole[j].diff_at,
                    hunks[i].diff_at.map(|d| d + 1),
                    "{i}: {}",
                    hunks[i].text
                ),
                _ => {
                    assert_eq!(
                        super::Row {
                            also: None,
                            ..whole[j].clone()
                        },
                        hunks[i],
                        "{i}"
                    );
                    assert_eq!(find(&hunks, &place(&whole, j)), (i, None), "{i}, back");
                }
            }
        }
        // A line in no hunk, as the hunks: the closest line in one, ties above.
        let at = |text: &str| whole.iter().position(|r| r.text == text).unwrap();
        let (i, moved) = find(&hunks, &place(&whole, at(" l10")));
        assert_eq!(
            (hunks[i].text.as_str(), moved),
            (
                " l5",
                Some(Moved {
                    path: "f.txt".into(),
                    line: 10,
                    to: Some(5)
                })
            )
        );
        let (i, moved) = find(&hunks, &place(&whole, at(" l11")));
        assert_eq!(
            (hunks[i].text.as_str(), moved.and_then(|m| m.to)),
            (" l15", Some(15))
        );
        let (i, moved) = find(&hunks, &place(&whole, at(" l6")));
        assert_eq!(
            (hunks[i].text.as_str(), moved.and_then(|m| m.to)),
            (" l5", Some(5))
        );
        // Folded otherwise, the same piece of the same line; a comment's row,
        // the same row of its turn.
        let narrow = patch_rows(&p, &[&n], 40, &whole_deco);
        let piece = whole
            .iter()
            .position(|r| r.outside && r.cont && r.new_no == Some(8))
            .unwrap();
        let (j, moved) = find(&narrow, &place(&whole, piece));
        assert!(
            moved.is_none() && narrow[j].cont && narrow[j].new_no == Some(8) && !narrow[j - 1].cont,
            "{:?}",
            narrow[j]
        );
        let said = whole
            .iter()
            .position(|r| r.text.ends_with("Why so loud?"))
            .unwrap();
        let (j, _) = find(&narrow, &place(&whole, said));
        assert!(narrow[j].text.ends_with("Why so loud?"), "{:?}", narrow[j]);
    }

    #[test]
    fn a_row_is_found_again_as_comments_go_a_comment_s_on_its_line_else_on_the_closest_row() {
        use super::{Deco, Kind, Row, again, patch_rows};
        let (p, _, n) = whole_patch();
        // Two comments on lines this version does not have, under the rows
        // saying which, after the patch's files.
        let gone = |id: &str, said: &str| crate::db::Note {
            change: "c".into(),
            id: id.into(),
            line: format!("no such line {id}"),
            file: "f.txt".into(),
            preview: format!("was {id}"),
            text: said.into(),
            ..Default::default()
        };
        let (g1, g2) = (gone("g1", "First."), gone("g2", "Second."));
        let rows = |notes: &[&crate::db::Note]| patch_rows(&p, notes, 80, &Deco::default());
        let at = |rows: &[Row], text: &str| {
            rows.iter()
                .position(|r| r.text.ends_with(text))
                .unwrap_or_else(|| panic!("no {text:?}"))
        };
        let all = rows(&[&n, &g1, &g2]);
        let header = "comments on lines this version does not have";
        // The comment on L2 closed, the cursor on any of its rows: on L2. On
        // a row of another comment, or under it: there still.
        let no_n = rows(&[&g1, &g2]);
        let n_rows: Vec<usize> = (0..all.len())
            .filter(|&i| all[i].note.as_deref() == Some("n"))
            .collect();
        assert_eq!(n_rows.len(), 3);
        for i in n_rows {
            assert_eq!(
                no_n[again(&all, i, &no_n).0].text,
                "+L2",
                "{:?}",
                all[i].text
            );
        }
        for text in [" l3", " l20", header, "   f.txt: was g1", "Second."] {
            assert_eq!(
                again(&all, at(&all, text), &no_n).0,
                at(&no_n, text),
                "{text:?}"
            );
        }
        // The second closed, on its turn or on the row saying where it was:
        // its line is gone too, so the closest row, over them, the first's
        // last.
        let no_g2 = rows(&[&n, &g1]);
        for text in ["Second.", "   f.txt: was g2"] {
            assert_eq!(
                again(&all, at(&all, text), &no_g2).0,
                at(&no_g2, "First."),
                "{text:?}"
            );
        }
        // The first closed: on the second's turn, on the header, there still.
        let no_g1 = rows(&[&n, &g2]);
        for text in ["Second.", "   f.txt: was g2", header] {
            assert_eq!(
                again(&all, at(&all, text), &no_g1).0,
                at(&no_g1, text),
                "{text:?}"
            );
        }
        // Both closed, on the header, gone with them: the row over it, the
        // last there is.
        let neither = rows(&[&n]);
        let i = again(&all, at(&all, header), &neither).0;
        assert_eq!((i, neither[i].kind), (neither.len() - 1, Kind::Blank));
    }

    #[test]
    fn a_file_too_long_and_one_past_what_a_patch_shows_whole_are_shown_as_their_hunks_a_note_saying_so()
     {
        use super::{Deco, Kind, Row, patch_rows};
        use crate::whole::{MOST_IN_PATCH, MOST_LINES};
        // Files of `n` lines, each changed at its line 1: one too long; then
        // three of a third of what a patch shows whole, and a line more, two
        // of which fit in it, the third not; and a short one.
        let mut diff = String::new();
        let mut files = crate::whole::Files::new();
        let third = MOST_IN_PATCH / 3 + 1;
        let sizes = [
            ("long.txt", MOST_LINES + 1),
            ("a.txt", third),
            ("b.txt", third),
            ("c.txt", third),
            ("d.txt", 20),
        ];
        for (name, n) in sizes {
            let old: Vec<String> = (1..=n).map(|k| k.to_string()).collect();
            let mut new = old.clone();
            new[0] = "ONE".into();
            diff += &format!(
                "diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1,4 +1,4 @@\n-1\n+ONE\n 2\n 3\n 4\n"
            );
            files.insert(
                name.to_string(),
                crate::check::Sides {
                    old: Some(old),
                    new: Some(new),
                },
            );
        }
        let p = crate::db::Patch::new("c".into(), None, None, "t".into(), diff);
        let rows = patch_rows(
            &p,
            &[],
            80,
            &Deco {
                whole: Some(Ok(std::sync::Arc::new(files))),
                ..Default::default()
            },
        );
        let file = |name: &str| -> Vec<&Row> {
            let at = rows
                .iter()
                .position(|r| r.kind == Kind::File && r.path.as_deref() == Some(name))
                .unwrap();
            rows[at + 1..]
                .iter()
                .take_while(|r| r.kind != Kind::Blank)
                .collect()
        };
        // What is said over a file not shown whole, its pieces joined.
        let said = |rows: &[&Row]| -> String {
            rows.iter()
                .take_while(|r| r.kind == Kind::Meta)
                .map(|r| r.text.trim())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let hunks = |rows: &[&Row]| {
            rows.iter().any(|r| r.kind == Kind::Hunk) && !rows.iter().any(|r| r.outside)
        };
        let long = file("long.txt");
        let more = format!(
            "This file has {} lines, more than the {MOST_LINES} a file shown whole may have, so here are its hunks.",
            MOST_LINES + 1
        );
        assert_eq!((said(&long), hunks(&long)), (more, true));
        // The next two whole, as much as the patch shows whole; past it, the
        // third as its hunks; the last, short, whole again.
        for name in ["a.txt", "b.txt", "d.txt"] {
            let f = file(name);
            assert!(
                said(&f).is_empty() && !f.iter().any(|r| r.kind == Kind::Hunk),
                "{name}"
            );
        }
        let c = file("c.txt");
        let past = format!(
            "With this file, the patch would show more than {MOST_IN_PATCH} lines whole, so here are its hunks."
        );
        assert_eq!((said(&c), hunks(&c)), (past, true));
    }

    #[test]
    fn side_by_side_a_line_folded_is_paired_as_one() {
        use super::{Kind, Row, split_lines};
        let r = |kind: Kind, cont: bool| Row {
            kind,
            cont,
            ..Default::default()
        };
        // Two lines removed, the first in three pieces; two added.
        let rows = vec![
            r(Kind::Del, false),
            r(Kind::Del, true),
            r(Kind::Del, true),
            r(Kind::Del, false),
            r(Kind::Add, false),
            r(Kind::Add, false),
        ];
        let (lines, _) = split_lines(&rows);
        let pairs: Vec<(Option<usize>, Option<usize>)> =
            lines.iter().map(|l| (l.left, l.right)).collect();
        assert_eq!(
            pairs,
            [
                (Some(0), Some(4)),
                (Some(1), None),
                (Some(2), None),
                (Some(3), Some(5))
            ]
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SplitLine {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub span: Option<usize>,
}

/// Pairs unified rows into side-by-side lines: a removal run and the
/// addition run after it zipped into replacement pairs, line by line, the
/// pieces of a line folded beside the other's, the fewer padded. Returns
/// the lines and a row -> line index.
pub fn split_lines(rows: &[Row]) -> (Vec<SplitLine>, HashMap<usize, usize>) {
    let mut lines = Vec::new();
    let mut i = 0;
    // The run of `kind` from `i` on, a line each: its rows, its pieces.
    let run = |kind: Kind, i: &mut usize| {
        let mut out: Vec<Vec<usize>> = Vec::new();
        while *i < rows.len() && rows[*i].kind == kind {
            match out.last_mut() {
                Some(l) if rows[*i].cont => l.push(*i),
                _ => out.push(vec![*i]),
            }
            *i += 1;
        }
        out
    };
    while i < rows.len() {
        if matches!(rows[i].kind, Kind::Add | Kind::Del) {
            let dels = run(Kind::Del, &mut i);
            let adds = run(Kind::Add, &mut i);
            for n in 0..dels.len().max(adds.len()) {
                let (l, r) = (
                    dels.get(n).map_or(&[][..], Vec::as_slice),
                    adds.get(n).map_or(&[][..], Vec::as_slice),
                );
                for k in 0..l.len().max(r.len()) {
                    lines.push(SplitLine {
                        left: l.get(k).copied(),
                        right: r.get(k).copied(),
                        span: None,
                    });
                }
            }
            continue;
        }
        if rows[i].kind == Kind::Ctx {
            lines.push(SplitLine {
                left: Some(i),
                right: Some(i),
                span: None,
            });
        } else {
            lines.push(SplitLine {
                span: Some(i),
                ..Default::default()
            });
        }
        i += 1;
    }
    let mut index = HashMap::new();
    for (n, line) in lines.iter().enumerate() {
        for idx in [line.span, line.left, line.right].into_iter().flatten() {
            index.entry(idx).or_insert(n);
        }
    }
    (lines, index)
}

/// The row a split line's cursor addresses: the new side where there is one.
pub fn split_row(line: &SplitLine) -> usize {
    line.span.or(line.right).or(line.left).unwrap_or(0)
}

/// Where a row of a patch, or of the stack, is, to find it again in their
/// rows built again: otherwise, as the patch's hunks or each file whole,
/// folded to another width; or as comments come, go and change. The same
/// piece of the same line, the same row of the same comment.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// Row `k` of comment `id`'s rows that are what `part` says
    /// (`note_part`).
    Note {
        id: String,
        part: (bool, bool, Option<usize>),
        k: usize,
    },
    /// Piece `piece` of line `at` of the message.
    Msg {
        at: usize,
        piece: usize,
    },
    /// Piece `piece` of the row that is line `at` of the diff: a line of a
    /// hunk, a hunk's header, a file's name or a line of its header.
    Diff {
        at: usize,
        piece: usize,
    },
    /// Piece `piece` of line `new_no` of file `path`, which is in no hunk.
    Outside {
        path: String,
        new_no: usize,
        piece: usize,
    },
    /// Piece `piece` of the first line drawn with key `key`, of a stack
    /// diff to a commit (`commit_rows`), however it is drawn.
    Keyed {
        key: String,
        piece: usize,
    },
    /// The message's header, the first row; the first row of the stack's.
    Message,
    /// Row `k` of the Phabricator line over the message, from 0: the line,
    /// then its pieces folded.
    Phab(usize),
    /// `k` rows over the row at a place, or under it, being at none of its
    /// own: an empty row, what is said of a file not shown whole, the row
    /// leading a comment (`lead`), a line of the stack's header. Under it,
    /// the rows of comments and those leading them are not counted, as
    /// they come and go.
    Over(Box<Place>, usize),
    Under(Box<Place>, usize),
}

/// What a row of a comment is, of all its rows: a reference's line, a line
/// of the agent's stream, a row of turn `turn` (None: its first rows, over
/// its turns).
fn note_part(r: &Row) -> (bool, bool, Option<usize>) {
    match r.is_reference() {
        true => (true, false, None),
        false => (false, r.stream, if r.stream { None } else { r.turn }),
    }
}

/// Where the rows that are `part` come among a comment's rows: its first
/// rows, its turns in order, the agent's stream, its references.
fn part_order(part: (bool, bool, Option<usize>)) -> (u8, usize) {
    match part {
        (true, ..) => (3, 0),
        (_, true, _) => (2, 0),
        (_, _, Some(turn)) => (1, turn),
        _ => (0, 0),
    }
}

/// Whether row `r` is at a place of its own.
fn placed(r: &Row) -> bool {
    (r.drawn.is_some() && r.key.is_some())
        || r.note.is_some()
        || r.msg_at.is_some()
        || r.diff_at.is_some()
        || r.outside
        || r.phab
        || (r.kind == Kind::File && r.path.as_deref() == Some(MSG_PATH))
}

/// Whether row `i` of `rows` leads the comment under it, saying what it is
/// about: the line no longer there that a comment was on, the record of
/// the history a comment of the stack is about. It goes with the comment.
fn lead(rows: &[Row], i: usize) -> bool {
    rows[i].kind == Kind::Meta
        && !placed(&rows[i])
        && rows.get(i + 1).is_some_and(|r| r.head && r.note.is_some())
}

/// Whether row `i` of `rows` stays as comments come and go: none of their
/// rows, nor one leading them.
fn stays(rows: &[Row], i: usize) -> bool {
    rows[i].note.is_none() && !lead(rows, i)
}

/// Where row `i` of `rows` is.
pub fn place(rows: &[Row], i: usize) -> Place {
    let Some(r) = rows.get(i) else {
        return Place::Message;
    };
    // Which piece of its line it is: those after the first go on it.
    let piece = rows[..=i].iter().rev().take_while(|r| r.cont).count();
    if let Some(id) = &r.note {
        let part = note_part(r);
        let k = rows[..i]
            .iter()
            .filter(|x| x.note.as_ref() == Some(id) && note_part(x) == part)
            .count();
        return Place::Note {
            id: id.clone(),
            part,
            k,
        };
    }
    if let Some(at) = r.msg_at {
        return Place::Msg { at, piece };
    }
    if let Some(at) = r.diff_at {
        return Place::Diff { at, piece };
    }
    if r.outside {
        return Place::Outside {
            path: r.path.clone().unwrap_or_default(),
            new_no: r.new_no.unwrap_or(0),
            piece,
        };
    }
    if r.phab {
        return Place::Phab(rows[..i].iter().filter(|x| x.phab).count());
    }
    if let (Some(_), Some(key)) = (&r.drawn, &r.key) {
        let first = rows[..=i]
            .iter()
            .rposition(|x| x.key.as_ref() == Some(key) && !x.cont)
            .unwrap_or(i);
        return Place::Keyed {
            key: key.clone(),
            piece: i - first,
        };
    }
    if placed(r) {
        return Place::Message;
    }
    // Leading a comment: over it.
    if lead(rows, i) {
        return Place::Over(Box::new(place(rows, i + 1)), 1);
    }
    // By the next row at a place of its own when it is no comment's (and
    // no comment is between them, then); else by the row before at a place
    // of its own that is no comment's, or else by the first row, the rows
    // of the comments between not counted.
    if let Some(j) = (i + 1..rows.len()).find(|&j| placed(&rows[j]))
        && rows[j].note.is_none()
    {
        return Place::Over(Box::new(place(rows, j)), j - i);
    }
    let (at, from) = match (0..i)
        .rev()
        .find(|&j| placed(&rows[j]) && rows[j].note.is_none())
    {
        Some(j) => (place(rows, j), j),
        None => (Place::Message, 0),
    };
    Place::Under(
        Box::new(at),
        (from + 1..=i).filter(|&j| stays(rows, j)).count(),
    )
}

/// A line in no hunk, found in the rows of the patch's hunks as the line
/// closest to it that is in one: its file and its number, and the number
/// of the line found (None: the file has no hunk, and its name is found).
#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    pub path: String,
    pub line: usize,
    pub to: Option<usize>,
}

/// The row of `rows` at `at`: the same piece of the same line, the same row
/// of the same comment, or as near it as they have. A line in no hunk, in
/// the rows of the hunks, is the closest line of its file that is in one,
/// by their numbers, ties going to the line above; then where it was is
/// said too. With nothing there (a comment gone), the first row.
pub fn find(rows: &[Row], at: &Place) -> (usize, Option<Moved>) {
    let (i, moved) = found(rows, at).unwrap_or((0, None));
    (i.min(rows.len().saturating_sub(1)), moved)
}

/// The row of `rows` at `at`, as `find` says, if they have what it is at.
pub fn found(rows: &[Row], at: &Place) -> Option<(usize, Option<Moved>)> {
    // Piece `piece` of the line whose first row is `i`, or its last.
    let piece_of =
        |i: usize, piece: usize| i + piece.min(rows[i + 1..].iter().take_while(|r| r.cont).count());
    let i = match at {
        Place::Note { id, part, k } => {
            let mine: Vec<usize> = (0..rows.len())
                .filter(|&j| rows[j].note.as_ref() == Some(id))
                .collect();
            let same: Vec<usize> = mine
                .iter()
                .copied()
                .filter(|&j| note_part(&rows[j]) == *part)
                .collect();
            // Those rows gone (its stream, as the agent is done; a turn,
            // being written again): the comment's row over where they were,
            // or its first.
            let over = || {
                mine.iter()
                    .rev()
                    .copied()
                    .find(|&j| part_order(note_part(&rows[j])) < part_order(*part))
            };
            same.get(*k)
                .or(same.last())
                .copied()
                .or_else(over)
                .or(mine.first().copied())?
        }
        Place::Msg { at, piece } => piece_of(
            rows.iter()
                .position(|r| r.msg_at == Some(*at) && r.note.is_none())?,
            *piece,
        ),
        Place::Diff { at, piece } => match rows
            .iter()
            .position(|r| r.diff_at == Some(*at) && r.note.is_none())
        {
            Some(i) => piece_of(i, *piece),
            // A hunk's header, the file whole: the line after it.
            None => rows
                .iter()
                .position(|r| r.note.is_none() && r.diff_at.is_some_and(|d| d > *at))?,
        },
        Place::Outside {
            path,
            new_no,
            piece,
        } => {
            let of =
                |r: &Row| r.path.as_deref() == Some(path.as_str()) && r.note.is_none() && !r.cont;
            if let Some(i) = rows
                .iter()
                .position(|r| of(r) && r.outside && r.new_no == Some(*new_no))
            {
                piece_of(i, *piece)
            } else {
                let near = (0..rows.len())
                    .filter(|&j| {
                        of(&rows[j])
                            && !rows[j].outside
                            && rows[j].hunk.is_some()
                            && matches!(rows[j].kind, Kind::Add | Kind::Del | Kind::Ctx)
                    })
                    .min_by_key(|&j| {
                        (
                            rows[j].new_no.map_or(usize::MAX, |n| n.abs_diff(*new_no)),
                            j,
                        )
                    });
                let name = || {
                    rows.iter().position(|r| {
                        r.kind == Kind::File && r.path.as_deref() == Some(path.as_str())
                    })
                };
                let moved = Moved {
                    path: path.clone(),
                    line: *new_no,
                    to: near.and_then(|j| rows[j].new_no),
                };
                return Some((near.or_else(name).unwrap_or(0), Some(moved)));
            }
        }
        Place::Keyed { key, piece } => piece_of(
            rows.iter().position(|r| {
                r.drawn.is_some() && r.key.as_ref() == Some(key) && r.note.is_none()
            })?,
            *piece,
        ),
        // The stack's rows have no message: their first row.
        Place::Message => rows
            .iter()
            .position(|r| r.kind == Kind::File && r.path.as_deref() == Some(MSG_PATH))
            .unwrap_or(0),
        // What differs hidden again: the line's last row.
        Place::Phab(k) => {
            let all: Vec<usize> = (0..rows.len()).filter(|&j| rows[j].phab).collect();
            all.get(*k).or(all.last()).copied()?
        }
        Place::Over(p, k) => found(rows, p)?.0.saturating_sub(*k),
        // As far down as there are rows.
        Place::Under(p, k) => {
            let mut i = found(rows, p)?.0;
            for _ in 0..*k {
                match (i + 1..rows.len()).find(|&j| stays(rows, j)) {
                    Some(j) => i = j,
                    None => break,
                }
            }
            i
        }
    };
    Some((i, None))
}

/// Row `i` of `was`, in `rows`: the rows of the same patch or stack built
/// again, otherwise or as comments came, went and changed. What it was on
/// (`find`); with that gone (a comment closed, hidden or moved away), the
/// closest row of `was` still there (`near`): for a row of a comment, the
/// line the comment was on.
pub fn again(was: &[Row], i: usize, rows: &[Row]) -> (usize, Option<Moved>) {
    let last = rows.len().saturating_sub(1);
    std::iter::once(i)
        .chain(near(was, i))
        .find_map(|j| found(rows, &place(was, j)))
        .map_or((0, None), |(j, moved)| (j.min(last), moved))
}

/// The rows of `rows` to go to once row `i` is gone, the closest first.
/// For a row of a comment, or the one leading it, the line the comment is
/// on: its line of code or of the message, the file's name, the patch's
/// title. Then, as for any row gone, those over what went with it (the
/// comment's rows and the row leading them, else the row alone), the
/// nearest first, then those under it.
pub fn near(rows: &[Row], i: usize) -> impl Iterator<Item = usize> + use<> {
    let (mut start, mut end) = (i.min(rows.len()), (i + 1).min(rows.len()));
    let id = match rows.get(i) {
        Some(r) if r.note.is_some() => r.note.clone(),
        Some(_) if lead(rows, i) => rows[i + 1].note.clone(),
        _ => None,
    };
    if let Some(id) = &id {
        while start > 0 && rows[start - 1].note.as_ref() == Some(id) {
            start -= 1;
        }
        if start > 0 && lead(rows, start - 1) {
            start -= 1;
        }
        while end < rows.len() && rows[end].note.as_ref() == Some(id) {
            end += 1;
        }
    }
    // Its line: over the comments on it, at a place of its own.
    let line = id
        .and_then(|_| (0..start).rev().find(|&j| rows[j].note.is_none()))
        .filter(|&j| placed(&rows[j]));
    line.into_iter()
        .chain((0..start).rev())
        .chain(end..rows.len())
}
