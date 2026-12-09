//! The editor: the current stack's patches on the left, under a header that
//! is the stack's own place; in the middle, the selected patch (unified or
//! side by side, or unified in each half of the middle split in two,
//! comments under their lines) or, from the header, the stack as a whole;
//! on the right, the comments of what the middle shows, under a
//! header of their own, when there are any. Every change is appended to the
//! database; claude's asks run on their own and what they did shows up when
//! it lands.
//!
//! The keys are few: the arrows move (← on the patches lists the files of
//! the patch picked under it, to jump to, then hides the patches; → on the
//! comments makes them compact, then hides them), enter does what is to be
//! done where the cursor is, space is the menu of all that can be done
//! there (on the Phabricator line over a patch's message, what differs from
//! Phabricator, on a screen of its own, enter being the menu there), `?`
//! says what that is, and esc goes back. Delete (Backspace too)
//! and `o` are the shortcuts: Delete the menu's item that closes, drops,
//! stops or rejects what the cursor is on, asking first as that item does;
//! `o`, on a line of a commit message, its item that opens the line's link
//! in the browser, or the menu of them when the line has several. Nothing
//! else is: what the menu does, only the menu does. Comments are written in
//! an editor inline where they will show, and sent to claude from the
//! dialog their menu opens, which sets how the agent is asked each time.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::ask::{self, Scope};
use crate::db::{
    Db, Effort, Model, Note, Patch, Result, RunState, Stack, Way, err, local_time, short_id,
    stack_change,
};
use crate::editor::{Editor, Op};
use crate::ops::{self, edit_text, strip_comments};
use crate::paint::{color, fit, on_cursor, put, put_parts, window, wrap};
use crate::panes::{Compact, Panes, Scroll, pane_streams, spans};
use crate::reading::{Blocks, Finder, Reading, Target as Block};
#[cfg(feature = "moz-phab")]
use crate::review;
use crate::rows::{
    BAR, By, Deco, Kind, Row, by_of, patch_rows, split_lines, split_row, stack_rows,
};
use crate::thread::{
    REWIND_SAYS, Role, Turn, all_turns, append_turn, edit_turn, last_mine, last_mine_at,
    last_reply_way, last_role, replace_last_turn, rewind_from, rewound_lines, thread_turns,
    without_written,
};
use crate::tree;
use crate::view::{MSG_PATH, note_keys, title_key};

pub mod ask_dialog;
pub use ask_dialog::{AskDialog, AskOf, Button, Permission};
pub mod banner;
pub use banner::BannerLine;
pub mod bug_dialog;
pub use bug_dialog::BugDialog;
mod change;
mod compared;
pub mod configure;
pub use configure::{Column, Configuring, Host, Tested};
pub mod finding;
pub use finding::Find;
mod head_interdiff;
pub mod head_why;
pub use head_why::HeadWhy;
mod interdiffs;
pub use crate::config::{InterLayout, InterLines};
pub mod notices;
pub use notices::Notice;
pub mod phab_menus;
pub use phab_menus::PhabOf;
pub mod places;
pub mod protected_dialog;
use protected_dialog::Again;
pub use protected_dialog::ProtectedDialog;
pub mod reviewing;
pub use reviewing::Reviewing;
#[cfg(feature = "moz-phab")]
mod revisions;
pub mod searching;
pub use searching::Searching;
pub mod views_dialog;
pub use views_dialog::ViewsDialog;
#[cfg(feature = "moz-phab")]
pub mod submitting;
#[cfg(feature = "moz-phab")]
pub use submitting::Submitting;
mod scrollbar;
use scrollbar::Shown;
mod wheel;
use wheel::{Sight, Wheeled, moved};
pub use wheel::{Turned, bursts};
mod drag;

fn by_style(by: Option<&By>) -> Style {
    match by {
        Some(By::Agent) => color::agent(),
        Some(By::Reviewer) => color::reviewer(),
        _ => color::you(),
    }
}

/// Row `row` as the parts it is drawn in, each in its style: a turn of a
/// comment's thread has its bar in its author's colour, their name bold in
/// it, and what they said in the terminal's own colour; any other row is
/// one part. Under the cursor, each part is in the cursor's colours
/// (`on_cursor`), but what changed in a line almost the same as its pair
/// keeps its own.
pub(crate) fn row_parts(row: &Row, selected: bool) -> Vec<(String, Style)> {
    // A line of HEAD's interdiff, as a screen of interdiffs draws it.
    if let Some(parts) = &row.drawn {
        return match selected {
            true => on_cursor_parts(parts),
            false => parts.clone(),
        };
    }
    let st = row_style(row);
    // A line of a message compared with the other version's: as an
    // interdiff draws it, its lead (its sign, or `↪` on a piece after the
    // first) in the line's colour; under the cursor, all but what only its
    // version has in the cursor's colours.
    if row.compared && matches!(row.kind, Kind::Add | Kind::Del) {
        let word = if row.kind == Kind::Add {
            color::add_word()
        } else {
            color::del_word()
        };
        let mut rest = row.text.chars();
        let lead: String = rest.next().into_iter().collect();
        let words: Vec<(usize, usize)> = row
            .words
            .iter()
            .map(|&(s, e)| (s.saturating_sub(1), e.saturating_sub(1)))
            .collect();
        let mut parts = vec![(lead, st)];
        parts.extend(marked_parts(rest.as_str(), &words, row.broken, word));
        return match selected {
            true => parts
                .into_iter()
                .map(|(t, s)| (t, if s == word { s } else { on_cursor(s) }))
                .collect(),
            false => parts,
        };
    }
    // A line almost the same as the one paired with it: what changed in
    // its own colour, for words, dim as the line is; under the cursor, in
    // its own colour still, to stand out of the cursor's.
    if !row.words.is_empty() && matches!(row.kind, Kind::Add | Kind::Del) {
        let mut word = if row.kind == Kind::Add {
            color::add_word()
        } else {
            color::del_word()
        };
        if selected {
            return split_words(&row.text, &row.words, on_cursor(st), word);
        }
        if row.read || row.free {
            word = word.add_modifier(Modifier::DIM);
        }
        return split_words(&row.text, &row.words, st, word);
    }
    let parts = turn_parts(row, st);
    match selected {
        true => parts
            .into_iter()
            .map(|(text, st)| (text, on_cursor(st)))
            .collect(),
        false => parts,
    }
}

/// Row `row` as parts, in `st`: a turn of a comment's thread has its bar
/// and its author's name in `st`, and what was said in the terminal's own
/// colour, each piece of its markdown as it looks; any other row is one
/// part.
fn turn_parts(row: &Row, st: Style) -> Parts {
    let bar = row
        .text
        .find(BAR)
        .filter(|_| row.kind == Kind::Comment && row.turn.is_some());
    let Some(at) = bar else {
        return vec![(row.text.clone(), st)];
    };
    let (left, said) = row.text.split_at(at + BAR.len_utf8());
    let said_st = match (row.who, row.read) {
        (true, _) => st.add_modifier(Modifier::BOLD),
        (false, true) => Style::new().add_modifier(Modifier::DIM),
        (false, false) => Style::new(),
    };
    // Read as markdown: the bar's indent, then each piece as it looks.
    if !row.who && !row.pieces.is_empty() {
        let indent = said
            .len()
            .saturating_sub(row.pieces.iter().map(|(s, _)| s.len()).sum());
        let mut parts = vec![
            (left.to_string(), st),
            (said[..indent].to_string(), said_st),
        ];
        parts.extend(
            row.pieces
                .iter()
                .map(|(s, m)| (s.clone(), mark_style(*m, said_st))),
        );
        return parts;
    }
    vec![(left.to_string(), st), (said.to_string(), said_st)]
}

/// How a piece of a comment's markdown looks, given how what was said
/// looks: emphasis by the terminal's own means, as what was said is in its
/// own colour, so that no comment reads as code; but code itself, in the
/// colour of the settings for it.
fn mark_style(m: crate::markdown::Mark, plain: Style) -> Style {
    use crate::markdown::Mark;
    match m {
        Mark::Code | Mark::Block => plain.patch(color::code()),
        Mark::Plain | Mark::Bullet => plain,
        Mark::Strong | Mark::Heading => plain.add_modifier(Modifier::BOLD),
        Mark::Emph => plain.add_modifier(Modifier::ITALIC),
        Mark::Link => plain.add_modifier(Modifier::UNDERLINED),
        Mark::Url | Mark::Quote | Mark::Rule => plain.add_modifier(Modifier::DIM),
        Mark::Mention => plain.add_modifier(Modifier::UNDERLINED),
        Mark::Broken => plain
            .patch(color::warn())
            .add_modifier(Modifier::UNDERLINED),
    }
}

/// `parts`, the row's, with a line drawn from the end of a file's name to
/// the end of `width` columns but the last, which a pane keeps blank for
/// its scroll bar, so that where one file ends and the next begins is
/// seen; any other row, the message's too, is as it was.
pub(crate) fn ruled(
    row: &Row,
    mut parts: Vec<(String, Style)>,
    width: usize,
) -> Vec<(String, Style)> {
    if row.kind != Kind::File
        || row.path.is_none()
        || row.path.as_deref() == Some(crate::view::MSG_PATH)
    {
        return parts;
    }
    let used: usize = parts.iter().map(|(t, _)| t.chars().count()).sum();
    if let Some(&(_, st)) = parts.last()
        && width > used + 2
    {
        parts.push((" ".into(), st));
        parts.push(("─".repeat(width - used - 2), st));
    }
    parts
}

fn row_style(row: &Row) -> Style {
    let mut st = match row.kind {
        Kind::Add => color::add(),
        Kind::Del => color::del(),
        Kind::Hunk => color::hunk(),
        Kind::File => color::file(),
        Kind::Meta => color::meta(),
        Kind::Comment => by_style(row.by.as_ref()),
        Kind::Stream => color::dim(),
        _ => Style::new(),
    };
    // A line read, one that needs no reading, and a line of a file shown
    // whole that is in no hunk: dim.
    if row.read || row.free || row.outside {
        st = st.add_modifier(Modifier::DIM);
    }
    st
}

/// The reading mode's margin: a changed line's check when it is read, or
/// what Space (Delete) would make of it; three columns, and a space.
const MARGIN_W: usize = 4;

/// What the margin's marks say: what Space would read, or Delete unread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tick {
    ToRead,
    ToUnread,
}

/// What the reading mode's margin draws beside `row`: what Space would read
/// (`ticks`, `Tick::ToRead` and its lines) or Delete unread, else a check
/// if it is read. A line folded is marked on its first piece; a line that
/// needs no reading has no check, marked or not.
fn tick_of(row: &Row, (tick, keys): &(Tick, HashSet<String>)) -> (&'static str, Style) {
    let changed = matches!(row.kind, Kind::Add | Kind::Del | Kind::Msg) && !row.cont;
    match row.key.as_ref() {
        Some(k) if changed && keys.contains(k) => match tick {
            Tick::ToRead => ("○→✓ ", color::add().add_modifier(Modifier::BOLD)),
            Tick::ToUnread => ("✓→○ ", color::del().add_modifier(Modifier::BOLD)),
        },
        _ if row.read && !row.free && !row.cont => ("  ✓ ", color::add()),
        _ => ("    ", Style::new()),
    }
}

/// What the bottom bar says of Space and Delete reading, from what they
/// would do at the cursor (`App::reading_at`, None while the patch's blocks
/// are looked for): how many lines Space would mark and Delete unmark, as
/// the margin shows them; only what applies there.
#[allow(clippy::type_complexity)]
fn marks_hint(at: Option<(Option<Block>, Option<(usize, HashSet<String>)>)>) -> String {
    let lines = |n: usize| format!("{n} line{}", plural(n));
    match at {
        None => "space: mark this block read · delete: unread · ".into(),
        Some((mark, unmark)) => {
            let space = match mark {
                Some(t) => format!("space: mark {} read · ", lines(t.new.len())),
                None => "space: on to the next line not read · ".into(),
            };
            let delete = unmark.map_or(String::new(), |(_, gone)| {
                format!("delete: unmark {} · ", lines(gone.len()))
            });
            format!("{space}{delete}")
        }
    }
}

/// What 2 says, reading in a review.
const READING_IN_REVIEW: &str = "reading by block: on a patch looked at closer, Space marks a block as read, Delete as unread; what you mark lands once the review closes, if the patch is accepted";

/// What 2 says, reading a line at a time in a review.
const READING_LINES_IN_REVIEW: &str = "reading by line: on a patch looked at closer, Space marks a line as read, Delete takes back the mark holding it; what you mark lands once the review closes, if the patch is accepted";

/// The top of the middle that draws its line `k` on the screen's line
/// `y`; `pinned` says whether a top pins the title on the first line, the
/// lines then starting under it.
fn top_for(k: usize, y: usize, pinned: impl Fn(usize) -> bool) -> usize {
    let top = k.saturating_sub(y);
    if pinned(top) {
        (k + 1).saturating_sub(y).min(k)
    } else {
        top
    }
}

/// Where the comment the comments pane picked, the one at `sel` of `was`
/// (their ids, in order), is in `now`, those it lists once built again;
/// with it gone, where the next one of `was` still there is, or at the end
/// the one before it.
fn pick_again(was: &[String], sel: usize, now: &[String]) -> usize {
    let at = |id: &String| now.iter().position(|n| n == id);
    let (before, after) = was.split_at(sel.min(was.len()));
    after
        .iter()
        .find_map(at)
        .or_else(|| before.iter().rev().find_map(at))
        .unwrap_or(0)
}

/// `text` as parts: the characters `words` says (ranges, as
/// `rows::changed_words` gives them) in `word`, the rest in `st`.
fn split_words(text: &str, words: &[(usize, usize)], st: Style, word: Style) -> Parts {
    let chars: Vec<char> = text.chars().collect();
    let mut parts = Vec::new();
    let mut at = 0;
    for &(s, e) in words {
        let (s, e) = (s.clamp(at, chars.len()), e.clamp(at, chars.len()));
        if e <= s {
            continue;
        }
        if s > at {
            parts.push((chars[at..s].iter().collect(), st));
        }
        parts.push((chars[s..e].iter().collect(), word));
        at = e;
    }
    // Ending in a word, the line ends with none of it: the room after it,
    // padded in the last part's colour (`put_parts`), is the line's.
    if at < chars.len() || parts.last().is_none_or(|(_, last)| *last != st) {
        parts.push((chars[at..].iter().collect(), st));
    }
    parts
}

/// A line of an interdiff or a mail, as parts coloured as a diff's
/// (`diff_style`): what changed in it, given as `words`, in the colour for
/// words.
fn diff_line_parts(line: &str, words: &[(usize, usize)]) -> Parts {
    let word = if line.starts_with('+') {
        color::add_word()
    } else {
        color::del_word()
    };
    split_words(line, words, diff_style(line), word)
}

/// A line of a message, `text`, as compared with the other version
/// (`messages::compare`): what of it the other has not, `words`, in
/// `word`, the rest as any text; a break only it has, `broken`, marked in
/// `word` too, `↵` at the end of its line, `¶` on an empty line. As an
/// interdiff draws its lines of the message, and the review of a submit
/// its title and summary.
fn marked_parts(text: &str, words: &[(usize, usize)], broken: bool, word: Style) -> Parts {
    let mut parts = split_words(text, words, Style::new(), word);
    if broken {
        parts.push((
            if text.trim().is_empty() { "¶" } else { "↵" }.to_string(),
            word,
        ));
        parts.push((String::new(), Style::new()));
    }
    parts
}

/// The lines of an interdiff as parts. A line of the message taken out or
/// put in (`InterLine::own`), as two messages compared are drawn
/// (`marked_parts`), its sign in its line's colour. Any other line
/// coloured as a diff's, what changed in a line almost the same as the one
/// paired with it in the colour for words (`rows::word_spans`): the lines
/// of the message are paired with none.
fn inter_parts(lines: &[&ops::InterLine]) -> Vec<Parts> {
    let texts: Vec<&str> = lines
        .iter()
        .map(|l| {
            if l.own.is_some() {
                " "
            } else {
                l.text.as_str()
            }
        })
        .collect();
    lines
        .iter()
        .zip(crate::rows::word_spans(&texts))
        .map(|(l, words)| match &l.own {
            Some((own, broken)) => {
                let added = l.text.starts_with('+');
                let (line, word) = if added {
                    (color::add(), color::add_word())
                } else {
                    (color::del(), color::del_word())
                };
                let mut rest = l.text.chars();
                let sign: String = rest.next().into_iter().collect();
                let own: Vec<(usize, usize)> = own
                    .iter()
                    .map(|&(s, e)| (s.saturating_sub(1), e.saturating_sub(1)))
                    .collect();
                let mut parts = vec![(sign, line)];
                parts.extend(marked_parts(rest.as_str(), &own, *broken, word));
                parts
            }
            None => diff_line_parts(&l.text, &words),
        })
        .collect()
}

/// A line of an interdiff or a mail, coloured as a diff's.
fn diff_style(line: &str) -> Style {
    match line.chars().next() {
        Some('+') if !line.starts_with("+++") => color::add(),
        Some('-') if !line.starts_with("---") => color::del(),
        Some('@') => color::hunk(),
        _ => Style::new(),
    }
}

/// A stack diff's lines, coloured as they say: added, dropped, a new
/// version and what changed in it, moved; the patches as they were, dim.
fn diff_lines(diff: &[Diffed]) -> Vec<(String, Style)> {
    diff.iter()
        .map(|d| {
            let st = match d {
                Diffed::Same => color::dim(),
                Diffed::Made | Diffed::Deleted => Style::new(),
                Diffed::Base { .. } => color::hunk(),
                Diffed::Patch { added: true, .. } => color::add(),
                Diffed::Patch { changed: true, .. } => color::hunk(),
                Diffed::Patch { was: Some(_), .. } => Style::new(),
                Diffed::Patch { .. } => color::dim(),
                Diffed::Dropped { .. } => color::del(),
                Diffed::Code(l) => diff_style(&l.text),
            };
            (format!(" {}", d.text()), st)
        })
        .collect()
}

/// A stack diff's lines as parts, coloured as `diff_lines` colours them;
/// the interdiffs under its patches as `inter_parts` draws them.
fn diff_parts(diff: &[Diffed]) -> Vec<Parts> {
    let lines = diff_lines(diff);
    let mut out: Vec<Parts> = lines.iter().map(|(t, st)| vec![(t.clone(), *st)]).collect();
    // An interdiff's lines, one run of them at a time: drawn after ` ` and
    // `Diffed::text`'s indent.
    let indent = format!(" {}", Diffed::Code(Default::default()).text());
    let mut k = 0;
    while k < diff.len() {
        let start = k;
        while matches!(diff.get(k), Some(Diffed::Code(_))) {
            k += 1;
        }
        if k == start {
            k += 1;
            continue;
        }
        let code: Vec<&ops::InterLine> = diff[start..k]
            .iter()
            .filter_map(|d| {
                if let Diffed::Code(l) = d {
                    Some(l)
                } else {
                    None
                }
            })
            .collect();
        for (j, mut parts) in inter_parts(&code).into_iter().enumerate() {
            if let Some((text, _)) = parts.first_mut() {
                text.insert_str(0, &indent);
            }
            out[start + j] = parts;
        }
    }
    out
}

/// The line of a commit message that line `k` of stack diff `diff` is, if it
/// is one, as it is written: a line of the interdiff under a new version of
/// a patch of `after`, the stack the diff goes to, in the part of the two
/// mails that is their messages, from the title (its `Subject: ` taken off)
/// to the end of the body; its sign taken off. A line taken out is the old
/// version's, at the place in the new one's mail where it was.
fn message_line_of(db: &Db, diff: &[Diffed], after: &Stack, k: usize) -> Option<String> {
    let code = |d: &Diffed| matches!(d, Diffed::Code(_));
    if !code(diff.get(k)?) {
        return None;
    }
    // The interdiff the line is of, under the line of its patch.
    let start = diff[..k].iter().rposition(|d| !code(d))? + 1;
    let end = diff[k..]
        .iter()
        .position(|d| !code(d))
        .map_or(diff.len(), |n| k + n);
    let Diffed::Patch { at, .. } = &diff[start - 1] else {
        return None;
    };
    let p = db.patch(after.patches.get(at.checked_sub(1)?)?);
    // Each line as written, without the indent `Diffed::text` gives it.
    let indent = Diffed::Code(Default::default()).text().chars().count();
    let lines: Vec<String> = diff[start..end]
        .iter()
        .map(|d| d.text().chars().skip(indent).collect())
        .collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let m = *ops::interdiff_places(&refs).get(k - start)?;
    let line = &lines[k - start];
    let sign = line.chars().next()?;
    // The message in the new version's mail: from its `Subject:` line to the
    // `---` under its body, where a line taken out at the end of the body
    // was.
    let rendered = ops::render(p);
    let mail: Vec<&str> = rendered.lines().collect();
    let subject = mail.iter().position(|l| l.starts_with("Subject: "))?;
    let sep = mail.len().checked_sub(p.diff.lines().count() + 1)?;
    let inside = match sign {
        '-' => (subject..=sep).contains(&m),
        ' ' | '+' => (subject..sep).contains(&m),
        _ => false,
    };
    let text = &line[sign.len_utf8()..];
    inside.then(|| text.strip_prefix("Subject: ").unwrap_or(text).to_string())
}

/// A stack diff's line under the cursor: each of its parts in the cursor's
/// colours (`on_cursor`), but what changed in a line almost the same as its
/// pair, which keeps its own to stand out of the cursor's. Those are the
/// parts in a colour for words, when that is not the line's own (its first
/// part's).
fn on_cursor_parts(parts: &[(String, Style)]) -> Parts {
    let line = parts.first().map(|(_, st)| *st);
    let words = [color::add_word(), color::del_word()];
    parts
        .iter()
        .map(|(text, st)| {
            let word = Some(*st) != line && words.contains(st);
            (text.clone(), if word { *st } else { on_cursor(*st) })
        })
        .collect()
}

/// A line of `parts` cut into lines of at most `w` characters, between
/// words where it can be, those after the first indented by `indent`: a
/// long line of a stack diff, kept in its pane. Each character keeps its
/// colour, an indent the first part's.
fn fold_parts(parts: &[(String, Style)], w: usize, indent: usize) -> Vec<Parts> {
    let mut rest: Vec<(char, Style)> = parts
        .iter()
        .flat_map(|(text, st)| text.chars().map(move |c| (c, *st)))
        .collect();
    if rest.len() <= w || w <= indent + 10 {
        return vec![parts.to_vec()];
    }
    let lead = parts.first().map_or(Style::new(), |(_, st)| *st);
    // Characters back into parts, those of a colour together; ending in
    // another colour than the first part's, an empty part of the first's,
    // for the room after it to be the line's (`put_parts` pads in the last
    // part's colour).
    let joined = |cs: &[(char, Style)]| -> Parts {
        let mut out: Parts = Vec::new();
        for &(c, st) in cs {
            match out.last_mut() {
                Some((text, was)) if *was == st => text.push(c),
                _ => out.push((c.to_string(), st)),
            }
        }
        if out.last().is_some_and(|(_, st)| *st != lead) {
            out.push((String::new(), lead));
        }
        out
    };
    let mut out = Vec::new();
    while rest.len() > w {
        // The last space in the line's second half, else where it ends.
        let cut = match rest[..=w].iter().rposition(|(c, _)| *c == ' ') {
            Some(at) if at > w / 2 => at,
            _ => w,
        };
        let mut piece = rest[..cut].to_vec();
        while piece.last().is_some_and(|(c, _)| c.is_whitespace()) {
            piece.pop();
        }
        out.push(joined(&piece));
        rest.drain(..cut);
        while rest.first().is_some_and(|(c, _)| *c == ' ') {
            rest.remove(0);
        }
        if rest.is_empty() {
            return out;
        }
        rest.splice(0..0, std::iter::repeat_n((' ', lead), indent));
    }
    out.push(joined(&rest));
    out
}

/// The marks of a review's parts (`reviewing::mark_of`), and of the answers
/// made on the stack before its change, restarted `↻`, which its summary
/// puts before what it counts (`✓ 2 accepted`): a line of them folded
/// keeps each on the line of the word after it.
const MARKS: [char; 4] = ['✓', '✗', '·', '↻'];

/// A line of `parts` folded at spaces into lines of at most `w` characters,
/// as `wrap` folds a text, but never between a mark (`MARKS`) and the word
/// after it: each character in its part's style, a space between two words
/// in that of the first space between them. A menu's note, drawn in parts.
fn wrap_parts(parts: &[(String, Style)], w: usize) -> Vec<Parts> {
    let chars: Vec<(char, Style)> = parts
        .iter()
        .flat_map(|(text, st)| text.chars().map(move |c| (c, *st)))
        .collect();
    // Its words, by where each starts and ends among its characters; a mark
    // and the word after it, one.
    let mut words: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at].0.is_whitespace() {
            at += 1;
            continue;
        }
        let start = at;
        while at < chars.len() && !chars[at].0.is_whitespace() {
            at += 1;
        }
        match words.last_mut() {
            Some((from, to)) if *to == *from + 1 && MARKS.contains(&chars[*from].0) => *to = at,
            _ => words.push((start, at)),
        }
    }
    // Characters back into parts, those of a style together.
    let joined = |cs: &[(char, Style)]| -> Parts {
        let mut out: Parts = Vec::new();
        for &(c, st) in cs {
            match out.last_mut() {
                Some((text, was)) if *was == st => text.push(c),
                _ => out.push((c.to_string(), st)),
            }
        }
        out
    };
    let mut out = Vec::new();
    let mut line: Vec<(char, Style)> = Vec::new();
    let mut after = 0;
    for (start, end) in words {
        if !line.is_empty() && line.len() + 1 + (end - start) > w {
            out.push(joined(&line));
            line.clear();
        }
        if !line.is_empty() {
            line.push((' ', chars[after].1));
        }
        line.extend_from_slice(&chars[start..end]);
        after = end;
    }
    if !line.is_empty() {
        out.push(joined(&line));
    }
    out
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// `text` with its first letter a capital.
fn capitalized(text: &str) -> String {
    let mut c = text.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

fn short(text: &str, n: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= n {
        text
    } else {
        format!(
            "{}…",
            text.chars().take(n.saturating_sub(1)).collect::<String>()
        )
    }
}

/// What file `f`'s line in the patches pane ends with: reading, how many of
/// its lines are left to mark read, `left`, or a tick once none are; else
/// the lines its patch adds and removes in it.
fn file_tag(f: &FileStat, left: Option<usize>) -> String {
    match left {
        Some(0) => " ✓".into(),
        Some(n) => format!(" {n} left"),
        None => format!(" +{} −{}", f.added, f.removed),
    }
}

/// How wide file `f`'s line in the patches pane is after its indent, all
/// of it said. Reading, `whitespace` says whether lines of white space
/// alone need reading, and the tag is counted as wide as it gets, with
/// none of the file's lines read.
fn file_said_w(f: &FileStat, whitespace: Option<bool>) -> usize {
    let left = whitespace.map(|ws| f.to_read(ws).count());
    f.path.chars().count() + file_tag(f, left).chars().count()
}

/// File `f`'s line in the patches pane, `w` wide: indented under its patch,
/// its path, then its tag at the end (`file_tag`). Reading, the tag is
/// always there, and the path is cut to leave room for it, its end kept;
/// else the tag is there only where the path leaves room for it, the path
/// otherwise alone, cut to fit with its end kept.
fn file_line(f: &FileStat, left: Option<usize>, w: usize) -> String {
    let room = w.saturating_sub(FILE_INDENT);
    let tag = file_tag(f, left);
    let (n, t) = (f.path.chars().count(), tag.chars().count());
    let said = if left.is_some() || n + t <= room {
        let r = room.saturating_sub(t);
        format!("{}{tag}", fit(&path_end(&f.path, r), r))
    } else {
        path_end(&f.path, room)
    };
    fit(&format!("{}{said}", " ".repeat(FILE_INDENT)), w)
}

/// `path` in at most `w` characters, its end kept: whole when it fits, else
/// `…` and as many of its last parts as fit (`…/tui/banner.rs`), else `…`
/// and the end of its name.
fn path_end(path: &str, w: usize) -> String {
    let n = path.chars().count();
    if n <= w {
        return path.to_string();
    }
    if w == 0 {
        return String::new();
    }
    match path
        .match_indices('/')
        .map(|(i, _)| &path[i..])
        .find(|rest| rest.chars().count() < w)
    {
        Some(rest) => format!("…{rest}"),
        None => format!("…{}", path.chars().skip(n + 1 - w).collect::<String>()),
    }
}

/// The first of the patches pane's `entries` that fit in `room` lines
/// with entry `to`, all of their lines and all of its, walking up from it:
/// `to` itself when it alone takes more.
fn list_up_from(entries: &[ListEntry], to: usize, room: usize) -> usize {
    let mut top = to.min(entries.len().saturating_sub(1));
    let mut used = entries.get(top).map_or(1, |(_, its)| its.len());
    while top > 0 && used + entries[top - 1].1.len() <= room {
        top -= 1;
        used += entries[top].1.len();
    }
    top
}

/// How far the patches pane's `entries` from `top` go, whole, in `room`
/// lines: the first one past them.
fn list_end(entries: &[ListEntry], top: usize, room: usize) -> usize {
    let (mut k, mut used) = (top, 0);
    while k < entries.len() && used + entries[k].1.len() <= room {
        used += entries[k].1.len();
        k += 1;
    }
    k
}

/// The first of the patches pane's `entries` shown in `room` lines, the
/// pane having shown `kept` first when last drawn: that one still, unless
/// the entry the cursor is on, `on`, is then out of sight, any of its
/// lines. Above it, the pane scrolls up until its first line is on the top
/// line; under it, down until its last line is on the bottom one, the
/// entries above it filling the lines over it. Never past the end of the
/// list: entries above it, the last entry's last line is on the bottom
/// line at the most.
fn list_scrolled(entries: &[ListEntry], on: usize, kept: usize, room: usize) -> usize {
    let mut top = kept.min(entries.len().saturating_sub(1));
    if on < top {
        top = on;
    } else if list_end(entries, top, room) <= on {
        top = list_up_from(entries, on, room);
    }
    top.min(list_up_from(entries, entries.len().saturating_sub(1), room))
}

/// The first of the patches pane's `entries` shown once the wheel turned
/// `n` lines down (up, below 0) from `top`: whole entries, as many as those
/// lines take, one at least, and none past either end of the list.
fn list_moved(entries: &[ListEntry], top: usize, n: isize) -> usize {
    let mut top = top.min(entries.len().saturating_sub(1));
    let mut left = n.unsigned_abs();
    while left > 0 {
        if n > 0 && top + 1 < entries.len() {
            left = left.saturating_sub(entries[top].1.len().max(1));
            top += 1;
        } else if n < 0 && top > 0 {
            top -= 1;
            left = left.saturating_sub(entries[top].1.len().max(1));
        } else {
            break;
        }
    }
    top
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// The patches, on the left.
    List,
    /// The patch, or the stack, in the middle.
    Diff,
    /// The comments, on the right.
    Notes,
}

/// The panes of History…: the history, and the stack diff of the record
/// picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistFocus {
    #[default]
    List,
    Diff,
}

/// What a cell of the screen shows, for a click there: the stack's header,
/// a patch of the list by its place, or a file of the patch picked; a row
/// of the middle, or of its other half; the comments pane's header, or a
/// comment; an item of a menu, or of a list screen; a line of History…'s
/// stack diff; or a box over the rest (a menu, a line to type, help),
/// where a click is on nothing but what is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Patch(Option<usize>),
    /// File `k` of the patch picked, as the patches pane lists them.
    File(usize),
    /// HEAD's row in the patches pane.
    HeadRow,
    Row(usize),
    /// Row `i` of the half of the middle split in two that the cursor is
    /// not in.
    Beside(usize),
    NotesHead,
    Note(usize),
    Item(usize),
    /// Choice `k` of dropdown `d` of menu item `i`, the one a click picks:
    /// the one clicked; on a dropdown drawn as one, `Effort [high]`, the
    /// one after the one picked, round past the last.
    Choice(usize, usize, usize),
    Pick(usize),
    HistRow(usize),
    Box,
    /// The box of the comment being written, wherever it is: a click in it
    /// puts the cursor there, and a click out of it is Esc.
    Editor,
    /// The banner saying what the agent's work on the stack is; line `i`
    /// of it, open.
    Banner,
    BannerLine(usize),
    /// Line `i` of a review's list.
    ReviewLine(usize),
    /// Match `i` of the search's; where it looks, its button.
    Found(usize),
    SearchScope,
    /// Line `i` of the list of the view of why Move HEAD does not move
    /// HEAD.
    WhyLine(usize),
    /// Line `i` of the ask dialog, the permission's or the effort's, where
    /// a click opens the list of the line's options; a button of it, which
    /// a click presses.
    AskLine(usize),
    AskButton(Button),
    /// Option `k` of the list open in the ask dialog, which a click picks.
    AskOption(usize),
    /// Line `i` of the dialog of the views of the interdiffs, what is
    /// compared, the view or the lines, where a click opens the list of the
    /// line's values; button `k` of it, Done or Cancel, which a click
    /// presses; value `k` of the list open in it, which a click sets.
    ViewsLine(usize),
    ViewsButton(usize),
    ViewsOption(usize),
    /// The field of the dialog that asks before patches that should not
    /// change are changed, where a click puts the cursor; button `k` of it,
    /// Change them or Cancel, which a click presses.
    ProtectedField,
    ProtectedButton(usize),
    /// The field of the dialog that takes the number of the bug drafted,
    /// where a click puts the cursor; button `k` of it, Put it in the title,
    /// Open the form again or Cancel, which a click presses.
    BugField,
    BugButton(usize),
    /// The button `< stacked >` at the top left of the screen, whose menu a
    /// click opens: `Configure…`.
    Stacked,
    /// Row `i` of the Configure screen, in column `0`, a file's or the test
    /// button's, which a click there picks; its name or what is in effect,
    /// None, which picks the row alone.
    Setting(usize, Option<Column>),
}

impl Spot {
    /// Whether the mouse going over this line only marks it, underlined
    /// where it is drawn (`App::hovered`), and picks nothing, so that what
    /// is picked, and what is shown of it beside, stays so: a click picks
    /// it, and a second click on it is Enter; the wheel over it scrolls its
    /// pane, which keeps its pick. The side panes' lines, the patches' and
    /// the comments', their headers too; the lists of the screens of their
    /// own, the tree's, the stacks', the runs', the versions' and
    /// History…'s, a record's comments with it; the review's list, what the
    /// search found, and the list of the view of why Move HEAD does not move
    /// HEAD. Another list goes so by its spot here. And the button `<
    /// stacked >`, underlined while the mouse is over it, which a click
    /// presses.
    fn marked(&self) -> bool {
        matches!(
            self,
            Spot::Patch(_)
                | Spot::File(_)
                | Spot::HeadRow
                | Spot::NotesHead
                | Spot::Note(_)
                | Spot::Pick(_)
                | Spot::ReviewLine(_)
                | Spot::Found(_)
                | Spot::WhyLine(_)
                | Spot::Stacked
        )
    }
}

/// That `spot` is drawn at `(x, y)` of `area`, `w` by `h`: what a click
/// there is on.
fn spot_in(
    spots: &std::cell::RefCell<Vec<(Rect, Spot)>>,
    area: Rect,
    (x, y, w, h): (usize, usize, usize, usize),
    spot: Spot,
) {
    let w = w.min((area.width as usize).saturating_sub(x));
    let h = h.min((area.height as usize).saturating_sub(y));
    if w > 0 && h > 0 {
        spots.borrow_mut().push((
            Rect::new(area.x + x as u16, area.y + y as u16, w as u16, h as u16),
            spot,
        ));
    }
}

/// Where a box `len` cells long starts, along one side of an area that is
/// `room` cells long from cell `start` of the screen, to be next to the
/// screen's cell `at`: just after that cell, where the box fits whole
/// there; else just before it; else as far along as the box fits whole,
/// which is the area's start when the box is longer than the area.
fn next_to(at: u16, start: u16, len: usize, room: usize) -> usize {
    let (at, start) = (usize::from(at), usize::from(start));
    let after = (at + 1).saturating_sub(start);
    if after + len <= room {
        after
    } else if at >= start + len && at - start <= room {
        at - start - len
    } else {
        room.saturating_sub(len)
    }
}

/// How the code is drawn: as self-review draws it, one column, the two
/// sides line by line, or the two sides each a pane of its own (compact);
/// or the one column twice, the middle split in two halves, each with its
/// own cursor and scroll (`Half`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Unified,
    Split,
    Compact,
    Halves,
}

impl Layout {
    /// Each, in the order the menu of 1 lists them.
    pub const ALL: [Layout; 4] = [
        Layout::Unified,
        Layout::Split,
        Layout::Compact,
        Layout::Halves,
    ];

    /// As the top bar says it.
    pub fn label(self) -> &'static str {
        match self {
            Layout::Unified => "unified",
            Layout::Split => "side-by-side",
            Layout::Compact => "side-by-side, compact",
            Layout::Halves => "unified, split in two",
        }
    }

    /// As the menu of 1 lists it.
    fn item(self) -> &'static str {
        match self {
            Layout::Unified => "Unified",
            Layout::Split => "Side by side",
            Layout::Compact => "Side by side, compact",
            Layout::Halves => "Unified, split in two",
        }
    }

    /// As the status line names it, saying what room it needs.
    fn named(self) -> &'static str {
        match self {
            Layout::Unified => "the unified view",
            Layout::Split => "side by side",
            Layout::Compact => "the compact view",
            Layout::Halves => "two halves",
        }
    }

    /// What the status line says once it is picked.
    fn said(self) -> String {
        match self {
            Layout::Halves => "unified view, split in two: each half has its own cursor, and ← → go from one half to the other".into(),
            l => format!("{} view", l.label()),
        }
    }

    /// Whether it needs a wide middle, `split_width` at least: for two
    /// sides, or for two halves.
    fn wide(self) -> bool {
        self != Layout::Unified
    }
}

/// What the middle shows, and where: its rows and what they were built
/// from, its cursor and scroll, where it was drawn; and how it shows the
/// code, reading or not, each file whole or not. The middle's own are
/// `App`'s fields of the same names. In the unified view split in two,
/// each half has its own: `App`'s are those of the half the cursor is in,
/// and the other half's are kept aside (`Halves`), the two swapped as the
/// cursor goes from one half to the other.
#[derive(Debug, Clone, Default)]
pub struct Half {
    pub rows: Vec<Row>,
    built: Option<String>,
    subject: Option<String>,
    want: Option<Want>,
    pub cursor: usize,
    pub top: usize,
    cursor_y: Option<usize>,
    drawn_rows: Vec<(usize, usize)>,
    mid_w: usize,
    mid_h: usize,
    keep: Option<(String, usize, usize)>,
    hidden: Option<crate::rows::Place>,
    form: Option<(u8, usize, Layout)>,
    panes: Arc<Panes>,
    compact: Compact,
    pub reading: bool,
    pub by_line: bool,
    pub whole_files: bool,
}

/// The unified view split in two, while it is the view: the half the
/// cursor is not in, and which half the cursor is in.
#[derive(Debug, Clone, Default)]
struct Halves {
    /// The cursor is in the right half.
    right: bool,
    other: Box<Half>,
}

/// What the screen is showing, over the panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Main,
    /// The current stack's tree of edits, one to pick.
    Tree,
    /// The stacks, one to switch to.
    Stacks,
    /// The runs, newest first.
    Runs,
    /// What a run's claude wrote.
    Transcript,
    /// A patch's versions, and what changed from one to the next.
    Versions,
    /// The stack's history, newest first.
    History,
    /// A text to read: what an edit changed, a comment's history.
    Text,
    /// The review of what the agent brought back.
    Review,
    /// The search: what it looks for, and what it finds.
    Search,
    /// What a submit to Phabricator sends in place of a revision's latest
    /// diff, for your review before it is sent.
    #[cfg(feature = "moz-phab")]
    Submit,
    /// Why Move HEAD does not move HEAD from where it is, and what you can
    /// do in your checkout so that it can: only to read.
    HeadWhy,
    /// Every setting, what the global file and the local file give it, and
    /// what is in effect: each to change (`configure`).
    Configure,
}

/// The item of the menus that picks which comments both panes show, as
/// self-review's filter: on the stack's header, the comments pane's, and a
/// patch's.
const FILTER: &str = "Filter comments…";

/// What the comments pane shows, as self-review's filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    All,
    ToSend,
    /// Their reply from the agent waits for your review.
    ToReview,
    ToRead,
    ToReadAnswer,
    ToReadChange,
    InProgress,
    Failed,
    Gone,
    /// The comments closed, each as it was: none of the others.
    Closed,
    Nothing,
}

impl Show {
    pub const ALL: [Show; 11] = [
        Show::All,
        Show::ToSend,
        Show::ToReview,
        Show::ToRead,
        Show::ToReadAnswer,
        Show::ToReadChange,
        Show::InProgress,
        Show::Failed,
        Show::Gone,
        Show::Closed,
        Show::Nothing,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Show::All => "all",
            Show::ToSend => "to send",
            Show::ToReview => "to review",
            Show::ToRead => "to read",
            Show::ToReadAnswer => "to read: read-only",
            Show::ToReadChange => "to read: write",
            Show::InProgress => "in progress",
            Show::Failed => "failed or moved",
            Show::Gone => "gone",
            Show::Closed => "closed",
            Show::Nothing => "none",
        }
    }

    pub fn parse(s: &str) -> Option<Show> {
        // As a database kept it before comments were closed, not deleted.
        if s == "deleted" {
            return Some(Show::Closed);
        }
        Show::ALL.into_iter().find(|w| w.name() == s)
    }
}

/// Where a comment being written goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// A new comment on the stack itself.
    Stack,
    /// A new comment on a patch as a whole, its title: the change.
    Patch(String),
    /// A comment on a line of a patch.
    Line {
        change: String,
        key: String,
        file: String,
        preview: String,
    },
    /// A reply to a comment.
    Reply { change: String, id: String },
    /// Your last turn of a comment, written again.
    Edit { change: String, id: String },
    /// Another turn of a comment's thread, written again, whoever said it:
    /// `turn` of all its turns, those deleted too.
    Turn {
        change: String,
        id: String,
        turn: usize,
    },
    /// A comment's conversation rewound from turn `from` of all its turns,
    /// yours: what is written takes the place of that turn and of every
    /// turn after it.
    Rewind {
        change: String,
        id: String,
        from: usize,
    },
    /// A comment on the stack's history: on its record `rev`.
    About(usize),
    /// Your answer to reply `k` of the work run `run` holds, in its review:
    /// it goes back to the agent with it.
    Answer { run: String, k: usize },
    /// Your answer to why the agent selected task `k` of the try push run
    /// `run` holds, in its review: it goes back to the agent with it.
    #[cfg(feature = "try-push")]
    TaskAnswer { run: String, k: usize },
    /// Your answer to what the agent said of tool `k` it could not use, of
    /// the work run `run` holds, in its review: it goes back to the agent
    /// with it.
    ToolAnswer { run: String, k: usize },
}

/// A comment being written, in the pane it is written in.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub ed: Editor,
    pub target: Target,
    pub pane: Focus,
    /// The comment whose last turn is edited, taken off the agent's queue
    /// meanwhile: how it was on it. It goes back on if it is left as it
    /// was.
    pub held: Option<crate::db::Queued>,
    /// The references attached to the comment, as it is saved: those it
    /// had, as they are attached and detached meanwhile.
    pub attached: Vec<crate::refs::Attached>,
    /// The highest number a reference attached meanwhile took, detached
    /// since or not: none takes it again.
    pub given: usize,
}

/// Lines of a file being named, to attach to the comment being written,
/// `back`: as a `refs` line says them, `a.txt:120-140,200-210 @2`. Or a web
/// link, whole: `https://example.com/a/b`.
#[derive(Debug, Clone, PartialEq)]
pub struct Lines {
    pub ed: Editor,
    pub back: Edit,
    /// A web link is named, not lines.
    pub link: bool,
}

/// Where the keys go, over the screen.
#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    /// All that can be done: ↑↓ to choose, enter to do it.
    Menu(Menu),
    /// The dialog that asks the agent, which every "Ask agent…" item opens:
    /// the permission and the effort to set, then Ask Now, Ask Later or
    /// Cancel.
    Ask(Box<AskDialog>),
    /// The dialog of the views of the interdiffs, which 1 opens on a screen
    /// of them: what is compared, its view and its lines to set, then Done
    /// or Cancel.
    Views(Box<ViewsDialog>),
    /// The dialog that asks before patches that should not change are
    /// changed, as Phabricator has them Accepted or Landed: accept to type,
    /// then Change them or Cancel.
    Protected(Box<ProtectedDialog>),
    /// The dialog that takes the number of the bug the agent drafted, once
    /// the form to file it opened: the number to type, then Put it in the
    /// title, Open the form again or Cancel.
    Bug(Box<BugDialog>),
    /// A comment being written, inline.
    Edit(Box<Edit>),
    /// The patch at `from` being moved, now at `to`: ↑↓ to place it.
    Moving {
        from: usize,
        to: usize,
    },
    /// HEAD of the checkout stacked runs in being moved, shown with `to` of
    /// the stack's patches: ↑↓ to place it, the checkout moved once Enter
    /// leaves the mode.
    MovingHead {
        to: usize,
    },
    /// What can be done where the cursor is, said. The next key goes back
    /// to `back`, and does there what it does. Taller than its box, it is
    /// shown from line `top` of it, as the wheel scrolls it.
    Help {
        lines: Vec<String>,
        back: Box<Mode>,
        top: usize,
    },
    /// The stream of the comment claude is working on, opened in place;
    /// `up` lines up from its end.
    Stream {
        change: String,
        id: String,
        up: usize,
    },
    /// The lines a reference points at, previewed: Enter goes there. Or
    /// its web link, whole: Enter opens it in the browser.
    Preview(Box<Preview>),
    /// Lines of a file, or a web link, being named, to attach to the
    /// comment being written: Enter attaches them, Esc goes back to the
    /// comment.
    Lines(Box<Lines>),
    /// A line to type, what it gives said as it is typed: Enter takes it
    /// once it can be taken, Esc goes back.
    Prompt(Box<Prompt>),
    /// The search of the middle, typed in the bottom bar: the cursor on a
    /// match as it is typed, Tab and shift-Tab from match to match, Enter
    /// staying on one, Esc going back.
    Find(Box<Find>),
}

/// What an ask of a build and test, or an experiment, is, until the
/// workspace it works in is picked.
#[derive(Debug, Clone)]
pub struct AskedIn {
    pub notes: Vec<(String, String)>,
    pub way: Way,
    pub whole: bool,
    pub model: Model,
    pub effort: Effort,
    pub later: bool,
}

/// A line being typed, for what `asking` asks: what it gives, said, and
/// whether Enter takes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub ed: Editor,
    pub asking: Asking,
    pub said: String,
    pub ok: bool,
}

/// What a prompt asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Asking {
    /// A range of the checkout stacked runs in, to import.
    Range,
    /// The name of the stack an import makes.
    ImportName,
    /// The name of the stack the agent is asked to make.
    AgentName,
    /// A revision of Phabricator, to import with those it stacks on.
    #[cfg(feature = "moz-phab")]
    Revision,
    /// The value of a setting, in a file, on the Configure screen: which,
    /// its screen says (`Configuring::typing`).
    Setting,
    /// The name of a new build workspace, for a build and test or an
    /// experiment to work in.
    Workspace,
}

impl Asking {
    /// What its box says on its top: what to type.
    fn title(self) -> &'static str {
        match self {
            Asking::Setting => "the value of a setting",
            Asking::Workspace => {
                "the name of a new workspace to build in, or one made: it is shared by every stack"
            }
            Asking::Range => {
                "a range of the workspace, to import: main..HEAD, or main for main..HEAD"
            }
            Asking::ImportName => "the name of the stack it makes",
            Asking::AgentName => "the name of the stack the agent makes",
            #[cfg(feature = "moz-phab")]
            Asking::Revision => {
                "a revision of Phabricator, to pull into a new stack: D123, or its link"
            }
        }
    }

    /// What Enter does with what is typed.
    fn does(self) -> &'static str {
        match self {
            Asking::Range => "see the stack it makes",
            Asking::ImportName => "name it so",
            Asking::AgentName => "make it, empty, then say what it should hold",
            #[cfg(feature = "moz-phab")]
            Asking::Revision => "pull it, with the revisions it stacks on and those stacked on it",
            Asking::Setting => "write it in the file",
            Asking::Workspace => "ask there: it waits its turn if another ask works in it",
        }
    }
}

/// An import read, to see before it is made: what it is from, said; its
/// drafts, bottom first, the commit they go on; and the name of the stack it
/// makes.
#[derive(Debug, Clone)]
pub struct Planned {
    pub from: String,
    pub drafts: Vec<crate::mbox::Draft>,
    pub base: String,
    pub name: String,
}

/// A line drawn in parts, each in its style.
pub type Parts = Vec<(String, Style)>;

/// What `lines` read, each its parts one after another.
fn texts(lines: &[Parts]) -> Vec<String> {
    lines
        .iter()
        .map(|l| l.iter().map(|(s, _)| s.as_str()).collect())
        .collect()
}

/// Line `n` of a file, `text`, numbered: its number marked when a
/// reference points at it.
fn numbered(n: usize, text: &str, referenced: bool) -> Parts {
    let st = if referenced {
        Style::new().add_modifier(Modifier::REVERSED)
    } else {
        Style::new()
    };
    vec![
        (format!("{n:>5}"), st),
        (format!(" │ {text}"), Style::new()),
    ]
}

/// A reference's lines, previewed: `title` says which; `lines` are the
/// lines, numbered, `top` the first shown; `jump`, where Enter goes. A web
/// link's, its link whole, folded to the box, then what Enter does.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub title: String,
    pub lines: Vec<Parts>,
    pub top: usize,
    pub jump: Jump,
}

impl Preview {
    /// What its lines read.
    pub fn texts(&self) -> Vec<String> {
        texts(&self.lines)
    }
}

/// Where a reference's preview goes: the line in its patch, when the
/// patch's diff has it; else the file whole, at the line, as it reads. A
/// web link's, to the browser, which opens it.
#[derive(Debug, Clone, PartialEq)]
pub enum Jump {
    Line {
        change: String,
        key: String,
    },
    File {
        title: String,
        lines: Vec<Parts>,
        at: usize,
    },
    Link(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    pub title: String,
    pub items: Vec<Item>,
    pub sel: usize,
    /// Why some items cannot be chosen, when some cannot.
    pub note: Option<String>,
    /// The lines of the note drawn in parts, each in its own style, rather
    /// than in the note's colour, by their place among its lines: what
    /// `say_parts` added, a review's summary.
    painted: Vec<(usize, Parts)>,
    /// The cell of the screen that was clicked to open it, when a click
    /// opened it: the menu is drawn next to that cell. A menu opened by a
    /// key has none: it is drawn in the middle, or beside the comment being
    /// written when it asks about that comment.
    pub at: Option<(u16, u16)>,
    /// Which dropdown of the item selected ← → pick in, when it has more
    /// than one: Tab and shift-Tab go to the next one and back. The first,
    /// on an item selected anew.
    pub choice: usize,
    top: usize,
    /// The wheel scrolled it since the last key: it stays where the wheel
    /// left it, the item selected in sight or not.
    wheeled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub label: String,
    pub action: Action,
    pub enabled: bool,
    /// Its dropdowns, after its label, one after the other, each its
    /// choices with one of them picked: ← → pick another in the one the
    /// menu is on, and Enter does the item with what is picked.
    pub choices: Vec<Choices>,
    /// A box before its label, checked or not: Enter checks or unchecks it.
    pub check: Option<bool>,
}

/// A dropdown of an item: its choices, drawn as radio buttons after its
/// label, `[x]` on the one picked; or, named, as one, its name then the
/// one picked, `Effort [high]`. What is picked is kept per stack, in the
/// database; but the effort, which is the item's alone, kept nowhere.
#[derive(Debug, Clone, PartialEq)]
pub struct Choices {
    /// What they are a choice of, as kept: `edit`, `write`, `effort`.
    pub of: &'static str,
    /// What is picked, as the bar and `?` say it: `where`, `to whom`.
    pub what: &'static str,
    pub list: Vec<Choice>,
    pub picked: usize,
    /// Its name, drawn before the one picked, when it is drawn as one: a
    /// click on it picks the next, round past the last.
    pub named: Option<&'static str>,
}

/// What the dropdown of the effort an item asks the agent at is a choice
/// of: `Effort [high]`.
pub const EFFORT: &str = "effort";

/// What the dropdown of the model an item asks the agent with is a choice
/// of: `Model [claude-opus-5-5]`.
pub const MODEL: &str = "model";

/// One of an item's choices.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// Its name, as kept.
    pub name: &'static str,
    /// As drawn.
    pub shown: String,
    /// What it is, as `?` says it.
    pub said: String,
    /// What Enter does with it picked, if not the item's own action.
    pub action: Option<Action>,
    /// Whether it can be picked: grayed, ← → go past it, a click on it
    /// picks nothing, and the menu says why.
    pub enabled: bool,
}

impl Choice {
    fn new(
        name: &'static str,
        shown: impl Into<String>,
        said: impl Into<String>,
        action: Option<Action>,
    ) -> Choice {
        Choice {
            name,
            shown: shown.into(),
            said: said.into(),
            action,
            enabled: true,
        }
    }

    /// Grayed unless `ok`.
    fn when(self, ok: bool) -> Choice {
        Choice {
            enabled: ok,
            ..self
        }
    }
}

impl Choices {
    /// `list`, the stack's pick of `of` picked if there is one of it, else
    /// the first.
    fn new(of: &'static str, what: &'static str, list: Vec<Choice>, pick: Option<&str>) -> Choices {
        let picked = list.iter().position(|c| Some(c.name) == pick).unwrap_or(0);
        Choices {
            of,
            what,
            list,
            picked,
            named: None,
        }
    }

    /// The one picked: its name as kept.
    pub fn pick(&self) -> &'static str {
        self.list[self.picked].name
    }

    /// Another picked, the next (`forward`) or the one before, past those
    /// grayed, as → and ← pick: never round past either end, so that ←
    /// held ends on the first and → held on the last. What it is a choice
    /// of, and what is picked now; none if no choice that way can be
    /// picked, and then nothing moves.
    fn step(&mut self, forward: bool) -> Option<(&'static str, &'static str)> {
        let enabled = |k: &usize| self.list[*k].enabled;
        self.picked = match forward {
            true => (self.picked + 1..self.list.len()).find(enabled),
            false => (0..self.picked).rev().find(enabled),
        }?;
        Some((self.of, self.pick()))
    }

    /// The one after the one picked, past those grayed, round past the
    /// last, so that one step to the next never stops at an end: what Enter
    /// picks on the review's rows, and a click on a dropdown drawn as one.
    fn after(&self) -> usize {
        let n = self.list.len();
        (1..=n)
            .map(|k| (self.picked + k) % n)
            .find(|k| self.list[*k].enabled)
            .unwrap_or(self.picked)
    }

    /// The next picked, round past the last (`after`): what it is a choice
    /// of, and what is picked now.
    fn cycle(&mut self) -> (&'static str, &'static str) {
        self.picked = self.after();
        (self.of, self.pick())
    }
}

/// What the dialog that kills one process of an ask's claude says on its
/// box's top (`App::kill_menu`).
pub const KILL_TITLE: &str = "kill a process that the agent's claude started";

/// What a menu item, or enter, does. An `Ask...` asks first: a menu of its
/// own.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// A line between groups of items.
    Line,
    /// A line that says something, to read: nothing to do.
    Said,
    /// The ways to make a new stack, as a menu.
    NewStack,
    /// What can be imported from the checkout stacked runs in, as a menu.
    FromWorkspace,
    /// The checkout's other branches, as a menu, each to import on what it
    /// is on.
    ImportBranches,
    /// A range of the checkout to type, to import.
    ImportByHand,
    /// The checkout's staged changes (true), or its unstaged ones, to go on
    /// top of what is imported, or not.
    ImportWith(bool),
    /// Range `0` of the checkout, read, to see before it is imported.
    ImportRange(String),
    /// The import seen, made.
    ImportIt,
    /// The build workspace the ask waiting for one works in: this one, or,
    /// none, a new one to name.
    BuildIn(Option<String>),
    /// The stack the import makes, named otherwise.
    NameImport,
    /// A stack for the agent to make: named, made empty, then said in a
    /// comment on it, to ask the agent.
    AgentStack,
    /// A revision of Phabricator to type, to pull into a new stack with
    /// those it stacks on, and those stacked on it.
    #[cfg(feature = "moz-phab")]
    FromPhabricator,
    Cancel,
    Open,
    GoToNote,
    MovePatch,
    /// HEAD of the checkout stacked runs in picked up to move, shown after
    /// the patch at `0`, else where it is.
    MoveHead(Option<usize>),
    /// Reconcile with HEAD: each patch whose commit is marked takes its
    /// commit's message, as one edit stacked makes, queued as edits are.
    Reconcile,
    /// The reconcile with HEAD of run `0`, waiting its turn, dropped from
    /// the queue once asked, as if it was never asked.
    AskDropReconcile(String),
    DropReconcile(String),
    EditPatch,
    EditCode,
    EditAgain,
    Resolve,
    ThrowEdit,
    AskDrop,
    Drop,
    /// The changes the patch picked makes to file `0`, which the patches
    /// pane lists under it, dropped once asked: the patch without that
    /// file's part of its diff lands for your review, as an edit by hand
    /// does. Asked of a patch that changes no other file, its drop offered
    /// instead.
    AskDropFile(String),
    DropFile(String),
    /// The long lines of the messages of the patches at these places, from
    /// 0, wrapped at the width the settings give (`view.message_width`):
    /// their new versions land for your review, as an edit by hand does.
    WrapMessages(Vec<usize>),
    /// Bug `1` put in the title of the patch of change `0`, as moz-phab
    /// writes it (`Bug N - title`), from the dialog that takes the number of
    /// the bug the agent drafted: a new version of the patch, its message
    /// alone changed, written at once.
    PutBug(String, u64),
    /// The stack linted with its checkout's linter, patch by patch, away
    /// from the screen: what it fixes lands for your review.
    Lint,
    CommentStack,
    CommentPatch,
    /// A comment on HEAD's commit as a whole, from HEAD's line.
    CommentHead,
    /// Into HEAD's interdiff, in the middle, from HEAD's line.
    ReadHead,
    CommentLine,
    Reply,
    CommentInEditor,
    /// Your last turn of the comment, written again: here, or in $EDITOR.
    EditMine,
    EditMineInEditor,
    /// The turn of the thread the cursor is on, of all its turns: written
    /// again, here or in $EDITOR.
    EditTurn(usize),
    EditTurnInEditor(usize),
    /// The conversation rewound from the turn the cursor is on, if it is
    /// yours, else from yours above it: here, or in $EDITOR.
    Rewind(usize),
    RewindInEditor(usize),
    /// The comment shown as one quiet line in the middle, or whole again.
    Collapse,
    Expand,
    /// The agent's reply that waits for review taken into its thread at
    /// once: of run `0`, its reply `1`.
    TakeReply(String, usize),
    /// The review of what run `0` brought back opened, on part `1`.
    Review(String, Option<crate::held::Part>),
    /// In the review: the part the cursor is on marked accepted (true) or
    /// rejected, or the operation of the change it is on, as what it needs
    /// allows; every comment the work opened so, or every reply.
    MarkPart(bool),
    MarkOpened(bool),
    MarkReplies(bool),
    /// In the review: every operation of the change marked accepted (true),
    /// or rejected; the operations `0`, one and those that go with it,
    /// marked so together, once asked.
    MarkOps(bool),
    MarkOpsWith(Vec<String>, bool),
    /// The review's marks saved; those made since it opened thrown away;
    /// the review closed, the parts not marked yet accepted or rejected
    /// if said.
    ReviewSave,
    ReviewDiscard,
    ReviewClose(Option<bool>),
    /// Asked first: the review closed, the parts not marked yet accepted
    /// (true), or rejected.
    AskReviewClose(bool),
    /// In the review: the comment the ask was about at place `0` marked to
    /// close with the review (`1`), or to keep.
    CloseAsking(usize, bool),
    /// In the review: your answer to its reply `0` written. (The work goes
    /// back to the agent from the dialog `AskAgent(AskOf::SendBack)` opens.)
    Answer(usize),
    /// In the review: your reply to comment `0` the work opened written,
    /// that comment yours from then on, as one you wrote in the review.
    ReplyOpened(usize),
    /// In the review of a try push's work: your answer to why the agent
    /// selected its task `0` written; every task marked accepted (true), or
    /// rejected.
    #[cfg(feature = "try-push")]
    AnswerTask(usize),
    #[cfg(feature = "try-push")]
    MarkTasks(bool),
    /// In the review: the tool `0` the agent could not use marked refused,
    /// allowed for this work, or allowed from now on (`1`); allowed with its
    /// rule `1`, from the narrowest; your answer to what the agent said of
    /// it written.
    ToolState(usize, crate::refusals::Allow),
    ToolRule(usize, usize),
    AnswerTool(usize),
    /// In the review of a change: the answer of run `0`, made on the stack
    /// before it, marked keep, restart or stop (`1`), for when the change is
    /// accepted; every one of those answers marked so.
    MarkAnswer(String, crate::held::AnswerMark),
    MarkAnswers(crate::held::AnswerMark),
    /// In the review: what you wrote there, on the list's line the cursor
    /// is on, written again, or taken back (asked first, from Delete).
    EditYours,
    AskTakeYoursBack,
    TakeYoursBack,
    /// In the review: what you wrote there, on the list's line the cursor
    /// is on, marked to send back with the work (`true`) or saved.
    SendYours(bool),
    /// From the banner, the review of what run `0` brought back closed once
    /// asked, every part not marked yet rejected, as the review's "Reject
    /// all remaining and Close" closes it.
    AskRejectWork(String),
    RejectWork(String),
    /// In the review: closing it, asked first when it asks something again,
    /// or stops a follow-up; closing it and stopping the build and test of
    /// the stack as it was.
    AskClose,
    ReviewCloseStop(Option<bool>),
    /// In the review's menu: the row picking whether the comments that
    /// asked are kept open or closed when the review closes.
    AskingAll,
    /// In the review's menu: the row picking whether HEAD of your checkout
    /// follows the stack when the review closes, its change accepted.
    HeadSync,
    /// A reference a comment attached: its lines previewed.
    ShowRef(Box<crate::refs::Ref>),
    /// A comment a reference points at: there, or, closed, as it was.
    GoToPointed(String, String),
    /// A web link a reference points at: shown whole, to open in the
    /// browser.
    ShowLink(String),
    /// Work sent back a reference points at: opened as it was then, to
    /// read.
    ShowWork(Box<crate::refs::Work>),
    /// A link of the line the cursor is on, of a commit message or of a
    /// comment's text: opened in the browser at once.
    OpenLink(String),
    /// A line of a comment naming its references: the one it names, or a
    /// menu of them.
    Named,
    /// In the editor's menu: what may be attached to the comment, to pick.
    AttachRef,
    /// Comment (change, id) attached to the comment being written.
    AttachComment(String, String),
    /// Lines of a file, to name, attached to the comment being written.
    AttachLines,
    /// A web link, to write, attached to the comment being written.
    AttachLink,
    /// In the editor's menu: the references attached, to pick one to
    /// detach.
    DetachRef,
    /// Reference `r{0}` detached from the comment being written.
    Detach(usize),
    /// The dialog that asks the agent about `0`, opened: the permission and
    /// the effort set there, then asked now, or later, in the batch.
    AskAgent(AskOf),
    /// Comment (change, id) taken back from the agent's queue, where it
    /// waits its turn, once asked: its ask is not sent, and the comment
    /// stays open, as it is.
    AskUnsend(String, String),
    Unsend(String, String),
    /// In the review of landed work, an edit by hand of the stack it makes,
    /// where the cursor is: as a list; the patch at place `0` as mail,
    /// opened at line `1` if the cursor is on a line of it; or file `1` of
    /// it, opened at line `2`.
    EditWorkList,
    EditWorkPatch(usize, Option<usize>),
    EditWorkFile(usize, String, usize),
    /// A batched comment asked now, as it was batched; or taken out of the
    /// batch.
    SendNow,
    Unbatch,
    /// The batch sent: what is asked in way `0`, together, in one ask; or,
    /// `1`, each in an ask of its own.
    SendBatch(Way, bool),
    /// Comment (change, id) put in the batch, or taken out, from the
    /// banner's menu.
    Toggle(String, String),
    OpenStream,
    AskStop(String),
    Stop(String),
    /// The try push a comment links to, followed (`try_push::monitor`).
    Monitor(String),
    /// The worktree run `0` worked in kept for you, as its agent left it,
    /// from its review (`ask::keep`).
    KeepWorkspace(String),
    /// The worktree kept for you as run `0` left it given back to the
    /// agents, its comments unlocked (`ask::unlock`).
    UnlockWorkspace(String),
    /// Where the worktree kept for you as run `0` left it is, said whole.
    ShowKept(String),
    /// Run `0`'s claude gave its result but has not exited: the dialog of
    /// the processes under it, to kill one (`kill_menu`); process `1`
    /// killed, it alone, as the dialog showed it, by its command line `2`.
    AskKill(String),
    Kill(String, u32, String),
    GoToOpened,
    /// The comment the cursor is on and those its answer opened closed,
    /// once asked: comment (change, id), as it was asked about.
    AskCloseOpened,
    CloseOpened(String, String),
    GoToOrigin,
    NoteHistory,
    AskCloseComment,
    /// Every open comment of the stack that can be closed, closed, once
    /// asked: those with the agent, or whose reply waits for your review,
    /// stay open.
    AskCloseAll,
    CloseAll,
    /// The comment the cursor is on closed, once asked: comment (change,
    /// id), as it was asked about.
    CloseComment(String, String),
    /// A closed comment open again, as it was.
    Reopen,
    ShowMenu,
    SetShow(Show),
    /// The code drawn as `0` from now on, picked in the menu of 1.
    View(Layout),
    Undo,
    Redo,
    EditList,
    Tree,
    EditFrom(usize),
    WhatChanged(usize),
    History,
    Versions,
    UseVersion(String),
    /// A new database, the history before this rev left out.
    AskTrim(usize),
    Trim(usize),
    /// A question on the history's record `rev`, for the agent to answer.
    AskAbout(usize),
    /// The comments on the history's record `rev`.
    GoToAbout(usize),
    /// Comment (change, id), from the banner's menu.
    GoToComment(String, String),
    /// The history, at its record `rev`.
    GoToHistory(usize),
    /// Patch `0` (from 1) of the stack, a comment's `@p2` names.
    GoToPatch(usize),
    Whole(bool),
    MarkRead,
    MarkUnread,
    /// The stack pulled from Phabricator: every revision its patches name,
    /// their parents, and those stacked on top.
    #[cfg(feature = "moz-phab")]
    Pull,
    /// The revision of the patch of change `0` pulled from Phabricator, with
    /// its parents; with those stacked on it too, `1`.
    #[cfg(feature = "moz-phab")]
    PullPatch(String, bool),
    /// The pull of stack `0` waiting its turn, its run: what it waits for,
    /// and its drop; asked first; dropped.
    #[cfg(feature = "moz-phab")]
    PullMenu(String),
    #[cfg(feature = "moz-phab")]
    AskDropPull(String),
    #[cfg(feature = "moz-phab")]
    DropPull(String),
    /// What differs between the patch the middle shows and its revision's
    /// latest version on Phabricator, on a screen of its own.
    #[cfg(feature = "moz-phab")]
    Differs,
    /// The `Phabricator` menu of the stack, or of the patch picked: every
    /// item about Phabricator of it (`phab_menus`).
    #[cfg(feature = "moz-phab")]
    PhabMenu(PhabOf),
    /// Fetch the latest from Phabricator: every revision the stack's
    /// patches name, read and stored.
    #[cfg(feature = "moz-phab")]
    Fetch,
    /// The patch picked sent to Phabricator as work in progress, once what
    /// is sent is worked out and seen: its dialog, or its review. Then
    /// sent, or nothing sent; the review's code side by side (true), or
    /// unified.
    #[cfg(feature = "moz-phab")]
    Submit,
    /// The title, summary and parent of the patch picked sent alone to its
    /// revision, open but not in work, once what is sent is worked out and
    /// seen on the review of a submit.
    #[cfg(feature = "moz-phab")]
    SubmitMeta,
    #[cfg(feature = "moz-phab")]
    SendSubmit,
    #[cfg(feature = "moz-phab")]
    CancelSubmit,
    /// The dialog of the views of the interdiffs, from the menu of the
    /// review of a submit, for its code.
    #[cfg(feature = "moz-phab")]
    SubmitViews,
    /// The submit of a patch read and waiting in the banner, (stack,
    /// change): its dialog, or its review, opened; or dropped, nothing sent.
    #[cfg(feature = "moz-phab")]
    OpenSubmit(String, String),
    #[cfg(feature = "moz-phab")]
    DropSubmit(String, String),
    Runs,
    Search,
    Stacks,
    AskDeleteStack,
    DeleteStack,
    Transcript(String),
    /// What to do with a comment written: save it, without asking.
    Save,
    /// A comment written again but left as it was: the editor closed on it.
    LeaveAsItIs,
    ThrowAway,
    /// What was changed of a comment written again thrown away.
    ThrowChanges,
    KeepWriting,
    /// The Configure screen opened: every setting, to change.
    Configure,
    /// On the Configure screen: setting `0` written in the file of column
    /// `1`, set to `2`; its value typed there; taken out of it.
    SetSetting(String, Column, String),
    EditSetting(String, Column),
    UnsetSetting(String, Column),
    /// On the Configure screen: a test notice sent to stacked web's pages;
    /// their bell rung once.
    TestNotice,
    TestBell,
    Quit,
}

/// What `action` does, to follow "Press Enter to".
fn about(action: &Action) -> String {
    match action {
        Action::Line | Action::Cancel => "change nothing".into(),
        Action::Said => "nothing: it says what it says".into(),
        Action::NewStack if cfg!(feature = "moz-phab") => "make a new stack: from the workspace's commits, from Phabricator's revisions, or by the agent".into(),
        Action::NewStack => "make a new stack: from the workspace's commits, or by the agent".into(),
        Action::FromWorkspace => "import a stack from the workspace: its branch, another branch, or a range, its staged and unstaged changes on top if checked".into(),
        Action::ImportBranches => "import another branch of the workspace, on its upstream".into(),
        Action::ImportByHand => "type a range of the workspace to import, said as it is typed: main..HEAD".into(),
        Action::ImportWith(true) => "take the staged changes too, as a patch on top, when what is imported ends at HEAD".into(),
        Action::ImportWith(false) => "take the unstaged changes too, as a patch on top, when what is imported ends at HEAD".into(),
        Action::ImportRange(r) => format!("see the stack {r} makes, before it is imported"),
        Action::ImportIt => "import it: the stack is made, and shown".into(),
        Action::BuildIn(Some(w)) => format!("ask in the workspace {w}, shared by every stack of the repository: the ask waits its turn if another works in it"),
        Action::BuildIn(None) => "type the name of a new workspace, or of one made, and ask there".into(),
        Action::NameImport => "give the stack it makes another name".into(),
        Action::AgentStack => "make a stack, empty, on HEAD of the workspace, then say in a comment on it what the agent should make of it, to ask the agent".into(),
        #[cfg(feature = "moz-phab")]
        Action::FromPhabricator => {
            "pull a new stack from Phabricator: a revision, with those it stacks on, and those stacked on it while one is open; the stack is made empty, and what the pull brings waits for your review, accepting it making the patches".into()
        }
        Action::Open => "read this patch".into(),
        Action::GoToNote => "go to this comment".into(),
        Action::MovePatch => "pick this patch up and put it elsewhere in the stack".into(),
        Action::MoveHead(_) => {
            "pick HEAD of your checkout up: ↑↓ place it, never below a commit marked !, and Enter moves the checkout there, detached; your branch as it is".into()
        }
        Action::Reconcile => {
            "give each patch whose commit in your checkout is marked ≠ or ! that commit's whole message, as a new version: one edit, made by stacked with no agent, which joins the queue as an edit does and waits for your review in turn; the edits asked after it wait until you have reviewed it".into()
        }
        Action::AskDropReconcile(_) | Action::DropReconcile(_) => {
            "drop the reconcile with HEAD that waits its turn, as if it was never asked: nothing is taken from HEAD, nothing changes in the stack, and the marks stay; what waits after it in the queue goes on".into()
        }
        Action::EditPatch => "edit this patch in $EDITOR, as mail, opened where the cursor is".into(),
        Action::EditCode => "edit this file as the patch leaves it, in $EDITOR, opened at this line".into(),
        Action::EditAgain => "edit it again, as you left it; conflicts you resolved since are thrown away".into(),
        Action::Resolve => "open the file of the patch that no longer applies in $EDITOR, as that patch would leave it on your edit: conflict markers show where the two disagree. Once it is resolved and saved without them, your edit and what you resolved go in the stack together".into(),
        Action::ThrowEdit => "throw your edit away, and the conflicts you resolved since".into(),
        Action::AskDrop => "drop this patch from the stack (undo brings it back)".into(),
        Action::Drop => "drop it".into(),
        Action::AskDropFile(file) => format!(
            "drop this patch's changes to {file}: the patch without them lands for your review, as an edit by hand does, once the patches after it are seen to still apply on it"
        ),
        Action::DropFile(_) => "drop them".into(),
        Action::PutBug(_, n) => format!("put bug {n} in the patch's title, as moz-phab writes it: a new version of the patch, its message alone changed"),
        Action::WrapMessages(at) => {
            let (messages, lands) = match at.len() {
                1 => ("message", "the patch's new version lands"),
                _ => ("messages", "the patches' new versions land together"),
            };
            format!(
                "wrap the long lines of the {messages} of {}: each paragraph of prose with a line longer than the width is filled again to it, its words in their order, and the title, code, quoted lines and trailers stay as they are; {lands} for your review, as an edit by hand does",
                crate::head::patches_said(at)
            )
        }
        Action::Lint => {
            "lint the stack with its checkout's linter, patch by patch from the bottom, away from the screen, in a worktree of the stack's own: each patch's fixes are folded into it; from the first patch whose fixes would keep one above from applying, they go in a patch at the end instead; all of it lands for your review as one change, with what the linter reported and did not fix".into()
        }
        Action::CommentStack => "create a comment on the stack, for the agent to work on the whole stack".into(),
        Action::CommentPatch => "create a comment on this patch as a whole".into(),
        Action::CommentHead => "create a comment on HEAD's commit as a whole: it stays on that commit, by its hash, whatever HEAD does since".into(),
        Action::ReadHead => "read HEAD's interdiff, the stack diff from the stack to HEAD, in the middle, where Enter on a line comments on it".into(),
        Action::CommentLine => "create a comment on this line".into(),
        Action::Reply => "reply to this comment".into(),
        Action::CommentInEditor => "write it in $EDITOR".into(),
        Action::EditMine => "edit what you said last, or add to it".into(),
        Action::EditMineInEditor => "write what you said last again, in $EDITOR".into(),
        Action::EditTurn(_) => "edit the turn of the thread the cursor is on, whoever wrote it: the agent is told it as you leave it".into(),
        Action::EditTurnInEditor(_) => "edit the turn of the thread the cursor is on, in $EDITOR".into(),
        Action::Rewind(_) => {
            "rewind the conversation from your turn: what you write takes the place of that turn and of every turn after it".into()
        }
        Action::RewindInEditor(_) => "rewind the conversation from your turn, in $EDITOR".into(),
        Action::Collapse => "show this comment in the middle as one quiet line, until you expand it".into(),
        Action::Expand => "show this comment whole again".into(),
        Action::TakeReply(..) => "accept this reply: it goes into its thread now, out of the review of what it landed with".into(),
        Action::Review(..) => "review what landed, the agent's work or the comments pulled from Phabricator: accept or reject each part of it".into(),
        Action::MarkPart(true) => "mark this part accepted: it is applied when the review closes".into(),
        Action::MarkPart(false) => "mark this part rejected: it is dropped when the review closes".into(),
        Action::MarkOpened(true) => "mark every comment this work opened accepted".into(),
        Action::MarkOpened(false) => "mark every comment this work opened rejected".into(),
        Action::MarkReplies(true) => "mark every reply of this work accepted".into(),
        Action::MarkReplies(false) => "mark every reply of this work rejected".into(),
        Action::MarkOps(true) => "mark every operation of the change accepted: the stack takes the change whole when the review closes".into(),
        Action::MarkOps(false) => {
            "mark every operation of the change rejected: the stack stays as it is when the review closes, and the comments of the work are rejected with it".into()
        }
        Action::MarkOpsWith(_, true) => "mark these operations accepted together: accepted alone, the one you marked would leave a stack that does not apply".into(),
        Action::MarkOpsWith(_, false) => "mark these operations rejected together: rejected alone, the one you marked would leave a stack that does not apply".into(),
        Action::ReviewSave => "save your marks and leave: the review goes on from them when you open it again".into(),
        Action::ReviewDiscard => "leave, throwing away the marks you made since you opened the review".into(),
        Action::ReviewClose(None) => "close the review: what you accepted is applied, what you rejected is dropped for good".into(),
        Action::ReviewClose(Some(true)) => "accept every part not marked yet, then close the review".into(),
        Action::ReviewClose(Some(false)) => "reject every part not marked yet, then close the review".into(),
        Action::AskReviewClose(true) => "accept every part not marked yet, then close the review, once you say so".into(),
        Action::AskReviewClose(false) => "reject every part not marked yet, then close the review, once you say so".into(),
        Action::CloseAsking(_, true) => {
            "close this comment as the review closes, done with: its replies, which go with it, are accepted (Filter comments…, closed, lists it, to reopen)".into()
        }
        Action::CloseAsking(_, false) => "keep this comment open when the review closes; its replies as they were".into(),
        Action::Answer(_) => "answer the agent's reply: the work goes back to the agent with your answer after the reply".into(),
        Action::ReplyOpened(_) => {
            "reply to this comment the agent opened: it is a comment you wrote in this review from then on, your reply after it, saved or sent back with the work as you mark it".into()
        }
        #[cfg(feature = "try-push")]
        Action::AnswerTask(_) => {
            "answer why the agent selected this task: the work goes back to the agent with your answer, and asked as a try push again, the agent selects the tasks again".into()
        }
        #[cfg(feature = "try-push")]
        Action::MarkTasks(true) => "mark every task the agent selected accepted: each is pushed to try when the review closes".into(),
        #[cfg(feature = "try-push")]
        Action::MarkTasks(false) => "mark every task the agent selected rejected: none of them is pushed to try".into(),
        Action::ToolState(_, crate::refusals::Allow::Refused) => "refuse this tool: the agent is not let use it, and nothing is saved".into(),
        Action::ToolState(_, crate::refusals::Allow::Work) => {
            "allow this tool for this work: every round of it may use it until its review closes, sent back, followed up or asked again; nothing is saved".into()
        }
        Action::ToolState(_, crate::refusals::Allow::Always) => {
            "allow this tool from now on: once the work is sent back or its review closes, the rule is saved in the checkout's own .stacked/local.toml, for every ask of this kind".into()
        }
        Action::ToolRule(..) => "allow the tool with this rule instead, narrower or wider, as it is marked".into(),
        Action::AnswerTool(_) => "answer what the agent said of this tool: the work goes back to the agent with your answer".into(),
        Action::MarkAnswer(_, crate::held::AnswerMark::Keep) => {
            "keep this answer once the change is accepted: it goes on as it is, or waits for your review as it is, on the stack it was asked on, and its reply's heading then says how many edits old that stack is".into()
        }
        Action::MarkAnswer(_, crate::held::AnswerMark::Restart) => {
            "restart this answer once the change is accepted: it is asked again on the stack the change makes, its agent stopped first if it still works, and shown what it brought back if it landed".into()
        }
        Action::MarkAnswer(_, crate::held::AnswerMark::Stop) => {
            "stop this answer once the change is accepted: its agent is stopped if it still works, or what it brought back is thrown away unseen, and its comment stays open, not asked again".into()
        }
        Action::MarkAnswers(crate::held::AnswerMark::Keep) => "mark every answer made on the stack before the change kept".into(),
        Action::MarkAnswers(crate::held::AnswerMark::Restart) => "mark every answer made on the stack before the change restarted".into(),
        Action::MarkAnswers(crate::held::AnswerMark::Stop) => "mark every answer made on the stack before the change stopped".into(),
        Action::EditYours => "write it again: what you said last in your comment, or your answer to the agent's reply".into(),
        Action::AskTakeYoursBack | Action::TakeYoursBack => "take it back: it does not go back to the agent with the work".into(),
        Action::SendYours(true) => "send it back to the agent with the work: the work is then neither accepted nor rejected, but sent back".into(),
        Action::SendYours(false) => "save it: it does not go back with the work, and stays an ordinary open comment once the review closes".into(),
        Action::AskRejectWork(_) | Action::RejectWork(_) => {
            "reject every part of this work not marked yet, then close its review: what you rejected is dropped for good, and what you accepted is applied".into()
        }
        Action::AskClose => "close the review, once you say so: what you accepted is applied, and what that asks again, or stops, is said first".into(),
        Action::ReviewCloseStop(_) => "close the review, and stop the build and test of the stack as it was".into(),
        Action::AskingAll => "pick whether the comments that asked are kept open or closed when the review closes: ← → or Enter".into(),
        Action::HeadSync => {
            "pick whether HEAD of your checkout moves to the top of the stack as the review leaves it, once its change is accepted: ← → or Enter".into()
        }
        Action::ShowRef(_) => "preview the lines the agent points at: Enter there goes to them".into(),
        Action::GoToPointed(..) => "go to the comment this points at; closed, read it as it was".into(),
        Action::ShowLink(_) => "show the web link whole: Enter there opens it in your browser".into(),
        Action::ShowWork(_) => "open the work as it was when it was sent back, to read: what it changed of the stack, else its replies".into(),
        Action::OpenLink(url) => format!("open {url} in your browser"),
        Action::Named => {
            "go to the reference (@r1) or the patch (@p2) this line names: a comment, a patch, or lines or a web link previewed; a patch that left the stack (@p2@s120), the history where it left; naming several, pick one".into()
        }
        Action::AttachRef => {
            "attach a reference to the comment: another comment of the stack, lines of a file, or a web link; what you write names it @r1, several @r{1,2}, all @r*".into()
        }
        Action::AttachComment(..) => "attach this comment: the agent reads it with yours, open or closed".into(),
        Action::AttachLines => "attach lines of a file, as a patch leaves it, as the base has it, or as the whole stack leaves it".into(),
        Action::AttachLink => {
            "attach a web link, https://… or http://…, for what nothing in the stack says: the agent is told it, and need not read it".into()
        }
        Action::DetachRef => "detach a reference from the comment".into(),
        Action::Detach(_) => "detach this reference: a mention of it then names nothing".into(),
        Action::AskAgent(AskOf::SendBack(_)) => {
            "open the dialog that sends this work back to the agent with what you wrote in the review: there, ← → on each line, or the list Enter opens there, set what the agent may do and how hard it works, both unset at first. A permission that changes the stack rejects this work, and the agent's new work lands in its place; one that only reads asks a follow-up, this work staying waiting for your review, and what the follow-up brings back comes into this review. Then Send Now sends it, and Cancel sends nothing".into()
        }
        Action::AskAgent(about) => {
            let what = match about {
                AskOf::Comment(..) => "asks the agent about this comment",
                AskOf::Listed { .. } => "asks the agent about every comment listed",
                AskOf::Written { changed: true } => "saves the comment, then asks the agent about it",
                AskOf::Written { changed: false } => "asks the agent about the comment as it is",
                AskOf::SendBack(_) => "sends this work back to the agent",
            };
            format!(
                "open the dialog that {what}: there, ← → on each line, or the list Enter opens there, set what the agent may do and how hard it works, both unset at first; then Ask Now asks, Ask Later puts the ask in the batch, and Cancel asks nothing"
            )
        }
        Action::AskUnsend(..) | Action::Unsend(..) => "take this comment's ask back from the agent's queue: the ask is not sent, and the comment stays open".into(),
        Action::EditWorkList => {
            "edit the stack this work makes as a list, as `git rebase -i` does, in $EDITOR: saved, it lands in place of this work, which is rejected, its replies and comments going with it".into()
        }
        Action::EditWorkPatch(at, line) => format!(
            "edit patch {} as this work leaves it, as mail in $EDITOR{}: saved, it lands in place of this work, which is rejected, its replies and comments going with it",
            at + 1,
            if line.is_some() { ", opened where the cursor is" } else { "" }
        ),
        Action::EditWorkFile(at, file, _) => format!(
            "edit {file} as patch {} of this work leaves it, in $EDITOR where the item picks, opened at this line: saved, it lands in place of this work, which is rejected, its replies and comments going with it",
            at + 1
        ),
        Action::SendNow => "ask the agent about it now, as it was batched, without waiting for the rest of the batch".into(),
        Action::Unbatch => "take it out of the batch: it is not sent".into(),
        Action::SendBatch(Way::Change, _) => {
            "send the batched edits to a single agent, in one ask: from more than one patch, it may change the whole stack".into()
        }
        Action::SendBatch(Way::Experiment, _) => {
            "send the batched experiments to a single agent, in one ask, with the whole stack: what it changes waits for your review, rejected until you accept it".into()
        }
        Action::SendBatch(Way::Answer, false) => "send the batched questions to a single agent, in one ask, to answer only".into(),
        Action::SendBatch(Way::Answer, true) => "send each batched question to an agent of its own, all at once, to answer only".into(),
        Action::SendBatch(Way::Test, _) => "send each batched build and test, each an ask of its own, one after the other".into(),
        #[cfg(feature = "try-push")]
        Action::SendBatch(Way::Try, _) => {
            "send each batched try push, each an ask of its own: the agent selects its CI tasks, which wait for your review".into()
        }
        #[cfg(feature = "moz-phab")]
        Action::SendBatch(Way::Bug, _) => {
            "send each batched bug to draft, each an ask of its own: the agent drafts the bug, which waits for your review".into()
        }
        Action::Toggle(..) => "put this comment in the batch, to be sent with it, or take it out".into(),
        Action::OpenStream => "read what the agent is writing".into(),
        Action::Monitor(_) => "follow the try push this comment links to, as stacked follows its own: the comment is locked until you stop following it, and a reply on it tells when the push is done".into(),
        Action::AskStop(_) | Action::Stop(_) => "stop the agent: the ask lands as failed".into(),
        Action::KeepWorkspace(_) => {
            "keep the workspace this ask worked in for you, as its agent left it, to look at by hand: no ask takes it, stacked neither moves nor removes it, and the comments it was about stay locked, even once the review closes, until you unlock it from the comment's menu".into()
        }
        Action::UnlockWorkspace(_) => {
            "unlock the workspace kept for you: the agents may take it again, the next ask of its kind moving it as it moves any, and the comments it was about are unlocked".into()
        }
        Action::ShowKept(_) => "see where the workspace kept for you is, its path whole".into(),
        Action::AskKill(_) => {
            "pick one process that claude started, to kill it: claude gave its answer but has not exited, as something it started still runs (an MCP server that does not stop), and the ask lands only once claude exits; Stop would land it as failed, its answer lost".into()
        }
        Action::Kill(..) => "send this process SIGTERM, it alone: once claude exits, the ask lands with the answer it gave".into(),
        Action::GoToOpened => "go to the comments its answer opened".into(),
        Action::AskCloseOpened | Action::CloseOpened(..) => "close it and the comments its answer opened".into(),
        Action::GoToOrigin => "go to where it was before it moved to the stack".into(),
        Action::NoteHistory => "read every state this comment has been in".into(),
        Action::AskCloseComment | Action::CloseComment(..) => "close this comment, done with: it leaves the comments shown (Filter comments…, closed, lists it, to reopen)".into(),
        Action::Reopen => "reopen this comment, as it was when it was closed".into(),
        Action::AskCloseAll | Action::CloseAll => {
            "close every open comment of the stack, done with, asked first: those with the agent, or whose reply waits for your review, stay open; Filter comments…, closed, lists them, to reopen each".into()
        }
        Action::ShowMenu => {
            "pick which comments both panes show, on every patch and on the stack, kept for the stack: each choice counts the comments the middle shows now, as the menu's title says".into()
        }
        Action::SetShow(s) => format!("show the comments {}", s.name()),
        Action::View(Layout::Unified) => "draw the code unified: in one column, the lines removed over the lines added in their place".into(),
        Action::View(Layout::Split) => {
            "draw the code side by side: the old side on the left and the new side on the right, line by line".into()
        }
        Action::View(Layout::Compact) => {
            "draw the code side by side, compact: each side a pane of its own, with no gap where the other side has more, the two scrolled together or one alone".into()
        }
        Action::View(Layout::Halves) => {
            "draw the patch twice, unified in each half of the middle: each half has its own cursor and scroll, its own search, reading and whole files, and ← → go from one half to the other".into()
        }
        Action::Undo => "go back to the stack before this edit".into(),
        Action::Redo => "make that edit again".into(),
        Action::EditList => "edit the stack as `git rebase -i` does, in $EDITOR".into(),
        Action::Tree => "see every state of the stack, and edit from any".into(),
        Action::EditFrom(rev) => format!("edit from @{rev}"),
        Action::WhatChanged(rev) => format!("read what the edit that made @{rev} changed"),
        Action::History => "read what changed the stack, newest first, each with its stack diff".into(),
        Action::Versions => "see every version of this patch, and what changed from one to the next".into(),
        Action::UseVersion(_) => "put this version back in the stack".into(),
        Action::AskAbout(rev) => format!("write a question on @{rev}, for the agent to answer: it may open comments, it changes nothing"),
        Action::GoToAbout(rev) => format!("go to the comments on @{rev}, among the stack's"),
        Action::GoToComment(..) => "go to this comment".into(),
        Action::GoToHistory(rev) => format!("go to @{rev} in the stack's history"),
        Action::GoToPatch(k) => format!("go to patch {k} of the stack"),
        Action::AskTrim(rev) | Action::Trim(rev) => {
            format!("write a new database, its history from @{rev} on, before it its start; this one is not changed")
        }
        Action::Whole(true) => "read this version whole".into(),
        Action::Whole(false) => "read what changed from the version before".into(),
        Action::MarkRead => "mark this block as read".into(),
        Action::MarkUnread => "mark this block as unread".into(),
        #[cfg(feature = "moz-phab")]
        Action::Pull => {
            "pull the stack from Phabricator: every revision its patches name, with the revisions they stack on that the stack does not hold, and those stacked on top; their latest diffs, titles and summaries, as new versions or new patches, and the reviewers' comments, all of it waiting for your review".into()
        }
        #[cfg(feature = "moz-phab")]
        Action::PullPatch(_, false) => {
            "pull this patch's revision from Phabricator, with the revisions it stacks on that the stack does not hold: what is new waits for your review".into()
        }
        #[cfg(feature = "moz-phab")]
        Action::PullPatch(_, true) => {
            "pull this patch's revision from Phabricator, with the revisions it stacks on that the stack does not hold, and those stacked on it: what is new waits for your review".into()
        }
        #[cfg(feature = "moz-phab")]
        Action::PullMenu(_) => "see what the pull from Phabricator waits for, to drop it".into(),
        #[cfg(feature = "moz-phab")]
        Action::AskDropPull(_) | Action::DropPull(_) => {
            "drop the pull from Phabricator that waits its turn, as if it was never asked: what it read stays stored, nothing changes in the stack; what waits after it in the queue goes on".into()
        }
        #[cfg(feature = "moz-phab")]
        Action::Differs => "see what differs between Phabricator's latest version of this patch's revision and this version, on a screen of its own: the title and summary as a submit sends them, and the code".into(),
        #[cfg(feature = "moz-phab")]
        Action::PhabMenu(PhabOf::Patch) => {
            "open the menu of what can be done on Phabricator with this patch: open its revision in your browser, send it, see what differs from its revision, pull that revision, and fetch the latest from Phabricator".into()
        }
        #[cfg(feature = "moz-phab")]
        Action::PhabMenu(PhabOf::Stack) => {
            "open the menu of what can be done on Phabricator with the stack: pull it, drop the pull that waits its turn, and fetch the latest from Phabricator".into()
        }
        #[cfg(feature = "moz-phab")]
        Action::Fetch => {
            "fetch the latest from Phabricator: every revision the stack's patches name, read now and stored in the database, which the Phabricator lines and the patches pane then show, with how long ago it was fetched; stacked reads nothing of Phabricator by itself".into()
        }
        #[cfg(feature = "moz-phab")]
        Action::Submit => "send this patch alone to Phabricator as work in progress, in Changes Planned: as a new revision, or as a new diff of the revision its message names, once you have seen what is sent, against the revision as it was last fetched, which is fetched first where it is not stored".into(),
        #[cfg(feature = "moz-phab")]
        Action::SubmitMeta => "send the title, summary and parent of this patch to its revision on Phabricator, once you have seen what is sent, against the revision as it was last fetched: only what differs is sent, and no new diff, as the revision is not in work, so its status stays as it is".into(),
        #[cfg(feature = "moz-phab")]
        Action::SendSubmit => "send it to Phabricator as it is shown here, nothing read of Phabricator first".into(),
        #[cfg(feature = "moz-phab")]
        Action::CancelSubmit => "go back: leave the review of what is sent as it is, and its line stays in the banner".into(),
        #[cfg(feature = "moz-phab")]
        Action::SubmitViews => {
            "pick how the code of what is sent is drawn, in the dialog of the views of the interdiffs: compared as two diffs, Phabricator's and the one sent, as an interdiff, in a column per version or side by side; or as the code, each file as both leave it, unified, side by side, or side by side and compact".into()
        }
        #[cfg(feature = "moz-phab")]
        Action::OpenSubmit(..) => "see what this submit sends to Phabricator, as it was read, to send it or not".into(),
        #[cfg(feature = "moz-phab")]
        Action::DropSubmit(..) => "reject sending to Phabricator: nothing is sent, the read is dropped, and its line leaves the banner".into(),
        Action::Runs => "see the agent's asks and the pulls, and what came of them".into(),
        Action::Search => "search the comments, the patches and the files they touch, and the history: what is found is listed as it is found, and enter goes to it".into(),
        Action::Stacks => "switch to another stack".into(),
        Action::AskDeleteStack | Action::DeleteStack => "delete this stack (undo brings it back)".into(),
        Action::Transcript(_) => "see what the agent wrote".into(),
        Action::Save => "save the comment".into(),
        Action::LeaveAsItIs => "close the editor: the comment stays as it is".into(),
        Action::ThrowAway => "throw what you wrote away".into(),
        Action::ThrowChanges => "throw your changes away: the comment stays as it was".into(),
        Action::KeepWriting => "go back to writing".into(),
        Action::Configure => {
            "open the Configure screen: every setting, what the global file and this checkout's local file give it, and what is in effect, each to change there".into()
        }
        Action::SetSetting(key, column, value) => format!("write {key} = {value} in {}", column.file()),
        Action::EditSetting(key, column) => format!("type the value of {key}, to write it in {}", column.file()),
        Action::UnsetSetting(key, column) => format!("take {key} out of {}: what is in effect is then the other file's, else the default", column.file()),
        Action::TestNotice => "send stacked web's page a test notice, shown as the system's banner even while you look at the page".into(),
        Action::TestBell => "have stacked web's page ring its bell once, at the level in effect, even while you look at the page".into(),
        Action::Quit => "quit: the agent's asks carry on".into(),
    }
}

impl Item {
    fn new(label: impl Into<String>, action: Action) -> Item {
        Item {
            label: label.into(),
            action,
            enabled: true,
            choices: Vec::new(),
            check: None,
        }
    }

    /// With a box before its label, checked if `on`.
    fn checked(mut self, on: bool) -> Item {
        self.check = Some(on);
        self
    }

    /// Offered, but only to be chosen if `ok`.
    fn when(mut self, ok: bool) -> Item {
        self.enabled = ok;
        self
    }

    /// With `choices`, a dropdown after those it has.
    fn with(mut self, choices: Choices) -> Item {
        self.choices.push(choices);
        self
    }

    fn line() -> Item {
        Item {
            label: String::new(),
            action: Action::Line,
            enabled: false,
            choices: Vec::new(),
            check: None,
        }
    }

    /// What its row says: its label, then its dropdowns, which start past
    /// `pad` columns (the menu's first dropdowns in one column); and where
    /// a click picks in them: for each choice drawn, its dropdown, which
    /// one it is, where it starts in the row and how wide it is; for a
    /// dropdown drawn as one, the whole of it, picking the next, round past
    /// the last.
    pub fn row(&self, pad: usize) -> (String, Vec<(usize, usize, usize, usize)>) {
        let mut text = match self.check {
            Some(on) => format!("{} {}", if on { "[x]" } else { "[ ]" }, self.label),
            None => self.label.clone(),
        };
        let mut at = Vec::new();
        if !self.choices.is_empty() {
            let width = text.chars().count();
            text.extend(std::iter::repeat_n(' ', pad.saturating_sub(width)));
        }
        for (d, c) in self.choices.iter().enumerate() {
            text.push_str("    ");
            let start = text.chars().count();
            match c.named {
                Some(name) => {
                    let one = format!("{name} [{}]", c.list[c.picked].shown);
                    at.push((d, c.after(), start, one.chars().count()));
                    text.push_str(&one);
                }
                None => {
                    for (k, ch) in c.list.iter().enumerate() {
                        if k > 0 {
                            text.push_str("  ");
                        }
                        let one =
                            format!("{} {}", if k == c.picked { "[x]" } else { "[ ]" }, ch.shown);
                        at.push((d, k, text.chars().count(), one.chars().count()));
                        text.push_str(&one);
                    }
                }
            }
        }
        (text, at)
    }

    /// What Enter on it does: the action of the first pick that has one,
    /// else its own.
    pub fn doing(&self) -> Action {
        self.choices
            .iter()
            .find_map(|c| c.list[c.picked].action.clone())
            .unwrap_or_else(|| self.action.clone())
    }

    /// The effort it asks the agent at, as its dropdown picks it, if it
    /// asks.
    pub fn effort(&self) -> Option<Effort> {
        self.choices
            .iter()
            .find(|c| c.of == EFFORT)
            .and_then(|c| Effort::parse(c.pick()))
    }

    /// The model it asks the agent with, as its dropdown picks it, if it
    /// asks.
    pub fn model(&self) -> Option<Model> {
        self.choices
            .iter()
            .find(|c| c.of == MODEL)
            .and_then(|c| Model::parse(c.pick()))
    }
}

impl Menu {
    /// `items`, with lines only between groups, the first that can be
    /// chosen selected. `note` is shown if some cannot be chosen.
    fn new(title: impl Into<String>, items: Vec<Item>, note: Option<String>) -> Menu {
        let mut out: Vec<Item> = Vec::new();
        for item in items {
            if item.action == Action::Line && out.last().is_none_or(|l| l.action == Action::Line) {
                continue;
            }
            out.push(item);
        }
        while out.last().is_some_and(|l| l.action == Action::Line) {
            out.pop();
        }
        // An item grayed, or a choice of one: the note says why.
        let blocked = out.iter().any(|i| {
            (!i.enabled && i.action != Action::Line)
                || i.choices
                    .iter()
                    .any(|c| c.list.iter().any(|ch| !ch.enabled))
        });
        Menu {
            title: title.into(),
            sel: out.iter().position(|i| i.enabled).unwrap_or(0),
            items: out,
            note: note.filter(|_| blocked),
            painted: Vec::new(),
            at: None,
            choice: 0,
            top: 0,
            wheeled: false,
        }
    }

    /// `lines` said under what the note says already, each in its parts'
    /// own styles rather than in the note's colour; the note reads them as
    /// text.
    fn say_parts(&mut self, lines: Vec<Parts>) {
        let mut said: Vec<String> = self
            .note
            .as_deref()
            .map_or(vec![], |n| n.lines().map(String::from).collect());
        for parts in lines {
            said.push(parts.iter().map(|(text, _)| text.as_str()).collect());
            self.painted.push((said.len() - 1, parts));
        }
        self.note = (!said.is_empty()).then(|| said.join("\n"));
    }

    /// A question: `yes` or `no`, with `no` selected if `careful`.
    fn ask(title: impl Into<String>, yes: Item, no: &str, careful: bool) -> Menu {
        let mut m = Menu::new(title, vec![yes, Item::new(no, Action::Cancel)], None);
        if careful {
            m.sel = 1;
        }
        m
    }

    /// Selects the next item that can be chosen, down or up, around the
    /// ends: ← → pick in its first dropdown.
    fn step(&mut self, down: bool) {
        let n = self.items.len();
        for k in 1..=n {
            let i = if down {
                (self.sel + k) % n
            } else {
                (self.sel + n - k) % n
            };
            if self.items[i].enabled {
                (self.sel, self.choice) = (i, 0);
                return;
            }
        }
    }

    pub fn chosen(&self) -> Option<&Item> {
        self.items.get(self.sel).filter(|i| i.enabled)
    }

    /// The dropdown of the item selected that ← → pick in, if it has one.
    fn dropdown_mut(&mut self) -> Option<&mut Choices> {
        let at = self.choice;
        let c = &mut self.items.get_mut(self.sel).filter(|i| i.enabled)?.choices;
        let last = c.len().saturating_sub(1);
        c.get_mut(at.min(last))
    }
}

/// What a key asks for that the event loop must do: run $EDITOR, which
/// needs the terminal back, or quit.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    None,
    Quit,
    /// The patch as mail, opened at `line` if one is known.
    EditPatch {
        line: Option<usize>,
    },
    /// `file` as the patch leaves it, at `line`, where the stack's menus
    /// say it is edited; from `again`, an edit not taken before, if given.
    EditCode {
        file: String,
        line: usize,
        again: Option<ops::Kept>,
    },
    EditTodo,
    EditComment(Target),
    /// The conflict a later patch has with an edit not taken, resolved by
    /// hand in $EDITOR.
    Resolve,
    /// An edit by hand of what landed work `run` makes of the stack, from
    /// its review: `edit` says what of it.
    EditWork {
        run: String,
        edit: WorkEdit,
    },
}

/// What an edit by hand in the review of landed work edits, of the stack
/// the work makes: the stack as a list, the patch at a place as mail
/// (opened at `line` if one is known), or a file of it at a line (from
/// `again`, an edit not taken before).
#[derive(Debug, Clone, PartialEq)]
pub enum WorkEdit {
    List,
    Mail {
        at: usize,
        line: Option<usize>,
    },
    Code {
        at: usize,
        file: String,
        line: usize,
        again: Option<ops::Kept>,
    },
}

/// Where the cursor is to go once the rows are built: to a comment, or to
/// a line.
#[derive(Debug, Clone, PartialEq)]
enum Want {
    Note(String),
    Line(String),
    /// A line of the patch's message, of its diff, from 0.
    Msg(usize),
    Diff(usize),
    /// The row of file `path` nearest its line, from 1.
    Near(String, usize),
    /// The name of file `path`, at the top of the middle.
    File(String),
}

/// A text to read, on a screen of its own.
#[derive(Debug, Clone)]
pub struct TextView {
    pub title: String,
    pub lines: Vec<Parts>,
    pub scroll: usize,
    back: Screen,
    /// A text of interdiffs: what to draw it again from, in another view of
    /// them or at another width (`InterText`).
    inter: Option<InterText>,
}

/// What a text screen of interdiffs shows, to draw it again from: what
/// differs from Phabricator, or what an edit changed; what each line drawn
/// shows with the others of its stop of the cursor (`interdiffs::Seen`),
/// none for a heading; the width and view it was drawn in, each file of the
/// change whole or not, its lines every one or only what the patches
/// changed, and how many changes were read then; and, drawn again, the top
/// line it was drawn from and the place of what it shows that top line was
/// on (`interdiffs::locate`).
#[derive(Debug, Clone)]
struct InterText {
    of: Inter,
    at: Vec<interdiffs::Seen>,
    built: (usize, InterLayout, bool, InterLines, u64),
    kept: Option<(usize, interdiffs::At)>,
}

/// A text screen of interdiffs, drawn: its title, its lines, and what each
/// shows (`InterText`).
type InterDrawn = (String, Vec<Parts>, Vec<interdiffs::Seen>);

/// What History…'s stack diff was drawn from: the stacks diffed, the
/// width, the view of its interdiffs, each file of the change whole or not,
/// its lines every one or only what the patches changed, and how many
/// changes were read then (`change::Reader::ended`).
type HistBuilt = (
    Option<usize>,
    Option<usize>,
    usize,
    InterLayout,
    bool,
    InterLines,
    u64,
);

/// What a text screen of interdiffs shows: what differs between the patch
/// the middle shows and its revision on Phabricator; what the edit that
/// made stack `0` changed; or what work sent back changed of the stack.
#[derive(Debug, Clone, PartialEq)]
enum Inter {
    #[cfg(feature = "moz-phab")]
    Differs,
    Changed(usize),
    /// Work sent back, as it was then: its stack diff from the state the
    /// stack was on as it was sent back.
    Work(Box<crate::refs::Work>),
}

impl TextView {
    /// What its lines read.
    pub fn texts(&self) -> Vec<String> {
        texts(&self.lines)
    }
}

pub use crate::config::{Pane, PatchesPane};
use crate::history::note_change;
pub use crate::history::{Diffed, Entry};

pub struct App {
    pub path: PathBuf,
    pub db: Db,
    /// The settings it runs with.
    pub cfg: crate::config::Config,
    pub stack: String,
    pub sel: usize,
    /// The left pane's cursor is on its header, the stack's place.
    pub on_stack: bool,
    /// The left pane's cursor is on HEAD's row (`on_head`), the patch
    /// picked as it was, the middle showing it still.
    head_row: bool,
    /// The cursor is on the banner saying what the agent's work on the
    /// stack is, above the panes: open, a line for each, the line
    /// `banner_sel` picked, from `banner_top` on shown. Where the cursor was
    /// is as it was, to go back to.
    pub on_banner: bool,
    pub banner_sel: usize,
    banner_top: usize,
    /// Where the cursor was in each pane, by what it showed: to come back
    /// to.
    places: places::Places,
    /// The review of what the agent brought back, being made.
    pub reviewing: Option<Reviewing>,
    /// A submit to Phabricator read, waiting on you: its dialog, or its
    /// review.
    #[cfg(feature = "moz-phab")]
    pub submitting: Option<Box<Submitting>>,
    /// The submits read and not sent, each waiting in the banner until you
    /// select it there: what each sends, and when it was read, in seconds
    /// since 1970. One a patch, the last asked.
    #[cfg(feature = "moz-phab")]
    pub submits: Vec<(crate::submit::Prepared, i64)>,
    /// The runs of the new stacks pulled from Phabricator that landed while
    /// another stack was shown: their lines in the banner of every stack,
    /// until each is reviewed.
    pulled_away: Vec<String>,
    /// The view of why Move HEAD does not move HEAD, open.
    pub head_why: Option<Box<HeadWhy>>,
    /// The Configure screen, open; the global file it reads and writes,
    /// the settings' file as `stacked config` finds it (`config::path`);
    /// where the editor runs, for its test buttons; and those pressed, for
    /// `stacked web` to send its pages.
    pub configuring: Option<Box<Configuring>>,
    pub config_file: PathBuf,
    pub host: Host,
    tested: Vec<Tested>,
    /// The search open, and the searches made before, newest first: kept
    /// for as long as the editor runs.
    pub searching: Option<Searching>,
    pub searches: Vec<String>,
    /// The searches of the middle made with `/`, the latest first: kept
    /// between runs too.
    pub finds: Vec<String>,
    /// While an item of a menu is done, the effort its dropdown picks, for
    /// the ask it makes.
    at_effort: Option<Effort>,
    /// While an item of a menu is done, the model its dropdown picks, for
    /// the ask it makes.
    at_model: Option<Model>,
    /// What the last check of whether the network reaches the agent found,
    /// for the ask dialog: where it was checked to reach, whether it did,
    /// and when it was checked (`reach::KEPT`).
    reached: Option<(crate::reach::Target, bool, Instant)>,
    pub focus: Focus,
    /// How the patches are shown, on the left: expanded, listing the files
    /// of the patch picked, or hidden.
    pub list: PatchesPane,
    /// The file the patches pane's cursor is on, listing files: of the
    /// patch of this id, its place among them (`files_of`). None, on the
    /// patch itself.
    file_sel: Option<(String, usize)>,
    /// Where the patches pane started when last drawn: it starts there
    /// again, and scrolls only as far as the entry the cursor is on needs
    /// to be in sight. None at first, and for another stack.
    patches_top: Option<ListTop>,
    /// How the comments are shown, on the right, when there are any.
    pub comments: Pane,
    /// The comment selected in the comments pane, of `notes()`.
    pub note_sel: usize,
    /// The comments pane's cursor is on its header.
    pub notes_head: bool,
    /// Where the comments pane started when last drawn, and the change
    /// whose comments it listed: as the patches pane's start, kept.
    notes_top: Option<(String, usize)>,
    pub layout: Layout,
    /// How the interdiffs are drawn, on every screen that shows one: picked
    /// with 1 there, and kept while the editor is open, the settings' at
    /// the start. And how wide the pane the screen draws its interdiffs in
    /// was last drawn: one too narrow for two sides draws them as
    /// interdiffs meanwhile, and the change unified. And the lines they are
    /// drawn with, in every view: every line, or only what the patches
    /// changed, picked there too, the settings' at the start.
    pub inter: InterLayout,
    pub inter_lines: InterLines,
    inter_w: std::cell::Cell<usize>,
    /// The change from one version of a patch to another, as a patch of its
    /// own, drawn with each file whole rather than as its hunks (`3`, on a
    /// screen of interdiffs drawing one); the changes read, by what they are
    /// read from, away from the screen; and of the bases they are read on,
    /// whether each can be read (`App::changed`).
    pub change_whole: bool,
    changes: crate::change::Reader,
    bases_read: std::cell::RefCell<HashMap<(String, String), std::result::Result<String, String>>>,
    /// The unified view split in two, while it is the view: the middle's
    /// fields are the half the cursor is in, and this holds the other.
    halves: Option<Halves>,
    /// The other half is being drawn, its own swapped into the middle's
    /// fields meanwhile: nothing of it is the cursor's.
    drawing_beside: bool,
    /// The compact layout's panes.
    pub compact: Compact,
    panes: Arc<Panes>,
    /// Reading rather than commenting: in the middle, Space marks the
    /// block of code at the cursor read, Delete takes the mark back.
    pub reading: bool,
    /// Reading a line at a time (`2` once more from reading by blocks):
    /// Space marks the cursor's line alone, Delete takes back the mark
    /// holding it.
    pub by_line: bool,
    /// Each file of the patch shown whole rather than as its hunks (`3`),
    /// once read; and the files read, by patch.
    pub whole_files: bool,
    wholes: crate::whole::Reader,
    /// How the middle's rows were built last: each file as its hunks (0),
    /// whole (1), or as its hunks under a note saying why it is not whole
    /// (2); how wide, and for which view of the code. Built otherwise, the
    /// cursor is found again on what it was on, rather than as many rows
    /// down.
    form: Option<(u8, usize, Layout)>,
    /// The patches' code blocks, for reading.
    finder: Finder,
    /// Each patch's changed lines, by id: what is read of it, counted.
    changed: crate::progress::Memo,
    /// How far the review of the stack is, and what that was worked out
    /// from: the stack's name, and how many changes the database had.
    progress: Option<((String, usize), crate::progress::Progress)>,
    /// How wide the middle was last drawn; split in two, the half.
    mid_w: usize,
    /// How wide the middle was last drawn, whole.
    middle_w: usize,
    pub screen: Screen,
    pub mode: Mode,
    pub rows: Vec<Row>,
    /// What `rows` were built from; None to build them again.
    built: Option<String>,
    /// What they show: the stack, or a patch. When it changes, the cursor
    /// goes back to the top.
    subject: Option<String>,
    /// Where the cursor goes once they are built again.
    want: Option<Want>,
    pub cursor: usize,
    pub top: usize,
    /// The line of the middle the cursor was last drawn on.
    cursor_y: Option<usize>,
    /// The rows the middle last drew, each with its line; and how many
    /// lines it had: where Space, reading on, takes the cursor.
    drawn_rows: Vec<(usize, usize)>,
    mid_h: usize,
    /// In the terminal, whose wheel is ↑ and ↓: `0` anchors the middle's
    /// cursor on its line of the screen, the arrows moving the code under
    /// it rather than the cursor down the screen, as far as the code goes;
    /// `0` again frees it (`anchor_key`). Only the terminal sets
    /// `terminal`, so that the help says its wheel is ↑ and ↓.
    pub anchored: bool,
    pub terminal: bool,
    /// Space moved the cursor on, reading: the row it went on to, drawn
    /// on the line the cursor was on, the rows coming up under it; or a
    /// file's name gone to from the patches pane, drawn on the first line.
    /// With what the rows were built from, as they must still be.
    keep: Option<(String, usize, usize)>,
    /// Where the middle's cursor was, on a turn of a comment that is being
    /// written again in the editor, which the middle does not show
    /// meanwhile: the cursor goes back there once it is written.
    hidden: Option<crate::rows::Place>,
    /// The line the mouse is over and only marks, in the browser and in
    /// StackED (`Spot::marked`): a patch of the list or its header, a
    /// comment of the comments pane or its header, a line of a list. Drawn
    /// underlined (`underline_hovered`), and not picked: a click picks it.
    pub hovered: Option<Spot>,
    /// The screen the mouse marked `hovered` on. Drawn on another, it is
    /// marked no longer: the lists of several screens share their spots
    /// (`Spot::Pick`), and the line under the mouse is another one there.
    hovered_on: Screen,
    /// The selected line of a list screen, and its top.
    pub pick: usize,
    pick_top: usize,
    /// The record the history's cursor is on: it stays on it as records
    /// come, newest first, above it.
    hist_rev: Option<usize>,
    /// History…'s pane the cursor is in; the line of the stack diff the
    /// cursor is on, and its top.
    pub hist_focus: HistFocus,
    pub hist_cursor: usize,
    hist_top: usize,
    /// The lines of the stack diff of the record picked, and what they were
    /// made of: the stacks diffed, the width, the view of its interdiffs,
    /// each file of the change whole or not, and how many changes were read
    /// then (`change::Reader::ended`).
    pub hist_rows: Vec<Parts>,
    hist_built: Option<HistBuilt>,
    /// That stack diff, and the lines of it each of those shows, folded:
    /// one, or, side by side, one of each version's; none, a heading
    /// (`interdiffs::Seen`).
    hist_diff: Vec<Diffed>,
    hist_of: Vec<interdiffs::Seen>,
    /// Another view of the interdiffs picked: the place of the line the
    /// cursor was on, and how far under the pane's top, for the cursor to
    /// be on it again once it is drawn so; and, once it is, the row it went
    /// on and that place (`interdiffs::locate`).
    hist_keep: Option<(interdiffs::At, usize)>,
    hist_line: Option<(usize, interdiffs::At)>,
    /// The review's stack diff drawn otherwise: the line that put its cursor
    /// on its stop (`Reviewing::entry`), the place it came with
    /// (`interdiffs::locate`), how far under the pane's top, and how many
    /// changes were read then (`review_found_again`).
    review_kept: Option<(usize, interdiffs::At, usize, u64)>,
    /// The run a transcript is of, and how far it is scrolled up.
    transcript: Option<String>,
    scroll: usize,
    /// The patch whose versions are listed (its change), and whether a
    /// version is read whole rather than as what changed.
    versions: Option<String>,
    whole: bool,
    pub text: Option<TextView>,
    /// What the comments pane shows: the stack's filter, kept in the file.
    pub show: Show,
    /// A comment written and not yet saved, while what to do with it is
    /// asked.
    pending: Option<Edit>,
    /// An ask of a build and test, or an experiment, waiting for you to pick
    /// the workspace it works in.
    asked_in: Option<AskedIn>,
    /// The references the last save detached, as nothing named them any
    /// more: said once what the save led to is.
    detached: Vec<usize>,
    /// An edit of a patch's code the stack did not take: its file, line and
    /// the edit as it was left, to edit again.
    refused: Option<(String, usize, ops::Kept)>,
    /// When that edit was of landed work, in its review: the work's run,
    /// and the patch's place in the stack it makes.
    refused_work: Option<(String, usize)>,
    /// The conflict a later patch has with it, to resolve by hand.
    conflict: Option<Box<ops::Conflict>>,
    /// What is being done, as it was asked: a write of a stack refused as
    /// it would change patches that should not change opens the dialog that
    /// asks about them, which does it again once accept is typed
    /// (`protected_dialog`).
    again: Option<Again>,
    /// The patches that should not change that accept was typed for, for
    /// the next edit of the database, the operation done again: taken by it
    /// (`edit`).
    confirmed: Vec<String>,
    /// Those, for the edit by hand done again, asked about before $EDITOR
    /// opened: passed on to it (`perform`); and those the edit $EDITOR is to
    /// open, or the edit not taken that it goes on with, is confirmed for,
    /// kept with its review once it lands, whose close changes them with no
    /// one asked again (`hand_edited`).
    hand_once: Vec<String>,
    hand_ok: Vec<String>,
    /// What the last key did, when that needs saying: gone with the next.
    pub status: String,
    body_h: usize,
    body_w: usize,
    /// The runs still going when the database was last read: when one
    /// lands, the status line says what came of it.
    going: Vec<String>,
    /// What landed since, as notices for the pages of `stacked web`, until
    /// it takes them: kept only once it asks for them (`keep_notices`).
    notices: Option<Vec<Notice>>,
    judged: Option<Judged>,
    /// The checkout stacked runs in, whose HEAD the patches pane shows,
    /// and what a stack is imported from; `$EDITOR` runs there too. The
    /// current directory, but in StackED, whose windows each have their
    /// own in one process.
    pub checkout: PathBuf,
    /// What an import from the checkout takes on top of its commits: its
    /// staged changes, its unstaged ones.
    import_with: (bool, bool),
    /// An import read, to see before it is made.
    planned: Option<Planned>,
    /// Where its HEAD was against a stack, when last looked at.
    head: Option<HeadSeen>,
    /// What differs in the code between each revision the patches name, as
    /// stored, and its patch: worked out as the editor runs, kept in memory
    /// alone, all else of Phabricator being stored.
    #[cfg(feature = "moz-phab")]
    comparisons: revisions::Comparisons,
    /// The work done away from the screen.
    bg: Background,
    /// The comments the agent works on, as last read, and how many changes
    /// the database had then.
    busy_memo: std::cell::RefCell<Option<(usize, std::rc::Rc<Busy>)>>,
    /// The stack's pull from Phabricator under way and where it is, as last
    /// read, for how many changes the database had then and which stack:
    /// asked on every redraw, and telling whether it waits its turn reads
    /// the checkout's settings.
    #[cfg(feature = "moz-phab")]
    pull_memo: std::cell::RefCell<Option<PullMemo>>,
    /// The files each patch modifies, by its id, as the patches pane lists
    /// them, with the keys of the lines each changes, to count those read.
    files_memo: std::cell::RefCell<HashMap<String, std::rc::Rc<Vec<FileStat>>>>,
    /// The keys a comment can be on of the patch last asked for, by its id
    /// (`note_keys`): asked on every redraw, each line hashed, which a big
    /// patch made long enough for the wheel to wait on it.
    keys_memo: std::cell::RefCell<Option<(String, std::rc::Rc<HashSet<String>>)>>,
    /// The stack diffs last asked for (`App::stacks_diff`), the latest
    /// last: a review asks for its own on every redraw, each interdiff in
    /// it diffed, which a big stack made long enough for the wheel to wait
    /// on it.
    stacks_memo: std::cell::RefCell<Vec<(StacksKey, std::rc::Rc<Vec<crate::history::Diffed>>)>>,
    /// The review's stack diffs last drawn, by what they were made of
    /// (`App::review_diff`), the latest last.
    review_memo: std::cell::RefCell<Vec<(String, std::rc::Rc<reviewing::DiffView>)>>,
    /// The lines of the comment the review's right pane last showed on a
    /// patch, and those that are its own, by what they were made of
    /// (`App::comment_view`).
    comment_memo: std::cell::RefCell<Option<(String, reviewing::CommentLines)>>,
    /// The comments whose reply waits for review, as last read, and how
    /// many changes the database had then.
    held_memo: std::cell::RefCell<Option<(usize, std::rc::Rc<Held>)>>,
    /// The open comments on each patch the work under review adds, by its
    /// change, as last read: for its run, and how many changes the database
    /// had then.
    on_added_memo: std::cell::RefCell<Option<OnAdded>>,
    hist_memo: std::cell::RefCell<HistMemo>,
    /// What each part of the screen showed when it was last drawn, for a
    /// click: drawn later, on top.
    spots: std::cell::RefCell<Vec<(Rect, Spot)>>,
    /// Where the editor box was last drawn, on the screen: the menu Esc
    /// opens goes beside the box, not over it, and a click in the box puts
    /// the cursor where the click is.
    edit_box: std::cell::Cell<Option<Rect>>,
    /// The panes the screen was last drawn in: what `regions` says.
    areas: std::cell::RefCell<Vec<Rect>>,
    /// How big the screen was last drawn, and whether anything was done
    /// since (a key, a click, what came read): the next key is done on the
    /// screen as it would be drawn now (`caught_up`).
    drawn: Option<Rect>,
    undrawn: bool,
    /// The mouse is in use, in the browser and in StackED: it moved over
    /// another cell, or clicked, and no key came since. The wheel scrolls
    /// what is under it meanwhile, and is ↑↓ else (`wheel`).
    mouse: bool,
    /// Where each place the wheel scrolls was drawn, when the screen was
    /// last drawn: drawn later, on top.
    scrolls: std::cell::RefCell<Vec<(Rect, Wheeled)>>,
    /// The lines the wheel turned over a place, for its view to move by as
    /// it is drawn next (`turned`).
    wheel_turn: std::cell::Cell<Option<(Wheeled, isize)>>,
    /// The places the wheel scrolled since the last key, each with the
    /// screen it was on, a menu aside (its own `wheeled`): each stays where
    /// the wheel left it, what it picked in sight or not (`free`), as long
    /// as that screen is drawn.
    wheeled: Vec<(Screen, Wheeled)>,
    /// The left button pressed on HEAD's row and not let go yet, in the
    /// browser and in StackED: where, and whether it dragged HEAD since
    /// (`down`, `drag`, `up`).
    held: Option<drag::Held>,
    /// The scroll bar of the place the cursor is in, as its draw said it,
    /// to be drawn last (`draw_scrollbar`).
    bar: std::cell::Cell<Option<scrollbar::Bar>>,
}

/// The stack's history, as last made: of which stack, at how many records
/// (an agent's stream aside).
type HistMemo = Option<((String, usize), std::rc::Rc<Vec<Entry>>)>;

/// What the patches pane shows, with its lines.
type ListEntry = (Listed, Vec<String>);

/// What the patches pane shows: a patch, by its place shown and in the
/// stack; a file of the patch picked, by its place among them; HEAD; or a
/// commit HEAD alone has, by its row among them, drawn only.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Listed {
    Patch(usize, usize),
    File(usize),
    Head,
    Commit(usize),
}

/// The entry the patches pane started with when last drawn, to start with
/// again: what it is, a file with the id of the patch whose files were
/// listed, its place among the entries, and how many lines of that patch
/// were pinned over it.
#[derive(Debug, Clone, PartialEq)]
struct ListTop {
    entry: Listed,
    of: Option<String>,
    at: usize,
    own_pinned: usize,
}

/// A line of the patches pane the cursor stops on: the stack's header, a
/// patch by its place, a file of the patch picked, or HEAD's row.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stop {
    Header,
    Patch(usize),
    File(usize),
    Head,
}

/// How HEAD is drawn among the patches (`App::head_graph`): each patch's
/// lead, by its place, the one of its first line, which takes the place of
/// the space before its number, and the one of its next lines; how many
/// patches go above HEAD's rows; then those rows: the commits HEAD alone
/// has, each whole, and HEAD's own, its lead, that of its next lines where
/// it folds, its sign (`▶`, `↕` while it is moved), what it says after it
/// (`HEAD main · locked below patch 2`), and what it says pinned to the
/// pane's edge, out of sight (`HEAD main`).
struct Graph {
    leads: Vec<(String, String)>,
    slot: usize,
    commits: Vec<String>,
    head_lead: &'static str,
    head_next: &'static str,
    head_sign: char,
    head_said: String,
    head_pinned: String,
}

impl Graph {
    /// HEAD's row, `w` wide: what it says folded between words, its next
    /// lines under it.
    fn head_lines(&self, w: usize) -> Vec<String> {
        let lead_w = self.head_lead.chars().count() + 2;
        let mut pieces = wrap(&self.head_said, w.saturating_sub(lead_w).max(1));
        if pieces.is_empty() {
            pieces.push(String::new());
        }
        pieces
            .iter()
            .enumerate()
            .map(|(k, p)| match k {
                0 => format!("{}{} {p}", self.head_lead, self.head_sign),
                _ => format!("{}  {p}", self.head_next),
            })
            .collect()
    }
}

/// A file a patch modifies: its path, the lines the patch adds and removes
/// in it, and those lines as the reading mode marks them, each one's key
/// and whether it is white space alone.
struct FileStat {
    path: String,
    added: usize,
    removed: usize,
    changed: Vec<(String, bool)>,
}

impl FileStat {
    /// The keys of its lines that need reading: those of white space alone
    /// only when `whitespace` says that they need reading too.
    fn to_read(&self, whitespace: bool) -> impl Iterator<Item = &String> {
        self.changed
            .iter()
            .filter(move |(_, blank)| whitespace || !blank)
            .map(|(k, _)| k)
    }
}

/// How far a file's line in the patches pane is indented: under its
/// patch's title, a little further in.
const FILE_INDENT: usize = 6;

/// What work done away from the screen came to.
enum Done {
    /// Asks started, and asks whose agent is gone landed: what went wrong.
    Launched(Option<String>),
    /// A pull or an apply (`what` it was): what came of it, said.
    Said(&'static str, String),
    /// Where the read of Phabricator of the pull under way is.
    #[cfg(feature = "moz-phab")]
    Pulling(review::Pulling),
    /// A new stack pulled from Phabricator: its name; and the pull's run,
    /// and what came of it, said, or why its read failed.
    #[cfg(feature = "moz-phab")]
    PulledStack(String, std::result::Result<(String, String), String>),
    /// What submitting a patch to Phabricator sends, read: or why nothing
    /// can be.
    #[cfg(feature = "moz-phab")]
    Submitting(std::result::Result<Box<crate::submit::Prepared>, String>),
    /// The stack's revisions fetched from Phabricator and stored: what was
    /// fetched, said, or what went wrong.
    #[cfg(feature = "moz-phab")]
    Fetched(std::result::Result<String, crate::phab::Error>),
    /// What differs in the code between a revision's latest diff and a
    /// version of its patch, worked out from `0` (`revisions::compare_key`).
    #[cfg(feature = "moz-phab")]
    Compared(String, revisions::Code),
    /// Whether stack `name` at `rev` applies: why not, if not.
    Judged {
        name: String,
        rev: Option<usize>,
        why: Option<String>,
    },
    /// A stack's agents' worktrees made ahead, if its checkout's settings
    /// say so, or why they could not be; and what was wrong with those
    /// settings.
    Precreated(std::result::Result<Option<ask::Ahead>, String>, Vec<String>),
    /// Where HEAD of the checkout stacked runs in is, against stack `name`
    /// at `rev`: none if the checkout is not of its repository. And, looked
    /// at in a review with HEAD in sync with the stack, whether nothing is
    /// uncommitted there; and how many moves of HEAD by stacked had ended
    /// when it was looked at (`Background::moved`).
    Head {
        name: String,
        rev: Option<usize>,
        head: Option<crate::head::Head>,
        clean: Option<bool>,
        moves: usize,
        changes: usize,
        diff: Option<Arc<HeadDiff>>,
    },
    /// What the view of why Move HEAD does not move HEAD reads of the
    /// checkout, for HEAD as it was then: or what was wrong.
    HeadRead(
        Box<(
            crate::head::Head,
            std::result::Result<crate::head::Read, String>,
        )>,
    ),
    /// The agent of run `0` stopped, its ask landed: what the status says
    /// of it, if anything.
    Stopped(String, Option<String>),
    /// Whether the network reaches the host `0` the agent talks to, as the
    /// ask dialog checked it.
    Reached(crate::reach::Target, bool),
    /// The try pushes followed looked at: what came of those now over.
    #[cfg(feature = "try-push")]
    Followed(Vec<String>),
    /// What the check of the stack the operations accepted leave came to,
    /// for close `0` of a review: none when it applies; else why not, or why
    /// it could not be checked.
    Closing(usize, std::result::Result<Option<String>, String>),
    /// A workspace kept for you, or unlocked (`ask::keep`, `ask::unlock`):
    /// what was done, said, or why it was not; whether from the review of
    /// run `0`'s work.
    Workspace(String, String),
    /// The workspaces kept for you that git no longer reports kept, mended
    /// (`ask::mend_kept`): each said, or what went wrong.
    Mended(std::result::Result<Vec<String>, String>),
}

/// What the bar says while an agent is being stopped, its ask landed then.
const STOPPING: &str = "stopping the agent";

/// What the bar says while git's lock of a workspace is changed, to keep
/// it for you or unlock it.
const LOCKING: &str = "changing the lock of the workspace";

/// The stack's pull from Phabricator under way, its run and where it is,
/// as last read (`App::pull_under_way`): for how many changes the database
/// had then, and which stack.
#[cfg(feature = "moz-phab")]
type PullMemo = ((usize, String), Option<(String, review::Phase)>);

/// Where HEAD of the checkout stacked runs in was, against stack `name` at
/// `rev`, when it was last looked at; whether to look again at once.
struct HeadSeen {
    name: String,
    rev: Option<usize>,
    head: Option<crate::head::Head>,
    /// Whether nothing is uncommitted in the checkout: looked at only in a
    /// review, with HEAD in sync with the stack, for HEAD to follow it.
    clean: Option<bool>,
    /// How many moves of HEAD by stacked had ended when it was looked at
    /// (`Background::moved`): another ended since, it is not where HEAD
    /// settled.
    moves: usize,
    /// How many commits the database recorded as patches when it was
    /// looked at (`Db::commit_records`): one more recorded, HEAD is looked
    /// at again.
    changes: usize,
    when: Instant,
    stale: bool,
    /// The stack diff from the stack to HEAD, HEAD on the stack's base.
    diff: Option<Arc<HeadDiff>>,
}

/// The stack diff from the stack to HEAD, HEAD's commits since the stack's
/// base read as a stack (`head::as_stack`, `head::stack_diff`), for the
/// middle to draw on HEAD's line: worked out away from the screen, with
/// HEAD's check (`check_head`), and kept by what it was worked out from,
/// the stack's rev, how many commits the database recorded as patches, and
/// HEAD's commit; worked out again only once one of them is other. With
/// the key of each of its lines, for a comment on it
/// (`history::line_keys`). Or why HEAD's commits could not be read.
#[derive(Debug)]
struct HeadDiff {
    rev: Option<usize>,
    changes: usize,
    commit: String,
    read: std::result::Result<HeadStack, String>,
}

/// HEAD read as a stack, the stack diff to it, and the key of each of its
/// lines, its file and what it reads (`history::line_keys`).
type HeadStack = (
    crate::head::AsStack,
    Vec<Diffed>,
    Vec<(String, String, String)>,
);

impl HeadDiff {
    /// Of HEAD `h`, against stack `s` of `patches`, the commits recorded as
    /// them `recorded`, at `rev` with `changes` commits recorded.
    fn of(
        h: &crate::head::Head,
        s: &Stack,
        patches: &[&Patch],
        recorded: &crate::head::Recorded,
        (rev, changes): (Option<usize>, usize),
    ) -> HeadDiff {
        let read =
            crate::head::as_stack(h, s.base.as_deref().unwrap_or_default(), patches, recorded)
                .map_err(|e| e.0)
                .and_then(|a| a.ok_or_else(|| "HEAD is not on the stack's base".to_string()))
                .map(|a| {
                    let diff = crate::head::stack_diff(&a, patches);
                    let keys = crate::history::line_keys(&diff);
                    (a, diff, keys)
                });
        HeadDiff {
            rev,
            changes,
            commit: h.commit.clone(),
            read,
        }
    }
}

/// The work done away from the screen, each in a thread of its own, so the
/// screen never waits on it: starting asks (a worktree to make), landing
/// those whose agent is gone, pulls, applies, checking a stack someone
/// else made. What it came to is read when the screen is next drawn.
struct Background {
    tx: std::sync::mpsc::Sender<Done>,
    rx: std::sync::mpsc::Receiver<Done>,
    /// Asks are being started; and to look again when that is done.
    launching: bool,
    again: bool,
    /// What is being done that the bar says: pulling, importing.
    doing: Vec<&'static str>,
    /// The pull whose read of Phabricator this editor does: its run, and
    /// where its read is, which the banner says.
    #[cfg(feature = "moz-phab")]
    pull: Option<(String, review::Pulling)>,
    /// The stack being checked, and its rev.
    judging: Option<(String, Option<usize>)>,
    /// The stacks whose agents' worktrees were made ahead, and where: their
    /// repository, folder and kinds, to remove them once the editor exits.
    precreating: Vec<String>,
    precreated: Vec<ask::Ahead>,
    /// Where HEAD is is being looked at.
    heading: bool,
    /// How many moves of HEAD of the checkout by stacked have ended (`Move
    /// HEAD…`, HEAD following the stack as a review closes): where HEAD was
    /// looked at before the last ended is not where it settled.
    moved: usize,
    /// The runs whose agent is being stopped: what landing them says is
    /// said once they are stopped.
    stopping: Vec<String>,
    /// Where the network is being checked to reach, for the ask dialog.
    reaching: Option<crate::reach::Target>,
    /// Where each try push under way was when the screen last looked, by
    /// its run: what the status line said of it last. None until it looks.
    #[cfg(feature = "try-push")]
    pushes: Option<HashMap<String, String>>,
    /// The try pushes followed are being looked at, on Lando and
    /// Treeherder.
    #[cfg(feature = "try-push")]
    following: bool,
    /// The close of a review that waits for its check of the stack the
    /// operations accepted leave, by its count; and how many were asked.
    closing: Option<(usize, reviewing::ToClose)>,
    closes: usize,
    /// The workspaces kept for you are being looked at against git's locks
    /// (`check_kept`); and when they were last.
    mending: bool,
    mended: Option<Instant>,
}

impl Background {
    fn new() -> Background {
        let (tx, rx) = std::sync::mpsc::channel();
        Background {
            tx,
            rx,
            launching: false,
            again: false,
            doing: vec![],
            #[cfg(feature = "moz-phab")]
            pull: None,
            judging: None,
            precreating: vec![],
            precreated: vec![],
            heading: false,
            moved: 0,
            stopping: vec![],
            reaching: None,
            #[cfg(feature = "try-push")]
            pushes: None,
            #[cfg(feature = "try-push")]
            following: false,
            closing: None,
            closes: 0,
            mending: false,
            mended: None,
        }
    }
}

/// What the bar says while HEAD of the checkout is being moved.
const MOVING_HEAD: &str = "moving HEAD";

/// What the bar says while a web link is being opened in the browser.
const OPENING: &str = "opening a link";

/// What the status says while the files of the patch shown are read, to
/// show each of them whole; and once each is.
const READING_WHOLE: &str =
    "reading the files this patch changes, to show each whole: here are its hunks meanwhile";
const WHOLE: &str = "whole files: each file this patch changes is shown as the patch leaves it, the lines it removes in their place";

/// What the help says of the three keys of the code, together.
const THREE_KEYS: &str = "1, 2 and 3 go together: each view of the code works in commenting and in reading, with the hunks or with each file whole.";

/// The views of the code the menu of 1 has, as the help says them.
const VIEWS: &str = "unified, side by side, side by side compact, or unified split in two";

/// What the help says of the middle split in two.
const HALVES: &str = "The middle is split in two, the patch in each half: each half has its own cursor and scroll, its own search, reading and whole files, and the half the cursor is not in draws its cursor as a pane draws what it has picked. 1, 2, 3 and / act on the half the cursor is in, and ← → go from one half to the other as from pane to pane. Comments are written and code is marked read from the cursor's half: a comment shows in both halves, and what is read shows in each half that is reading.";

/// What the status says of a line in no hunk the cursor was on, the hunks
/// shown again: where the cursor is now.
fn moved_said(m: &crate::rows::Moved) -> String {
    match m.to {
        Some(to) => {
            let way = if to <= m.line { "above it" } else { "below it" };
            format!(
                "line {} of {} is in no hunk: the cursor is on the closest line in a hunk, {way}",
                m.line, m.path
            )
        }
        None => format!(
            "line {} of {} is in no hunk, and the file has none: the cursor is on its name",
            m.line, m.path
        ),
    }
}

/// Why stack checking said no, as the bar says it.
fn why_not(e: crate::db::Error) -> String {
    let why = e.0.trim_end_matches("; nothing changed").to_string();
    match why.split_once(" is read-only: ") {
        Some((_, w)) => format!("read-only: {w}"),
        None => format!("does not apply: {why}"),
    }
}

/// The stack last checked, and why it cannot be changed or does not apply,
/// if so.
struct Judged {
    name: String,
    rev: Option<usize>,
    why: Option<String>,
}

/// The runs not landed yet.
fn going(db: &Db) -> Vec<String> {
    db.live_runs()
        .iter()
        .filter(|r| r.state == RunState::Started)
        .map(|r| r.id.clone())
        .collect()
}

/// The file and line (from 1) of the code `row` is, as its patch leaves
/// it: a line of a diff (a line removed, the line after where it was), a
/// hunk's header, a file's name.
fn code_of(row: &Row) -> Option<(String, usize)> {
    Some((row.path.clone().filter(|p| p != MSG_PATH)?, row.new_no?))
}

/// The line (from 1) of `p`'s mail that `row`, of its rows, is: a line of
/// its message or of its diff.
fn mail_of(p: &Patch, row: &Row) -> Option<usize> {
    (row.msg_at.is_some() || row.diff_at.is_some()).then(|| ops::mail_line(p, row))
}

impl App {
    /// The editor on the database at `path`, with the settings in use.
    pub fn new(path: &Path) -> Result<App> {
        App::with_config(path, crate::config::get().clone())
    }

    /// The editor on the database at `path` as if started in `dir`: `dir`
    /// is its checkout, where `$EDITOR` runs, and the settings are those of
    /// the checkout it is in (`config::of`). For StackED, whose windows
    /// each have an editor of their own, in one process.
    pub fn new_in(path: &Path, dir: &Path) -> Result<App> {
        let (cfg, wrong) = crate::config::of(dir);
        App::open(path, cfg, &wrong, dir)
    }

    /// The editor on the database at `path`, with settings `cfg`.
    pub fn with_config(path: &Path, cfg: crate::config::Config) -> Result<App> {
        App::open(
            path,
            cfg,
            crate::config::warnings(),
            &std::env::current_dir().unwrap_or_default(),
        )
    }

    /// The editor on the database at `path`, with settings `cfg`, what was
    /// wrong with them `wrong`, run in `dir`.
    fn open(path: &Path, cfg: crate::config::Config, wrong: &[String], dir: &Path) -> Result<App> {
        // Its stacks are checked against the repository of the checkout it
        // runs in, unless `--repo` named another.
        crate::db::bind_in(path, dir);
        let db = Db::load(path)?;
        let stack = db
            .stacks()
            .iter()
            .max_by_key(|s| db.head(&s.name).map(|(r, _)| r))
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let status = match (wrong, db.warnings.len()) {
            ([w, ..], _) => w.clone(),
            ([], 0) => String::new(),
            ([], n) => format!("{n} lines of the database passed over: `stacked check` lists them"),
        };
        let layout = match cfg.view.layout {
            crate::config::Layout::Unified => Layout::Unified,
            crate::config::Layout::Split => Layout::Split,
            crate::config::Layout::Compact => Layout::Compact,
            crate::config::Layout::Halves => Layout::Halves,
        };
        let show = db.view(&stack).and_then(Show::parse).unwrap_or(Show::All);
        let mut app = App {
            path: path.to_path_buf(),
            stack,
            sel: 0,
            on_stack: false,
            head_row: false,
            on_banner: false,
            banner_sel: 0,
            banner_top: 0,
            places: places::Places::default(),
            reviewing: None,
            #[cfg(feature = "moz-phab")]
            submitting: None,
            #[cfg(feature = "moz-phab")]
            submits: Vec::new(),
            pulled_away: Vec::new(),
            head_why: None,
            configuring: None,
            config_file: crate::config::path(),
            host: Host::Terminal,
            tested: Vec::new(),
            searching: None,
            searches: Vec::new(),
            finds: Vec::new(),
            at_effort: None,
            at_model: None,
            reached: None,
            focus: Focus::List,
            list: cfg.view.patches,
            file_sel: None,
            patches_top: None,
            comments: cfg.view.comments,
            note_sel: 0,
            notes_head: false,
            notes_top: None,
            layout: Layout::Unified,
            inter: cfg.view.interdiff,
            inter_lines: cfg.view.interdiff_lines,
            inter_w: std::cell::Cell::new(0),
            change_whole: false,
            changes: crate::change::Reader::default(),
            bases_read: std::cell::RefCell::new(HashMap::new()),
            halves: None,
            drawing_beside: false,
            compact: Compact::default(),
            panes: Arc::new(Panes::default()),
            reading: cfg.view.reading,
            by_line: false,
            whole_files: false,
            wholes: crate::whole::Reader::default(),
            form: None,
            finder: Finder::default(),
            changed: HashMap::new(),
            progress: None,
            mid_w: 0,
            middle_w: 0,
            screen: Screen::Main,
            mode: Mode::Normal,
            rows: vec![],
            built: None,
            subject: None,
            want: None,
            cursor: 0,
            top: 0,
            cursor_y: None,
            drawn_rows: Vec::new(),
            mid_h: 0,
            anchored: false,
            terminal: false,
            keep: None,
            hidden: None,
            hovered: None,
            hovered_on: Screen::Main,
            pick: 0,
            pick_top: 0,
            hist_rev: None,
            hist_focus: HistFocus::List,
            hist_cursor: 0,
            hist_top: 0,
            hist_rows: vec![],
            hist_built: None,
            hist_diff: vec![],
            hist_of: vec![],
            hist_keep: None,
            hist_line: None,
            review_kept: None,
            transcript: None,
            scroll: 0,
            versions: None,
            whole: false,
            text: None,
            show,
            pending: None,
            asked_in: None,
            detached: vec![],
            refused: None,
            refused_work: None,
            conflict: None,
            again: None,
            confirmed: Vec::new(),
            hand_once: Vec::new(),
            hand_ok: Vec::new(),
            status,
            body_h: 20,
            body_w: 80,
            going: going(&db),
            notices: None,
            judged: None,
            checkout: dir.to_path_buf(),
            import_with: (false, false),
            planned: None,
            head: None,
            #[cfg(feature = "moz-phab")]
            comparisons: Default::default(),
            bg: Background::new(),
            busy_memo: std::cell::RefCell::new(None),
            #[cfg(feature = "moz-phab")]
            pull_memo: std::cell::RefCell::new(None),
            files_memo: std::cell::RefCell::new(HashMap::new()),
            keys_memo: std::cell::RefCell::new(None),
            stacks_memo: std::cell::RefCell::new(Vec::new()),
            review_memo: std::cell::RefCell::new(Vec::new()),
            comment_memo: std::cell::RefCell::new(None),
            held_memo: std::cell::RefCell::new(None),
            on_added_memo: std::cell::RefCell::new(None),
            hist_memo: std::cell::RefCell::new(None),
            spots: std::cell::RefCell::new(Vec::new()),
            edit_box: std::cell::Cell::new(None),
            areas: std::cell::RefCell::new(Vec::new()),
            drawn: None,
            undrawn: false,
            mouse: false,
            scrolls: std::cell::RefCell::new(Vec::new()),
            wheel_turn: std::cell::Cell::new(None),
            wheeled: Vec::new(),
            held: None,
            bar: std::cell::Cell::new(None),
            db,
            cfg,
        };
        if app.patch_count() == 0 {
            app.on_stack = true;
        }
        // The view the settings say; split in two, its other half made.
        app.set_layout(layout);
        app.judge();
        app.precreate();
        app.finds = app.kept_finds();
        Ok(app)
    }

    /// The current stack's agents' worktrees made ahead, away from the
    /// screen, as the settings of its checkout say (`precreate`): once per
    /// stack. Those settings are read there too, and what is wrong with them
    /// said.
    fn precreate(&mut self) {
        if self.bg.precreating.contains(&self.stack) {
            return;
        }
        let Some(repo) = self.db.repo_str() else {
            return;
        };
        self.bg.precreating.push(self.stack.clone());
        let (path, name) = (self.path.clone(), self.stack.clone());
        self.spawn(move || {
            let (cfg, wrong) = crate::config::of(Path::new(&repo));
            let kinds = ask::precreated(&cfg.agent);
            let made = match kinds.is_empty() {
                true => Ok(None),
                false => ask::precreate(&path, &name, &kinds, cfg.agent.worktrees.as_deref())
                    .map(|(repo, dir)| Some((repo, dir, kinds)))
                    .map_err(|e| e.0),
            };
            Done::Precreated(made, wrong)
        });
    }

    /// Once the editor exits: the agents' worktrees it made ahead removed,
    /// away from it, but those an agent works in or left work in.
    pub fn leave(&self) {
        ask::forget(&self.path, &self.bg.precreated);
    }

    /// As the editor exits: the agent's asks still running said on stderr,
    /// each where its agent works, the database read again for one started
    /// a moment ago. What they do lands on its own.
    pub fn say_still_running(&self) {
        let now = Db::load(&self.path);
        let db = now.as_ref().unwrap_or(&self.db);
        // Not eprintln!, which panics with nowhere to say it: `stacked web`
        // left as its terminal closed.
        use std::io::Write;
        let running = ask::still_running(db);
        if !running.is_empty() {
            let mut err = std::io::stderr().lock();
            let _ = writeln!(
                err,
                "stacked: {} of the agent's asks still running; what they do lands on its own:",
                running.len()
            );
            for l in running {
                let _ = writeln!(err, "  {l}");
            }
        }
        // The try pushes followed: no longer, until an editor opens again.
        #[cfg(feature = "try-push")]
        {
            let followed = db
                .live_runs()
                .iter()
                .filter(|r| {
                    r.state == RunState::Started
                        && r.push
                            .as_ref()
                            .is_some_and(|p| p.step == crate::try_push::Step::Pushed)
                })
                .count();
            if followed > 0 {
                let (these, them) = if followed == 1 {
                    ("1 try push is".to_string(), "it")
                } else {
                    (format!("{followed} try pushes are"), "them")
                };
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "stacked: {these} followed only while an editor runs: the next editor to open this database goes on following {them}"
                );
            }
        }
    }

    /// Checks the stack the current name is on, once per stack: why it
    /// cannot be changed, or why it does not apply, if it cannot or does not.
    /// The first is checked before the screen is drawn; any after, away
    /// from it (a stack the agent made takes a moment to check).
    fn judge(&mut self) {
        let rev = self.db.head(&self.stack).map(|(r, _)| r);
        let name = self.stack.clone();
        if self
            .judged
            .as_ref()
            .is_some_and(|j| j.name == name && j.rev == rev)
        {
            return;
        }
        let Some((_, s)) = self.db.head(&name) else {
            self.judged = Some(Judged {
                name,
                rev,
                why: None,
            });
            return;
        };
        let s = s.clone();
        let patches: Vec<Patch> = s
            .patches
            .iter()
            .map(|id| self.db.patch(id).clone())
            .collect();
        let repo = self.db.repo.clone();
        let check = move || {
            crate::check::stack(repo.as_deref(), &s, &patches.iter().collect::<Vec<_>>())
                .err()
                .map(why_not)
        };
        if self.judged.is_none() {
            self.judged = Some(Judged {
                name,
                rev,
                why: check(),
            });
            return;
        }
        if self
            .bg
            .judging
            .as_ref()
            .is_some_and(|(n, r)| *n == name && *r == rev)
        {
            return;
        }
        self.bg.judging = Some((name.clone(), rev));
        self.spawn(move || Done::Judged {
            name,
            rev,
            why: check(),
        });
    }

    /// Why the current stack cannot be changed, if it cannot.
    pub fn read_only(&self) -> Option<&str> {
        self.judged
            .as_ref()
            .filter(|j| j.name == self.stack)
            .and_then(|j| j.why.as_deref())
            .filter(|why| why.starts_with("read-only"))
    }

    /// Why the stack cannot be edited by hand now, if it cannot: it is
    /// read-only, or the agent is changing it.
    pub fn by_hand(&self) -> Option<String> {
        self.read_only()
            .map(String::from)
            .or_else(|| ask::blocked(&self.db, &self.stack))
    }

    /// Where HEAD of the checkout stacked runs in is, against the current
    /// stack: looked at away from the screen, again as the stack changes,
    /// once stacked has moved it, and every few seconds, as HEAD moves
    /// outside stacked too.
    fn check_head(&mut self) {
        let rev = self.db.head(&self.stack).map(|(r, _)| r);
        let (moves, changes) = (self.bg.moved, self.db.commit_records().len());
        // In a review, HEAD in sync with the stack seen without whether the
        // checkout is clean is seen again.
        let unsure = |h: &HeadSeen| {
            self.reviewing.is_some()
                && h.clean.is_none()
                && h.head
                    .as_ref()
                    .is_some_and(|hd| hd.in_sync(self.patch_count()))
        };
        let seen = self.head.as_ref().is_some_and(|h| {
            h.name == self.stack
                && h.rev == rev
                && h.moves == moves
                && h.changes == changes
                && !h.stale
                && h.when.elapsed() < Duration::from_secs(3)
                && !unsure(h)
        });
        if self.bg.heading || seen {
            return;
        }
        let Some((_, s)) = self.db.head(&self.stack) else {
            return;
        };
        let s = s.clone();
        let patches: Vec<Patch> = s
            .patches
            .iter()
            .map(|id| self.db.patch(id).clone())
            .collect();
        // The commits recorded as them, from the database in memory.
        let recorded = crate::head::Recorded::of(&self.db, &patches.iter().collect::<Vec<_>>());
        let (name, here) = (self.stack.clone(), self.checkout.clone());
        let repo = self.db.repo.clone();
        // In a review, whether the checkout is clean too: HEAD in sync with
        // the stack may follow it as the review closes.
        let (review, n) = (self.reviewing.is_some(), s.patches.len());
        // The stack diff to HEAD worked out last, kept while HEAD's commit,
        // the stack and the commits recorded are as they were.
        let kept = self
            .head
            .as_ref()
            .filter(|h| h.name == self.stack)
            .and_then(|h| h.diff.clone())
            .filter(|d| d.rev == rev && d.changes == changes);
        self.bg.heading = true;
        self.spawn(move || {
            let refs: Vec<&Patch> = patches.iter().collect();
            let head = crate::head::of_stack(repo.as_deref(), &s, &refs, &recorded, &here)
                .ok()
                .flatten();
            // Not known to be clean, it is not.
            let clean = head
                .as_ref()
                .filter(|h| review && h.in_sync(n))
                .map(|h| !crate::git::unfinished_tracked(&h.dir).unwrap_or(true));
            let diff = head
                .as_ref()
                .filter(|h| matches!(h.at, crate::head::At::Stack(_)))
                .map(
                    |h| match kept.filter(|d| d.commit == h.commit && d.read.is_ok()) {
                        Some(d) => d,
                        None => Arc::new(HeadDiff::of(h, &s, &refs, &recorded, (rev, changes))),
                    },
                );
            Done::Head {
                name,
                rev,
                head,
                clean,
                moves,
                changes,
                diff,
            }
        });
    }

    /// HEAD looked at again, at once: it may have moved. Where it was is
    /// shown meanwhile.
    pub fn look_at_head(&mut self) {
        if let Some(h) = &mut self.head {
            h.stale = true;
        }
        self.check_head();
    }

    /// Where HEAD of the checkout stacked runs in is against the current
    /// stack, as last looked at: if it is a checkout of its repository.
    pub fn head_here(&self) -> Option<&crate::head::Head> {
        self.head
            .as_ref()
            .filter(|h| h.name == self.stack)
            .and_then(|h| h.head.as_ref())
    }

    /// What Move HEAD may do from HEAD as last looked at (`head::Moves`),
    /// stacked having left HEAD where the database says, in that checkout
    /// on this stack: none without HEAD.
    pub fn head_moves_here(&self) -> Option<crate::head::Moves> {
        let h = self.head_here()?;
        Some(h.moves(self.db.moved(&self.stack, &h.dir)))
    }

    /// Why a file is not edited by hand in this checkout now, if it is
    /// not: Move HEAD would not move HEAD, or a commit is marked `!`
    /// (`Moves::edits_here`).
    fn here_edits_why(&self) -> Option<String> {
        let (h, m) = (self.head_here()?, self.head_moves_here()?);
        if m.edits_here() {
            return None;
        }
        h.lock_said().or(m.case.err())
    }

    /// Why Reconcile with HEAD is grayed, if it is, said as the menu says
    /// it: no commit is marked and HEAD has none on top of the whole stack,
    /// the stack cannot change, or one is under way already.
    fn reconcile_why(&self) -> Option<String> {
        let why = match self.reconcile_offered() {
            Some((marked, adds)) if !marked.is_empty() || adds > 0 || self.reconcile_restacks() => {
                crate::reconcile::not_now(&self.db, &self.stack)?
            }
            _ => {
                let on = self.head_here().and_then(|h| match &h.at {
                    crate::head::At::Stack(on) => Some(on),
                    crate::head::At::Elsewhere => None,
                });
                crate::reconcile::nothing(on, self.patch_count())
            }
        };
        Some(format!("Reconcile with HEAD is grayed: {why}."))
    }

    /// Whether HEAD forks from the stack, so that Reconcile with HEAD takes
    /// the stack as HEAD has it (`reconcile::restacks`).
    fn reconcile_restacks(&self) -> bool {
        match self.head_here().map(|h| &h.at) {
            Some(crate::head::At::Stack(on)) => crate::reconcile::restacks(on, self.patch_count()),
            _ => false,
        }
    }

    /// What Reconcile with HEAD would take now (`reconcile::offered`): the
    /// places of the patches marked, and how many of HEAD's commits on top
    /// of the whole stack. None with HEAD not on the stack.
    fn reconcile_offered(&self) -> Option<(Vec<usize>, usize)> {
        match &self.head_here()?.at {
            crate::head::At::Stack(on) => Some(crate::reconcile::offered(on, self.patch_count())),
            crate::head::At::Elsewhere => None,
        }
    }

    /// What Reconcile with HEAD does now, as `?` and the bar say it: the
    /// messages it gives, the commits it takes as patches, or both.
    fn reconcile_about(&self) -> String {
        if self.reconcile_restacks() {
            return "give the stack the patches HEAD's commits are, as the stack diff to HEAD in the middle reads them: a commit that is a version of a patch gives it that version, a commit that is none's is a new patch, and a patch of the stack that no commit is, is dropped, as long as one patch of the stack is in HEAD; one edit, made by stacked with no agent, which joins the queue as an edit does and waits for your review in turn; the edits asked after it wait until you have reviewed it".into();
        }
        let (marked, adds) = self.reconcile_offered().unwrap_or_default();
        let rest = "one edit, made by stacked with no agent, which joins the queue as an edit does and waits for your review in turn; the edits asked after it wait until you have reviewed it";
        let n = self.patch_count();
        let places = crate::head::patches_said(&(n..n + adds).collect::<Vec<_>>());
        let commits = if adds == 1 {
            "HEAD's commit on top of the stack".to_string()
        } else {
            format!("HEAD's {adds} commits on top of the stack")
        };
        let messages = "give each patch whose commit in your checkout is marked ≠ or ! that commit's whole message, as a new version";
        match (marked.is_empty(), adds) {
            (_, 0) => format!("{messages}: {rest}"),
            (true, _) => format!(
                "take {commits} into the stack, as {places}, each with its commit's message and diff: {rest}"
            ),
            (false, _) => {
                format!("{messages}, and take {commits} into the stack, as {places}: {rest}")
            }
        }
    }

    /// Reconcile with HEAD asked (`reconcile::ask`), away from the screen
    /// as asks are started: what it does, said.
    fn reconcile(&mut self) {
        match crate::reconcile::ask(&self.path, &self.stack, &self.checkout) {
            Ok(_) if self.reconcile_restacks() => {
                self.status = "Reconcile with HEAD asked: at its turn, stacked takes the stack as HEAD has it, as the stack diff to HEAD reads it, in one edit that then waits for your review".into();
                self.reload();
                self.launch();
            }
            Ok(_) => {
                self.status = match self.reconcile_offered().unwrap_or_default() {
                    (_, 0) => "Reconcile with HEAD asked: at its turn, stacked gives each patch marked its commit's message, in one edit that then waits for your review".into(),
                    (m, _) if m.is_empty() => "Reconcile with HEAD asked: at its turn, stacked takes HEAD's commits on top of the stack into it, as new patches, in one edit that then waits for your review".into(),
                    _ => "Reconcile with HEAD asked: at its turn, stacked gives each patch marked its commit's message, and takes HEAD's commits on top of the stack into it, as new patches, in one edit that then waits for your review".into(),
                };
                self.reload();
                self.launch();
            }
            Err(e) => self.status = e.0,
        }
    }

    /// The mark of the patch the patches pane's cursor is on, if it is on
    /// one that has one, and its place.
    fn mark_here(&self) -> Option<(usize, &crate::head::Mark)> {
        if self.screen != Screen::Main
            || self.focus != Focus::List
            || self.on_banner
            || self.on_stack
            || self.on_head()
            || self.file_on().is_some()
        {
            return None;
        }
        Some((self.sel, self.head_here()?.mark(self.sel)?))
    }

    /// What the bottom bar says `?` explains, on a patch marked or on
    /// HEAD's row: `?: what the ! on patch 2 means`.
    fn marks_pointer(&self) -> Option<String> {
        if self.screen == Screen::Main
            && self.focus == Focus::List
            && !self.on_banner
            && self.on_head()
        {
            return Some(
                match self.head_here().map_or(0, crate::head::Head::locked) {
                    0 => "?: where HEAD is, and what Move HEAD does".into(),
                    n => format!("?: why HEAD is locked below patch {n}"),
                },
            );
        }
        let (k, m) = self.mark_here()?;
        Some(format!("?: what the {} on patch {} means", m.sign(), k + 1))
    }

    /// What `?` says first in the patches pane: on a patch marked `≠` or
    /// `!`, what the mark means, what it locks or grays, and how it clears;
    /// on HEAD's row, where HEAD is, its marks, every lock, and which of
    /// Move HEAD's cases applies.
    fn marks_help(&self) -> Vec<String> {
        if self.screen == Screen::Main
            && self.focus == Focus::List
            && !self.on_banner
            && self.on_head()
        {
            return self.head_help();
        }
        let Some((k, m)) = self.mark_here() else {
            return vec![];
        };
        let n = k + 1;
        match m {
            crate::head::Mark::Message => {
                let moves = match self.head_moves_here().map(|m| m.case) {
                    Some(Ok(crate::head::Case::AsLeft)) => {
                        "HEAD is as stacked last left it, so Move HEAD makes that commit again from the patch as it is now, its message too.".to_string()
                    }
                    Some(Ok(crate::head::Case::Kept)) => format!(
                        "{} to HEAD, keeping that commit as it is, so Move HEAD makes the commit again from the patch as it is now, its message too.",
                        capitalized(&self.head_here().and_then(crate::head::Head::refs_point).unwrap_or_default())
                    ),
                    _ => "Move HEAD writes the patch's message over the commit's only while HEAD is as stacked last left it, or while a branch or tag points to HEAD and keeps the commit, as the commit may be yours, amended outside stacked: until then, Move HEAD… shows why Move HEAD does not move HEAD, and what you can do, rather than moving HEAD; and editing in this checkout (pwd) is grayed.".to_string(),
                };
                vec![
                    format!("Patch {n} is marked ≠: its commit in your checkout has the patch's diff, but its message says something other than the patch's."),
                    moves,
                    "The mark clears once the two messages say the same: Reconcile with HEAD, in this patch's menu, gives the patch its commit's message, for your review; or reword the commit in your checkout to the patch's message, or let Move HEAD make the commit again from the patch.".into(),
                ]
            }
            crate::head::Mark::Revision { theirs, ours } => {
                let (names, so) = match ours {
                    None => (
                        format!("names {theirs}, which the patch does not name"),
                        "no second revision is made",
                    ),
                    Some(o) => (
                        format!("names {theirs}, where the patch names {o}"),
                        "its diff goes to the revision you keep",
                    ),
                };
                let locked = self.head_here().map_or(n, crate::head::Head::locked);
                vec![
                    format!("Patch {n} is marked !: its commit in your checkout {names}."),
                    format!(
                        "Move HEAD never rewrites nor drops that commit: HEAD is locked below patch {locked}, every commit up to it kept as it is in your checkout. Editing in this checkout (pwd) is grayed meanwhile, and the patch is not submitted to Phabricator, so that {so}."
                    ),
                    format!(
                        "The mark clears once the patch names {theirs} too, or the commit no longer names it: Reconcile with HEAD, in this patch's menu, gives the patch its commit's message, {theirs} with it, for your review; or reword the commit in your checkout."
                    ),
                ]
            }
        }
    }

    /// What `?` says on HEAD's row: where HEAD is, its marks, every lock,
    /// and which of Move HEAD's cases applies, or why none does.
    fn head_help(&self) -> Vec<String> {
        use crate::head::{At, Case, Mark};
        let (Some(h), Some(moves)) = (self.head_here(), self.head_moves_here()) else {
            return vec![];
        };
        let mut out = Vec::new();
        let on = h.on();
        out.push(match &h.at {
            At::Elsewhere => format!("HEAD of your checkout, {on}, is not on the stack: the stack's base is not below it."),
            At::Stack(o) if o.above.is_empty() && o.commits.is_empty() => {
                format!("HEAD of your checkout, {on}, is at the base of {}: it has none of the stack's patches.", self.stack)
            }
            At::Stack(o) if o.above.is_empty() => format!(
                "HEAD of your checkout, {on}, is at {}: its commits since the base are the stack's first patches.",
                crate::head::place(&self.stack, o.commits.len())
            ),
            At::Stack(o) => {
                let m = o.above.len();
                let commits = if m == 1 { "1 commit".to_string() } else { format!("{} commits", crate::paint::thousands(m)) };
                match o.commits.len() {
                    0 => format!("HEAD of your checkout, {on}, forks from the stack at its base: it has {commits} the stack does not have, and none of its patches."),
                    k => format!("HEAD of your checkout, {on}, has the stack's first {}, then {commits} the stack does not have: it forks from the stack after patch {k}.", if k == 1 { "patch".to_string() } else { format!("{k} patches") }),
                }
            }
        });
        if let At::Stack(o) = &h.at {
            let messages: Vec<usize> = o
                .marks
                .iter()
                .filter(|(_, _, m)| *m == Mark::Message)
                .map(|(k, _, _)| *k)
                .collect();
            match messages.as_slice() {
                [] => {}
                [k] => out.push(format!(
                    "Patch {} is marked ≠: its commit's message is not the patch's.",
                    k + 1
                )),
                ks => out.push(format!(
                    "{} are marked ≠: their commits' messages are not the patches'.",
                    capitalized(&crate::head::patches_said(ks))
                )),
            }
            for (k, _, m) in o.marks.iter().filter(|(_, _, m)| *m != Mark::Message) {
                out.push(format!("Patch {} is marked !: {}.", k + 1, m.said(*k)));
            }
        }
        if let Some(lock) = h.lock_said() {
            out.push(format!("{lock}. Move HEAD keeps every commit up to it as it is, and puts HEAD nowhere below it; editing in this checkout (pwd) is grayed meanwhile."));
        }
        out.push(match &moves.case {
            Ok(Case::AsLeft) => "HEAD is as stacked left it: Move HEAD replaces it with the stack as it is now.".into(),
            Ok(Case::OnStack) => "HEAD is on the stack with no marks: Move HEAD may put it at any patch, the commits it has taken as they are.".into(),
            Ok(Case::Kept) => format!(
                "{} to HEAD, keeping HEAD's commits as they are: Move HEAD may put HEAD at any patch, and leaves {} as {}.",
                capitalized(&h.refs_point().unwrap_or_default()),
                h.refs_said().unwrap_or_default(),
                if h.refs.len() == 1 { "it is" } else { "they are" }
            ),
            Err(why) => format!("{why}."),
        });
        // Refused: where to see why, and what to do.
        if moves.case.is_err() {
            out.push("Move HEAD…, in HEAD's menu, shows why Move HEAD does not move HEAD, and what you can do about it in your checkout.".into());
        }
        match self.reconcile_offered().unwrap_or_default() {
            _ if self.reconcile_restacks() => out.push("Reconcile with HEAD, in HEAD's menu, takes the stack as HEAD has it, as the interdiff reads it, in one edit for your review: the patches HEAD does not have are dropped, its commits that are none's are added, accepted, HEAD is on the stack.".into()),
            (m, 0) if m.is_empty() => {}
            (_, 0) => out.push("Reconcile with HEAD, in HEAD's menu, gives each patch marked its commit's message, in one edit for your review: accepted, the marks are gone.".into()),
            (m, _) if m.is_empty() => out.push("Reconcile with HEAD, in HEAD's menu, takes HEAD's commits on top of the stack into it, as new patches, in one edit for your review: accepted, HEAD is on the stack.".into()),
            _ => out.push("Reconcile with HEAD, in HEAD's menu, gives each patch marked its commit's message, and takes HEAD's commits on top of the stack into it, as new patches, in one edit for your review: accepted, the marks are gone, and HEAD is on the stack.".into()),
        }
        // One waiting its turn: dropped from HEAD's menu.
        if self.reconcile_drop_item().is_some() {
            out.push("Reconcile with HEAD waits its turn: Drop the waiting reconcile with HEAD…, in HEAD's menu, takes it out of the queue, as if it was never asked.".into());
        }
        out.push("The middle shows HEAD's interdiff: the stack diff from the stack to HEAD, HEAD's commits since the stack's base read as a stack. Press Enter or → to go into it, where Enter on a line writes a comment on it; Space for HEAD's menu, with Comment on this commit…, Move HEAD… and Reconcile with HEAD; ↑↓ for a patch, or the stack's header.".into());
        out
    }

    /// Runs `work` in a thread of its own; what it comes to is read when
    /// the screen is next drawn.
    fn spawn(&self, work: impl FnOnce() -> Done + Send + 'static) {
        let tx = self.bg.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }

    /// Starts what asks may go, and lands those whose agent is gone, away
    /// from the screen: the wrappers of the asks started here that have
    /// exited are waited for first, so that none is left a zombie. Every
    /// front-end calls it every few seconds.
    pub fn launch(&mut self) {
        #[cfg(feature = "try-push")]
        self.follow_pushes();
        if self.bg.launching {
            self.bg.again = true;
            return;
        }
        self.bg.launching = true;
        let path = self.path.clone();
        self.spawn(move || {
            if let Ok(db) = Db::load(&path) {
                ask::land_orphans(&path, &db);
            }
            Done::Launched(ask::launch(&path).err().map(|e| e.0))
        });
    }

    /// The try pushes followed that are due a look, looked at away from
    /// the screen, on Lando and Treeherder: as stacked runs, every few
    /// minutes, from where the database has them.
    #[cfg(feature = "try-push")]
    fn follow_pushes(&mut self) {
        if self.bg.following || crate::try_push::due_now(&self.db).is_empty() {
            return;
        }
        self.bg.following = true;
        let path = self.path.clone();
        self.spawn(move || Done::Followed(crate::try_push::follow_due(&path)));
    }

    /// What some work away from the screen came to.
    fn done(&mut self, d: Done) {
        match d {
            Done::Reached(t, ok) => self.reach_found(t, ok),
            Done::Closing(n, found) => self.closing_checked(n, found),
            #[cfg(feature = "try-push")]
            Done::Followed(news) => {
                self.bg.following = false;
                self.reload();
                if let Some(said) = news.into_iter().last() {
                    self.status = said;
                }
            }
            Done::Launched(e) => {
                self.bg.launching = false;
                if let Some(e) = e {
                    self.status = e;
                }
                if std::mem::take(&mut self.bg.again) {
                    self.launch();
                }
            }
            #[cfg(feature = "moz-phab")]
            Done::Pulling(p) => {
                if let Some((_, at)) = &mut self.bg.pull {
                    *at = p;
                }
            }
            #[cfg(feature = "moz-phab")]
            Done::PulledStack(name, pulled) => self.pulled_stack(name, pulled),
            #[cfg(feature = "moz-phab")]
            Done::Submitting(read) => self.submit_read(read),
            #[cfg(feature = "moz-phab")]
            Done::Fetched(said) => self.fetched(said),
            #[cfg(feature = "moz-phab")]
            Done::Compared(key, code) => self.code_compared(key, code),
            Done::Said(what, said) => {
                self.bg.doing.retain(|d| *d != what);
                // Pulled: the banner done with it; what it read is stored.
                #[cfg(feature = "moz-phab")]
                if what == "pulling" {
                    self.bg.pull = None;
                }
                self.status = said;
                // Moved: where HEAD is, looked at again, with the commits
                // the move recorded as patches (the database read again,
                // as each tick reads it).
                if what == MOVING_HEAD {
                    self.bg.moved += 1;
                    if Db::file_len(&self.path) != self.db.bytes_read() {
                        self.reload();
                    }
                    self.look_at_head();
                }
                // Submitted: the database read again, nothing fetched.
                #[cfg(feature = "moz-phab")]
                if what == submitting::SUBMITTING {
                    self.submitted();
                }
            }
            Done::Judged { name, rev, why } => {
                if self
                    .bg
                    .judging
                    .as_ref()
                    .is_some_and(|(n, r)| *n == name && *r == rev)
                {
                    self.bg.judging = None;
                }
                self.judged = Some(Judged { name, rev, why });
            }
            Done::Precreated(made, wrong) => {
                // Unless the bar said it at the start: the stack's checkout
                // is the one stacked runs in.
                if let Some(w) = wrong
                    .iter()
                    .find(|w| !crate::config::warnings().contains(w))
                {
                    self.status = w.clone();
                }
                match made {
                    Ok(Some(made)) if !self.bg.precreated.contains(&made) => {
                        self.bg.precreated.push(made)
                    }
                    Ok(_) => {}
                    Err(e) => {
                        self.status = format!("the agents' worktrees could not be made ahead: {e}")
                    }
                }
            }
            Done::Head {
                name,
                rev,
                head,
                clean,
                moves,
                changes,
                diff,
            } => {
                self.bg.heading = false;
                self.head = Some(HeadSeen {
                    name,
                    rev,
                    head,
                    clean,
                    moves,
                    changes,
                    when: Instant::now(),
                    stale: false,
                    diff,
                });
                // Looked at before a move of HEAD ended: looked at again, at
                // once.
                if moves != self.bg.moved {
                    self.check_head();
                }
                // The view of why Move HEAD does not move HEAD follows it.
                self.follow_head_why();
            }
            Done::HeadRead(read) => {
                let (head, read) = *read;
                self.head_why_read(head, read);
            }
            // What landed read first, so that what is said of the stop is
            // the last word; then what waited behind it goes.
            Done::Workspace(run, said) => {
                if let Some(k) = self.bg.doing.iter().position(|d| *d == LOCKING) {
                    self.bg.doing.remove(k);
                }
                self.status = said;
                self.reload();
                // Back to the review's menu, which now unlocks it, or keeps
                // it again, unless something else was opened meanwhile.
                if self.screen == Screen::Review
                    && self.mode == Mode::Normal
                    && self.reviewing.as_ref().is_some_and(|rv| rv.run == run)
                {
                    self.mode = Mode::Menu(self.review_dialog());
                }
            }
            Done::Mended(said) => {
                self.bg.mending = false;
                self.bg.mended = Some(Instant::now());
                match said {
                    Ok(said) if said.is_empty() => {}
                    Ok(said) => {
                        self.status = said.join("; ");
                        self.reload();
                    }
                    Err(e) => self.status = e,
                }
            }
            Done::Stopped(id, said) => {
                if let Some(k) = self.bg.doing.iter().position(|d| *d == STOPPING) {
                    self.bg.doing.remove(k);
                }
                self.reload();
                self.bg.stopping.retain(|s| *s != id);
                if let Some(said) = said {
                    self.status = said;
                }
                self.launch();
            }
        }
    }

    /// Stops the agent of run `id`, away from the screen, its ask landed
    /// as failed at once (`ask::stop`): the status says so once it is done,
    /// if `say`; what goes wrong, in any case.
    /// Whether comment (change, id) is locked by its try push under way.
    fn pushing(&self, change: &str, id: &str) -> bool {
        self.busy()
            .get(&(change.to_string(), id.to_string()))
            .is_some_and(|(_, run)| self.push_stop_said(run).is_some())
    }

    /// What stopping run `run` stops, when it is a try push's: following
    /// it, once it is pushed; else the push. None for any other run.
    fn push_stop_said(&self, run: &str) -> Option<&'static str> {
        #[cfg(feature = "try-push")]
        if let Some(p) = self.db.run(run).and_then(|r| r.push.as_ref()) {
            return Some(if p.link.is_some() {
                "stop following the try push"
            } else {
                "stop the try push"
            });
        }
        let _ = run;
        None
    }

    /// What stopping try push `run` asks first, if the run is one.
    fn push_stop_menu(&self, run: &str) -> Option<Menu> {
        #[cfg(feature = "try-push")]
        if let Some(p) = self.db.run(run).and_then(|r| r.push.as_ref()) {
            let (title, yes) = match p.link {
                Some(_) => (
                    "stop following the try push? it goes on in CI; the comment unlocks, and a reply on it says that stacked stopped following it",
                    "Stop following it",
                ),
                None => (
                    "stop the try push? mach is stopped with it, and the comment unlocks: nothing is pushed, unless mach had sent the push already",
                    "Stop it",
                ),
            };
            return Some(Menu::ask(
                title,
                Item::new(yes, Action::Stop(run.to_string())),
                "Let it go on",
                true,
            ));
        }
        let _ = run;
        None
    }

    /// The dialog that kills one process of run `run`'s claude, which gave
    /// its result but has not exited (`ask::answered`): a line for each
    /// process of claude's tree, read now (`ask::claude_tree`), claude
    /// first, each indented under its parent, its pid then its command line
    /// (cut to the box), then Cancel. ↑↓ or the mouse pick a line, Enter
    /// kills its process alone. The line of process `on` picked, while it
    /// is there. None once claude is gone.
    fn kill_menu(&self, run: &str, on: Option<u32>) -> Option<Menu> {
        let tree = ask::claude_tree(&self.db, run);
        if tree.is_empty() {
            return None;
        }
        let mut items: Vec<Item> = tree
            .iter()
            .map(|(depth, p)| {
                Item::new(
                    format!("{}{} {}", "  ".repeat(*depth), p.pid, p.command),
                    Action::Kill(run.to_string(), p.pid, p.command.clone()),
                )
            })
            .collect();
        items.push(Item::line());
        items.push(Item::new("Cancel", Action::Cancel));
        let mut m = Menu::new(KILL_TITLE, items, None);
        m.say_parts(vec![vec![(
            "Claude gave its answer but has not exited: something it started still runs, and the ask lands only once claude exits. Enter sends SIGTERM to the process picked, and to no other.".to_string(),
            color::note(),
        )]]);
        if let Some(k) = on.and_then(|pid| tree.iter().position(|(_, p)| p.pid == pid)) {
            m.sel = k;
        }
        Some(m)
    }

    /// The run whose processes the dialog open kills from, if it is open.
    fn killing(&self) -> Option<String> {
        let Mode::Menu(m) = &self.mode else {
            return None;
        };
        m.items.iter().find_map(|i| match &i.action {
            Action::Kill(run, ..) => Some(run.clone()),
            _ => None,
        })
    }

    /// The dialog that kills from run `run`'s claude read again, process
    /// `on` picked if it is still there, else the line it was on; closed
    /// once claude is gone, the status line saying so.
    fn kill_again(&mut self, run: &str, on: Option<u32>) {
        let (at, sel) = match &self.mode {
            Mode::Menu(m) => (m.at, Some(m.sel)),
            _ => (None, None),
        };
        match self.kill_menu(run, on) {
            Some(mut m) => {
                if on.is_none_or(|pid| {
                    !m.items
                        .iter()
                        .any(|i| matches!(&i.action, Action::Kill(_, p, _) if *p == pid))
                }) {
                    let last = m
                        .items
                        .iter()
                        .rposition(|i| matches!(i.action, Action::Kill(..)))
                        .unwrap_or(0);
                    m.sel = sel.unwrap_or(0).min(last);
                }
                m.at = at;
                self.mode = Mode::Menu(m);
            }
            None => {
                self.mode = Mode::Normal;
                self.status = "claude has exited: its ask lands with the answer it gave".into();
            }
        }
    }

    /// What stopping run `run` does, when it is a lint job under way: the
    /// linter stopped, or the job, waiting its turn, dropped. None for any
    /// other run.
    fn lint_stop_said(&self, run: &str) -> Option<&'static str> {
        match crate::lint::step_of(self.db.run(run)?)? {
            crate::lint::Step::Running => Some("stop the linter"),
            crate::lint::Step::Waiting => Some("drop the waiting lint job"),
        }
    }

    /// The item that stops lint job `run`, asking first, if it is under
    /// way: `Stop the linter…`, or, waiting its turn, `Drop the waiting lint
    /// job…`.
    fn lint_stop_item(&self, run: &str) -> Option<Item> {
        let label = match crate::lint::step_of(self.db.run(run)?)? {
            crate::lint::Step::Running => "Stop the linter…",
            crate::lint::Step::Waiting => "Drop the waiting lint job…",
        };
        Some(Item::new(label, Action::AskStop(run.to_string())))
    }

    /// What stopping lint job `run` asks first, if the run is one under
    /// way: the linter stopped, the job landing as stopped, nothing changed;
    /// or the job waiting its turn dropped, and the edits asked after it
    /// no longer waiting for it.
    fn lint_stop_menu(&self, run: &str) -> Option<Menu> {
        let r = self.db.run(run)?;
        let (title, yes, no, mut said) = match crate::lint::step_of(r)? {
            crate::lint::Step::Running => (
                "stop the linter?",
                "Stop it",
                "Let it go on",
                vec!["Its process is stopped, the linter with it, and the lint job lands at once, as stopped: nothing changes in the stack, and the fixes it made so far are thrown away.".to_string()],
            ),
            crate::lint::Step::Waiting => (
                "drop the lint job that waits its turn? Nothing was linted yet",
                "Drop it",
                "Keep it",
                vec!["It is taken off the queue: nothing is linted, and nothing changes in the stack.".to_string()],
            ),
        };
        if crate::lint::step_of(r) == Some(crate::lint::Step::Waiting) {
            said.extend(banner::edits_after_said(&self.db, &r.stack, run));
        }
        let mut m = Menu::ask(
            title,
            Item::new(yes, Action::Stop(run.to_string())),
            no,
            true,
        );
        m.note = Some(said.join("\n"));
        Some(m)
    }

    /// Lint job `id` stopped, or dropped, away from the screen: the status
    /// line says what came of it once it is, and what waited for it goes.
    fn stop_lint(&mut self, id: String) {
        if self.bg.stopping.contains(&id) {
            self.status = "the linter is being stopped already".into();
            return;
        }
        let running =
            self.db.run(&id).and_then(crate::lint::step_of) == Some(crate::lint::Step::Running);
        self.bg.stopping.push(id.clone());
        self.bg.doing.push(STOPPING);
        self.status = if running {
            "stopping the linter…".into()
        } else {
            "dropping the waiting lint job…".into()
        };
        let path = self.path.clone();
        self.spawn(move || {
            let said = match crate::lint::stop(&path, &id) {
                Ok((r, true)) if r.summary == crate::lint::DROPPED => "the waiting lint job was dropped: nothing was linted, and the stack is as it was".to_string(),
                Ok((_, true)) => "the linter was stopped, and nothing landed: the stack is as it was, and can be edited by hand again".to_string(),
                Ok((r, false)) => format!("the lint job was over before it could be stopped: {}", r.summary),
                Err(e) => e.0,
            };
            Done::Stopped(id, Some(said))
        });
    }

    /// Try push `id` stopped away from the screen: following it, or the
    /// push; the status line says what came of it once it is.
    #[cfg(feature = "try-push")]
    fn stop_try_push(&mut self, id: String) {
        if self.bg.stopping.contains(&id) {
            self.status = "the try push is being stopped already".into();
            return;
        }
        self.bg.stopping.push(id.clone());
        self.bg.doing.push(STOPPING);
        self.status = "stopping the try push…".into();
        let path = self.path.clone();
        self.spawn(move || {
            let said = crate::try_push::stop(&path, &id).unwrap_or_else(|e| e.0);
            Done::Stopped(id, Some(said))
        });
    }

    fn stop(&mut self, id: String, say: bool) {
        if self.bg.stopping.contains(&id) {
            if say {
                self.status = "the agent is being stopped already".into();
            }
            return;
        }
        self.bg.stopping.push(id.clone());
        self.bg.doing.push(STOPPING);
        let path = self.path.clone();
        self.spawn(move || {
            let said = match ask::stop(&path, &id) {
                Ok((_, true)) => {
                    say.then(|| "the agent was stopped, and its ask landed as failed".to_string())
                }
                Ok((r, false)) => say.then(|| {
                    format!(
                        "the agent's ask had landed before it could be stopped: {}",
                        r.summary
                    )
                }),
                Err(e) => Some(e.0),
            };
            Done::Stopped(id, said)
        });
    }

    /// Reads what the work away from the screen came to; whether it came
    /// to anything.
    fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok(d) = self.bg.rx.try_recv() {
            self.done(d);
            any = true;
        }
        any
    }

    /// Whether work is being done away from the screen: starting asks,
    /// pulling, importing, checking.
    pub fn working(&self) -> bool {
        self.bg.launching
            || !self.bg.doing.is_empty()
            || self.bg.judging.is_some()
            || self.bg.closing.is_some()
            || self.following()
    }

    /// Whether the try pushes followed are being looked at: never, built
    /// without the `try-push` feature.
    fn following(&self) -> bool {
        #[cfg(feature = "try-push")]
        return self.bg.following;
        #[cfg(not(feature = "try-push"))]
        return false;
    }

    /// Whether what Phabricator has of the stack's revisions is being read,
    /// or compared with the patch shown: never, built without the
    /// `moz-phab` feature.
    fn reading_statuses(&self) -> bool {
        #[cfg(feature = "moz-phab")]
        return self.reading_phabricator();
        #[cfg(not(feature = "moz-phab"))]
        return false;
    }

    /// Waits for the work away from the screen to be done, the files read
    /// to show whole too, and the ask dialog's check of the network.
    pub fn settle(&mut self) {
        self.undrawn = true;
        while self.bg.launching
            || !self.bg.doing.is_empty()
            || self.bg.judging.is_some()
            || self.bg.closing.is_some()
            || self.bg.heading
            || self.following()
            || self.reading_statuses()
            || self.bg.reaching.is_some()
            || self.bg.mending
        {
            match self.bg.rx.recv_timeout(Duration::from_secs(60)) {
                Ok(d) => self.done(d),
                Err(_) => break,
            }
        }
        self.wholes.wait();
        self.changes.wait();
        self.reload();
    }

    /// The comments the agent is working on: read again only when the
    /// database has read more than an agent's stream (`Db::changes`), which
    /// they do not depend on. Not when it has more records (`Db::end_rev`):
    /// a line read cut short holds its record's place, so the same line
    /// read whole adds none, though it may be an ask landing; the stream
    /// open in place would then fold only once something more is written.
    fn busy(&self) -> std::rc::Rc<Busy> {
        let key = self.db.changes();
        if let Some((k, b)) = &*self.busy_memo.borrow()
            && *k == key
        {
            return b.clone();
        }
        let b = std::rc::Rc::new(ask::with_agent(&self.db));
        *self.busy_memo.borrow_mut() = Some((key, b.clone()));
        b
    }

    /// The comments whose reply from the agent waits for review: to its
    /// run, and the reply's place in what the run holds.
    fn held_replies(&self) -> std::rc::Rc<Held> {
        let key = self.db.changes();
        if let Some((k, h)) = &*self.held_memo.borrow()
            && *k == key
        {
            return h.clone();
        }
        let h = std::rc::Rc::new(crate::held::replies_waiting(&self.db));
        *self.held_memo.borrow_mut() = Some((key, h.clone()));
        h
    }

    pub fn current(&self) -> Option<&Stack> {
        self.db.stack(&self.stack).ok()
    }

    fn patch_id(&self) -> Option<String> {
        self.current()?.patches.get(self.sel).cloned()
    }

    /// The patch the middle pane is on, when it is on a patch rather than
    /// on the stack.
    fn shown_patch(&self) -> Option<&Patch> {
        let id = self.patch_id().filter(|_| !self.no_patch())?;
        Some(self.db.patch(&id))
    }

    /// Whether the middle shows no patch: the stack's own view, or HEAD's
    /// interdiff (`on_head`).
    fn no_patch(&self) -> bool {
        self.on_stack || self.on_head()
    }

    /// HEAD's commit while the middle shows HEAD's interdiff.
    fn head_shown(&self) -> Option<&str> {
        self.head_here()
            .filter(|_| self.on_head())
            .map(|h| h.commit.as_str())
    }

    fn patch_count(&self) -> usize {
        self.current().map_or(0, |s| s.patches.len())
    }

    fn patch_title(&self) -> String {
        self.patch_id()
            .map(|id| self.db.patch(&id).title().to_string())
            .unwrap_or_default()
    }

    /// The change the middle pane's comments are on: the stack's own when
    /// the cursor is on the stack, else the selected patch's.
    pub fn subject_change(&self) -> Option<String> {
        if self.no_patch() {
            self.current().map(|_| stack_change(&self.stack))
        } else {
            self.patch_id().map(|id| self.db.patch(&id).change.clone())
        }
    }

    /// What the middle shows the comments of, which the filter's choices
    /// count, said: `patch 3`, the patch picked, or `the stack's own
    /// comments`.
    fn counted_on(&self) -> String {
        if self.head_shown().is_some() {
            return "the comments on HEAD's commit".into();
        }
        match self.subject_change() {
            Some(c) if c != stack_change(&self.stack) => format!("patch {}", self.sel + 1),
            _ => "the stack's own comments".into(),
        }
    }

    /// Every comment the middle pane could show, before the filter: the
    /// stack's own oldest first, or the patch's.
    fn subject_notes(&self) -> Vec<Note> {
        let Some(change) = self.subject_change() else {
            return vec![];
        };
        let mut notes: Vec<Note> = self
            .db
            .notes(&change)
            .into_iter()
            .filter(|n| self.on_subject(n))
            .cloned()
            .collect();
        if self.no_patch() {
            notes.sort_by_key(|n| self.db.note_first(&n.change, &n.id).unwrap_or(0));
        }
        notes
    }

    /// Whether `n`, of the middle's change, is of what it shows: while it
    /// shows HEAD's interdiff, one on HEAD's commit alone.
    fn on_subject(&self, n: &Note) -> bool {
        self.head_shown()
            .is_none_or(|sha| n.on_commit() == Some(sha))
    }

    /// Whether `n` is on a line its patch's version in the stack lacks.
    fn gone(&self, n: &Note, lines: &HashSet<String>) -> bool {
        !n.on_stack() && !crate::view::has_place(lines, &n.line)
    }

    /// The keys a comment can be on of the middle's patch: none on the
    /// stack, or HEAD. A patch's id is the hash of all it holds, and its
    /// keys stay what they were for as long as it is shown.
    fn line_keys(&self) -> std::rc::Rc<HashSet<String>> {
        let id = match (self.no_patch(), self.patch_id()) {
            (false, Some(id)) => id,
            _ => return std::rc::Rc::default(),
        };
        if let Some((of, keys)) = &*self.keys_memo.borrow()
            && *of == id
        {
            return keys.clone();
        }
        let keys = std::rc::Rc::new(note_keys(self.db.patch(&id)));
        *self.keys_memo.borrow_mut() = Some((id, keys.clone()));
        keys
    }

    /// The stack diff from stack `before` to `after`, as
    /// `history::stacks_diff` makes it, with `code` or not: kept for the
    /// next ask of the same, the last few of them. A stack diff is made of
    /// the patches of either stack, each its id the hash of all it holds,
    /// and of their bases and repositories: the same of those, the same
    /// diff.
    pub(super) fn stacks_diff(
        &self,
        before: &Stack,
        after: &Stack,
        code: bool,
    ) -> std::rc::Rc<Vec<crate::history::Diffed>> {
        let side = |s: &Stack| (s.patches.clone(), s.base.clone());
        let key = (side(before), side(after), code);
        let mut memo = self.stacks_memo.borrow_mut();
        if let Some(i) = memo.iter().position(|(k, _)| *k == key) {
            let kept = memo.remove(i);
            let diff = kept.1.clone();
            memo.push(kept);
            return diff;
        }
        let diff = std::rc::Rc::new(crate::history::stacks_diff(
            &self.db,
            Some(before),
            Some(after),
            code,
        ));
        if memo.len() >= 4 {
            memo.remove(0);
        }
        memo.push((key, diff.clone()));
        diff
    }

    /// Whether the filter `show` lets `n` be shown.
    fn shows(&self, show: Show, n: &Note, busy: &Busy, gone: bool) -> bool {
        shows(show, n, busy, &self.held_replies(), gone)
    }

    /// The comments the filter lets the middle pane show: the closed ones,
    /// each as it was, when the filter is those.
    fn shown_notes(&self) -> Vec<Note> {
        if self.show == Show::Closed {
            return self.closed().into_iter().map(|(_, n)| n).collect();
        }
        let busy = self.busy();
        let lines = self.line_keys();
        self.subject_notes()
            .into_iter()
            .filter(|n| self.shows(self.show, n, &busy, self.gone(n, &lines)))
            .collect()
    }

    /// The comments the middle pane would show that were closed: each as it
    /// was last, with the rev that deleted it.
    fn closed(&self) -> Vec<(usize, Note)> {
        let closed = self
            .subject_change()
            .map(|c| self.db.deleted_notes(&self.stack, &c))
            .unwrap_or_default();
        closed
            .into_iter()
            .filter(|(_, n)| self.on_subject(n))
            .collect()
    }

    /// How many of the middle pane's comments each filter would show.
    pub fn show_counts(&self) -> Vec<(Show, usize)> {
        let busy = self.busy();
        let lines = self.line_keys();
        let notes = self.subject_notes();
        Show::ALL
            .into_iter()
            .map(|s| match s {
                Show::Closed => (s, self.closed().len()),
                _ => (
                    s,
                    notes
                        .iter()
                        .filter(|n| self.shows(s, n, &busy, self.gone(n, &lines)))
                        .count(),
                ),
            })
            .collect()
    }

    fn tag(&self, n: &Note, busy: &Busy) -> String {
        note_state(&self.db, &self.stack, n, busy)
    }

    /// The stacks the answer-only asks were asked on that the turns of
    /// `notes` name, by rev, while the stack has changed since: how old each
    /// is, said, for the headings of those turns (`Deco::ages`). Counted
    /// along the tree of edits by its index alone, each stack once.
    fn ages_of<'a>(&self, notes: impl IntoIterator<Item = &'a Note>) -> HashMap<usize, String> {
        let mut out: HashMap<usize, Option<String>> = HashMap::new();
        for n in notes {
            for t in thread_turns(&n.text) {
                if let Some(rev) = t.stack.filter(|_| t.role == Role::Agent) {
                    out.entry(rev).or_insert_with(|| {
                        self.db
                            .since(&self.stack, rev)
                            .and_then(crate::thread::asked_on_said)
                    });
                }
            }
        }
        out.into_iter()
            .filter_map(|(rev, said)| Some((rev, said?)))
            .collect()
    }

    /// The tags and streams of `notes`.
    fn deco(&self, notes: &[Note]) -> Deco {
        let busy = self.busy();
        let mut deco = Deco::default();
        if let Some((id, turns)) = self.written_turns() {
            deco.writing.insert(id, turns);
        }
        // A closed comment says when it was, on its first line.
        let deleted: HashMap<String, usize> = match self.show {
            Show::Closed => self
                .closed()
                .into_iter()
                .map(|(rev, n)| (n.id, rev))
                .collect(),
            _ => HashMap::new(),
        };
        deco.pointed = self.pointed_of(notes);
        deco.patches = self.current().map(|s| s.patches.len());
        // A closed comment as it was: its answers said as they were too.
        if self.show != Show::Closed {
            deco.ages = self.ages_of(notes);
        }
        for n in notes {
            let tag = match deleted.get(&n.id) {
                Some(rev) => format!("closed @{rev}"),
                None => self.tag(n, &busy),
            };
            if !tag.is_empty() {
                deco.tags.insert(n.id.clone(), tag);
            }
            if self.show != Show::Closed && self.db.collapsed(&n.change, &n.id) {
                deco.collapsed.insert(n.id.clone());
            }
            if let Some((_, run)) = busy.get(&(n.change.clone(), n.id.clone()))
                && self.db.git_worktree_locked_cache_of(run).is_none()
            {
                let lines = match &self.mode {
                    Mode::Stream { change, id, up } if *change == n.change && *id == n.id => {
                        let all = ask::tail(&self.db, run, usize::MAX);
                        let room = (self.body_h / 2).max(5);
                        let end = all.len().saturating_sub(*up);
                        all[end.saturating_sub(room)..end].to_vec()
                    }
                    // A try push's: the last lines of what it runs and of
                    // what mach writes, each step's command as `$ …`.
                    _ if self.push_stop_said(run).is_some() => {
                        let lines = ask::tail(&self.db, run, self.cfg.view.stream_lines);
                        if lines.is_empty() {
                            vec!["the try push is starting…".into()]
                        } else {
                            lines
                        }
                    }
                    // Starting, one line says what it runs: the command
                    // first, cut where the line ends; or what stacked does
                    // first, said as it says it.
                    _ => match ask::starting(&self.db, run) {
                        Some(doing) => vec![doing],
                        None => {
                            let lines = ask::tail(&self.db, run, self.cfg.view.stream_lines);
                            if lines.is_empty() {
                                vec!["the agent is starting…".into()]
                            } else {
                                lines
                            }
                        }
                    },
                };
                deco.streams.insert(n.id.clone(), lines);
            }
        }
        deco
    }

    fn rebuild(&mut self, width: usize) {
        let mut notes = self.shown_notes();
        // The comment written on in the middle: its references as the editor
        // has them, under it.
        let attaching = self
            .writing()
            .filter(|e| self.refs_in_rows(e) && self.attachable(&e.target))
            .and_then(|e| Some((self.comment_of(&e.target)?, e.attached.clone())));
        if let Some(((change, id), attached)) = &attaching
            && let Some(n) = notes
                .iter_mut()
                .find(|n| n.change == *change && n.id == *id)
        {
            n.attached = attached.clone();
        }
        let stream = match &self.mode {
            Mode::Stream { id, up, .. } => format!("{id}:{up}"),
            _ => String::new(),
        };
        let subject = if self.on_stack {
            format!("stack:{}", self.stack)
        } else if let Some(sha) = self.head_shown() {
            format!("head:{}:{sha}", self.stack)
        } else {
            self.patch_id().unwrap_or_default()
        };
        // Built again when what they show changed: a record that is not a
        // line of an agent's stream, or the stream of a comment shown, not
        // each line any agent writes.
        let busy = self.busy();
        let streams: String = notes
            .iter()
            .filter_map(|n| busy.get(&(n.change.clone(), n.id.clone())))
            .map(|(_, run)| format!("{}.", self.db.event_count(run)))
            .collect();
        // Each file whole, once read (`3`); its hunks meanwhile.
        let whole = self.whole_here();
        let whole_said = match &whole {
            None if self.whole_files && !self.no_patch() => "reading",
            None => "",
            Some(Ok(_)) => "whole",
            Some(Err(_)) => "unread",
        };
        // With the hunks shown, the files read for the comments on lines
        // in no hunk, the hunk of each drawn once they are.
        let around = self.around_here(&notes);
        let around_said = match &around {
            None => "",
            Some(Ok(_)) => "around",
            Some(Err(_)) => "around unread",
        };
        let written = self.written_turns();
        // The Phabricator line over the patch's message, as it changes: its
        // comparisons, and how long ago it was fetched, as it is drawn.
        #[cfg(feature = "moz-phab")]
        let line = self.line_key();
        #[cfg(not(feature = "moz-phab"))]
        let line = "";
        // HEAD's interdiff, as it is drawn: its view, and what of it was
        // read, the changes of its patches too.
        let head = self.head_drawn_key();
        let want = format!(
            "{subject}\0{width}\0{}\0{streams}\0{:?}\0{stream}\0{}\0{}\0{:?}\0{:?}\0{whole_said}\0{around_said}\0{line}\0{head}",
            self.db.changes(),
            self.show,
            self.body_h,
            self.reading,
            written,
            attaching
        );
        if self.built.as_deref() == Some(&want) {
            return;
        }
        let same = self.subject.as_deref() == Some(subject.as_str());
        // Leaving what the panes showed: where their cursors were, kept.
        if !same && let Some(was) = self.subject.clone() {
            self.keep_panes(&was);
        }
        let refs: Vec<&Note> = notes.iter().collect();
        let mut deco = self.deco(&notes);
        if self.reading && !self.no_patch() {
            deco.read = self
                .shown_patch()
                .map(|p| crate::progress::read_keys(&self.db, p));
            deco.whitespace = self.cfg.view.whitespace_needs_review;
        }
        // Built otherwise than last, each file whole or not, for another
        // view of the code, or to another width (the reading mode's margin).
        let shape = match &whole {
            None => 0,
            Some(Ok(_)) => 1,
            Some(Err(_)) => 2,
        };
        let form = (shape, width, self.drawn_layout(self.mid_w));
        let arrived = self.form.is_some_and(|(was, ..)| was == 0) && shape == 1;
        let reformed = self.form.is_some_and(|f| f != form);
        // The view of the code the rows were last built for, to tell
        // whether the middle was at its top.
        let was_layout = self.form.map_or(form.2, |f| f.2);
        deco.whole = whole;
        deco.around = around;
        let rows = if self.on_stack {
            match self.current() {
                Some(s) => {
                    let base = s
                        .base
                        .as_deref()
                        .map_or(String::new(), |b| format!(" on {}", &b[..12.min(b.len())]));
                    let about = format!(
                        "the stack {} · {} patch{}{base}",
                        self.stack,
                        s.patches.len(),
                        if s.patches.len() == 1 { "" } else { "es" }
                    );
                    let titles: Vec<String> = s
                        .patches
                        .iter()
                        .map(|id| self.db.patch(id).title().to_string())
                        .collect();
                    stack_rows(
                        &about,
                        &titles,
                        &refs,
                        width,
                        &deco,
                        self.head_here().map(|h| h.commit.as_str()),
                    )
                }
                None => vec![],
            }
        } else if self.head_shown().is_some() {
            self.head_rows(width, &refs, &deco)
        } else {
            match self.patch_id() {
                // The Phabricator line over the message, first.
                Some(id) => {
                    let p = self.db.patch(&id);
                    let mut rows = self.phab_rows(p, width);
                    rows.extend(patch_rows(p, &refs, width, &deco));
                    rows
                }
                None => vec![],
            }
        };
        // The rows as they were, to find the cursor and the comments pane's
        // pick again in those built now.
        let was = std::mem::replace(&mut self.rows, rows);
        self.built = Some(want);
        self.subject = Some(subject.clone());
        self.form = Some(form);
        self.panes = Arc::new(pane_streams(&self.rows));
        // The comments pane and the status line go with the half of the
        // middle the cursor is in: the other half, drawn, leaves them as
        // they are.
        let here = !self.drawing_beside;
        if !same {
            // On the message's header, the Phabricator line over it in
            // sight.
            self.cursor = self.rows.iter().position(|r| !r.phab).unwrap_or(0);
            self.top = 0;
            self.hidden = None;
            if here {
                self.note_sel = 0;
            }
            self.compact.reset();
            // Back on what they showed before: where they were.
            self.back_to_panes(&subject);
        } else if !was.is_empty() && !self.rows.is_empty() {
            // The same patch or stack, built otherwise, or as its comments
            // came, went or changed (closed, reopened, hidden, moved away,
            // written on, answered; the agent's stream growing; lines marked
            // read): the cursor found again on what it was on, by what it
            // is, rather than as many rows down. On a comment gone, on the
            // line it was on (`rows::again`). Moved by that, it stays on its
            // line of the screen, the line it was drawn on last, if it is
            // still on the row drawn there.
            let cursor = self.cursor.min(was.len() - 1);
            let (mut i, mut moved) = crate::rows::again(&was, cursor, &self.rows);
            // On a turn the editor writes again, not shown meanwhile: back
            // on it once it is written, where the editor was.
            let hides = |r: &Row| {
                written.as_ref().is_some_and(|(id, (from, to))| {
                    r.note.as_ref() == Some(id)
                        && !r.is_reference()
                        && r.turn.is_some_and(|t| (*from..*to).contains(&t))
                })
            };
            let mut back = false;
            if hides(&was[cursor]) {
                self.hidden = Some(crate::rows::place(&was, cursor));
            } else if written.is_none()
                && let Some(at) = self.hidden.take()
                && let Some(there) = crate::rows::found(&self.rows, &at)
            {
                (i, moved) = there;
                back = true;
            }
            // The Phabricator line over the message grown or shrunk, the
            // middle at its top: it stays at its top, the line whole in
            // sight, rather than the cursor on its line of the screen.
            let at_top = match was_layout {
                Layout::Compact => self.compact.top == [0, 0],
                _ => self.top == 0,
            };
            let phab = |rows: &[Row]| rows.iter().take_while(|r| r.phab).count();
            let line_moved = at_top && phab(&was) != phab(&self.rows);
            let y = self
                .cursor_y
                .filter(|&y| !back && !line_moved && self.drawn_rows.contains(&(cursor, y)));
            if reformed || i != cursor {
                match (self.built.clone(), y) {
                    (Some(built), Some(y)) => self.keep = Some((built, i, y)),
                    _ if reformed => self.top = i.saturating_sub(self.body_h / 3),
                    _ => {}
                }
            }
            self.cursor = i;
            match moved {
                Some(m) if here => self.status = moved_said(&m),
                None if here && arrived && self.status == READING_WHOLE => {
                    self.status = WHOLE.into()
                }
                _ => {}
            }
            // The comments pane on the comment it had picked; with that one
            // gone, on the next one, or the one before at the end. The
            // middle's cursor stays where it is.
            if here {
                let ids = |rows: &[Row]| -> Vec<String> {
                    rows.iter()
                        .filter(|r| r.head)
                        .filter_map(|r| r.note.clone())
                        .collect()
                };
                self.note_sel = pick_again(&ids(&was), self.note_sel, &ids(&self.rows));
            }
        }
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
        if here {
            self.note_sel = self.note_sel.min(self.notes().len().saturating_sub(1));
            // Nothing listed: the comments pane's cursor on its header, which
            // says why.
            if self.notes().is_empty() {
                self.notes_head = true;
            }
        }
        if let Some(w) = self.want.take() {
            let at = match &w {
                Want::Note(id) => self
                    .rows
                    .iter()
                    .position(|r| r.head && r.note.as_deref() == Some(id)),
                Want::Line(key) => self
                    .rows
                    .iter()
                    .position(|r| r.key.as_deref() == Some(key) && r.note.is_none()),
                Want::Msg(k) => self
                    .rows
                    .iter()
                    .position(|r| r.msg_at == Some(*k) && r.note.is_none()),
                Want::Diff(k) => self
                    .rows
                    .iter()
                    .position(|r| r.diff_at == Some(*k) && r.note.is_none()),
                Want::Near(path, line) => self
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.note.is_none() && r.path.as_deref() == Some(path.as_str()))
                    .min_by_key(|(_, r)| r.new_no.map_or(usize::MAX, |n| n.abs_diff(*line)))
                    .map(|(i, _)| i),
                Want::File(path) => self.file_row(path),
            };
            match at {
                Some(i) => {
                    self.cursor = i;
                    self.top = i.saturating_sub(self.body_h / 3);
                    self.compact.cursor = None;
                    // Not on the line of the screen of the row it was on.
                    self.keep = None;
                    if matches!(w, Want::File(_)) {
                        self.keep = self.built.clone().map(|built| (built, i, 0));
                    }
                }
                // Not shown as filtered: all of them are, for it.
                None if matches!(w, Want::Note(_)) && self.show != Show::All => {
                    self.show = Show::All;
                    self.status = "showing all the comments, for that one".into();
                    self.want = Some(w);
                    self.built = None;
                    self.rebuild(width);
                }
                None => {}
            }
        }
    }

    /// Whether the comments pane is there: there are comments to show, or
    /// the cursor is in it, which → puts there though it lists nothing (its
    /// header says so, and the line under it why: `nothing_listed`); and the
    /// pane was not put away. With no comment to show, it goes once the
    /// cursor leaves it, the middle keeping its width.
    pub fn notes_shown(&self) -> bool {
        self.screen == Screen::Main
            && self.comments.shown()
            && (self.notes_to_show() || self.focus == Focus::Notes)
    }

    /// Whether the comments pane has comments to show, the filter aside:
    /// the closed ones, when it shows those; else those of what the middle
    /// shows.
    fn notes_to_show(&self) -> bool {
        match self.show {
            Show::Closed => !self.closed().is_empty(),
            _ => !self.subject_notes().is_empty(),
        }
    }

    /// Why the comments pane lists nothing, said under its header: the
    /// filter shows the closed comments, and none is closed here; the
    /// patch, or the stack, has no comment; or the filter hides all of
    /// them.
    fn nothing_listed(&self) -> String {
        let patch = matches!(self.subject_change(), Some(c) if c != stack_change(&self.stack));
        let total = self.subject_notes().len();
        let pick = "Filter comments…, on this header, picks another.";
        match self.show {
            Show::Closed if patch => {
                format!("The filter shows the closed comments, and this patch has none: {pick}")
            }
            Show::Closed => format!(
                "The filter shows the closed comments, and the stack has none of its own: {pick}"
            ),
            _ if (total == 0 || self.show == Show::All) && patch => {
                "This patch has no comments.".into()
            }
            _ if total == 0 || self.show == Show::All => {
                "The stack has no comments of its own.".into()
            }
            s => {
                let shows = match s {
                    Show::Nothing => "no comment".to_string(),
                    Show::ToReadAnswer => "the comments to read, from an answer".into(),
                    Show::ToReadChange => "the comments to read, from a change".into(),
                    s => format!("the comments {}", s.name()),
                };
                let hides = match (total, patch) {
                    (1, true) => "this patch's only comment".to_string(),
                    (1, false) => "the stack's only comment of its own".into(),
                    (n, true) => format!("all {n} of this patch's"),
                    (n, false) => format!("all {n} of the stack's own"),
                };
                format!("The filter shows {shows}, and hides {hides}: {pick}")
            }
        }
    }

    /// The comments the middle pane shows, in its order: each its first row
    /// and its id.
    pub fn notes(&self) -> Vec<(usize, String)> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.head)
            .filter_map(|(i, r)| Some((i, r.note.clone()?)))
            .collect()
    }

    /// The comment the middle pane's cursor is in, of `notes()`.
    fn note_at_cursor(&self) -> Option<usize> {
        let id = self.rows.get(self.cursor)?.note.as_ref()?;
        self.notes().iter().position(|(_, n)| n == id)
    }

    /// Goes to the selected comment in the middle pane: its first row a
    /// third of the way down, the cursor on it.
    fn go_to_note(&mut self) {
        if let Some((row, id)) = self.notes().get(self.note_sel).cloned() {
            self.cursor = row;
            self.top = row.saturating_sub(self.body_h / 3);
            self.focus = Focus::Diff;
            // On a commit that is not HEAD's: which, to find it.
            let head = self.head_here().map(|h| h.commit.clone());
            if let Some(sha) = self
                .subject_change()
                .and_then(|c| self.db.note(&c, &id))
                .and_then(Note::on_commit)
                .filter(|sha| head.as_deref() != Some(*sha))
            {
                self.status = format!("This comment is on commit {sha}, which is not HEAD now.");
            }
        }
    }

    /// The row what is done is done to: the selected comment's first row in
    /// the comments pane, else the middle pane's cursor.
    fn target_row(&self) -> usize {
        match self.focus {
            Focus::Notes => self.notes().get(self.note_sel).map_or(self.cursor, |n| n.0),
            _ => self.cursor,
        }
    }

    /// The comment what is done is done to, if the cursor is on one.
    pub fn picked(&self) -> Option<Note> {
        if self.focus == Focus::List || (self.focus == Focus::Notes && self.notes_head) {
            return None;
        }
        let change = self.subject_change()?;
        let id = self.rows.get(self.target_row())?.note.clone()?;
        self.db
            .note(&change, &id)
            .cloned()
            .or_else(|| match self.show {
                // Closed, as it was, shown so.
                Show::Closed => self
                    .closed()
                    .into_iter()
                    .map(|(_, n)| n)
                    .find(|n| n.id == id),
                _ => None,
            })
    }

    /// The turn of comment `c`'s thread the cursor is on, in the middle:
    /// where it is among all its turns, and what it is.
    fn turn_here(&self, c: &Note) -> Option<(usize, Turn)> {
        let row = self.rows.get(self.target_row())?;
        let i = row
            .turn
            .filter(|_| row.note.as_deref() == Some(c.id.as_str()))?;
        all_turns(&c.text).into_iter().nth(i).map(|t| (i, t))
    }

    /// Whether `n` is closed: shown as it was, only to reopen.
    fn is_closed(&self, n: &Note) -> bool {
        self.db.note(&n.change, &n.id).is_none()
    }

    /// That `spot` is drawn on line `y` of `area`, from `x`, `w` wide.
    fn spot(&self, area: Rect, (x, y, w): (usize, usize, usize), spot: Spot) {
        spot_in(&self.spots, area, (x, y, w, 1), spot);
    }

    /// What was drawn at `(x, y)` of the screen when it was last drawn: on
    /// top, the last drawn there.
    pub fn spot_at(&self, x: u16, y: u16) -> Option<Spot> {
        self.spots
            .borrow()
            .iter()
            .rev()
            .find(|(r, _)| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height)
            .map(|(_, s)| *s)
    }

    /// Whether the cursor is on `spot` already.
    fn on(&self, spot: Spot) -> bool {
        // On the banner, the cursor is in none of the panes.
        let panes = !self.on_banner;
        match spot {
            Spot::Patch(None) => panes && self.focus == Focus::List && self.on_stack,
            Spot::Patch(Some(i)) => {
                panes
                    && self.focus == Focus::List
                    && !self.on_stack
                    && self.sel == i
                    && self.file_on().is_none()
            }
            Spot::File(k) => panes && self.file_on() == Some(k),
            Spot::HeadRow => panes && self.focus == Focus::List && self.on_head(),
            Spot::Row(i) => panes && self.focus == Focus::Diff && self.cursor == i,
            // The half the cursor is not in.
            Spot::Beside(_) => false,
            Spot::NotesHead => panes && self.focus == Focus::Notes && self.notes_head,
            Spot::Note(i) => {
                panes && self.focus == Focus::Notes && !self.notes_head && self.note_sel == i
            }
            Spot::Pick(i) => {
                self.pick == i
                    && (self.screen != Screen::History || self.hist_focus == HistFocus::List)
            }
            Spot::HistRow(i) => self.hist_focus == HistFocus::Diff && self.hist_cursor == i,
            // Its own line: what it does is its lines'.
            Spot::Banner => false,
            Spot::BannerLine(i) => self.on_banner && self.banner_sel == i,
            Spot::ReviewLine(i) => self
                .reviewing
                .as_ref()
                .is_some_and(|r| r.sel == i && !r.in_main),
            Spot::Found(i) => self.searching.as_ref().is_some_and(|s| s.sel == i),
            Spot::WhyLine(i) => self.on_why_line(i),
            Spot::Setting(i, column) => self.on_setting(i, column),
            Spot::Stacked
            | Spot::Item(_)
            | Spot::Choice(..)
            | Spot::Box
            | Spot::Editor
            | Spot::SearchScope
            | Spot::AskLine(_)
            | Spot::AskButton(_)
            | Spot::AskOption(_)
            | Spot::ViewsLine(_)
            | Spot::ViewsButton(_)
            | Spot::ViewsOption(_)
            | Spot::ProtectedField
            | Spot::ProtectedButton(_)
            | Spot::BugField
            | Spot::BugButton(_) => false,
        }
    }

    /// A click at `(x, y)` of the screen, with the right button if `right`:
    /// in a menu, the item done (and outside it, Esc there: the menu
    /// closed, and the comment it asks about, if any, written on); writing
    /// a comment, the cursor put where the click is in its box, and outside
    /// the box, Esc there. Else what is there picked, as the arrows would,
    /// and if it was picked already, done as Enter does; or, a right click,
    /// its menu, as Space opens it. Keys as they are, whatever the settings
    /// map: Enter is Enter. A menu the click opens is drawn next to the cell
    /// clicked; the menu open before stays where it is, built again or not.
    pub fn click(&mut self, x: u16, y: u16, right: bool) -> Effect {
        // The mouse in use, until the next key (`wheel`).
        self.mouse = true;
        // A click is on the screen as it was last drawn; what it does once
        // it picked what is there (Space for a right click, Enter for a
        // second) is done on the screen as it would be drawn then, as a key
        // after it is (`caught_up`).
        self.undrawn = true;
        // The menu open before the click, under what `?` says too.
        let was = match &self.mode {
            Mode::Help { back, .. } => match &**back {
                Mode::Menu(m) => Some(m.title.clone()),
                _ => None,
            },
            Mode::Menu(m) => Some(m.title.clone()),
            _ => None,
        };
        let asking = match &self.mode {
            Mode::Help { back, .. } => matches!(**back, Mode::Ask(_)),
            mode => matches!(mode, Mode::Ask(_)),
        };
        let protecting = matches!(self.mode, Mode::Protected(_));
        let filing = matches!(self.mode, Mode::Bug(_));
        let e = self.click_on(x, y, right);
        // Another menu than that one: opened by the click, next to it.
        if let Mode::Menu(m) = &mut self.mode
            && was.as_ref() != Some(&m.title)
        {
            m.at = Some((x, y));
        }
        // The ask dialog the click opened, next to it too; and the dialog
        // asking before patches that should not change are changed.
        if let Mode::Ask(d) = &mut self.mode
            && !asking
        {
            d.at = Some((x, y));
        }
        if let Mode::Protected(d) = &mut self.mode
            && !protecting
        {
            d.at = Some((x, y));
        }
        // And the dialog that takes the number of the bug drafted, opened as
        // the review closed under the click.
        if let Mode::Bug(d) = &mut self.mode
            && !filing
        {
            d.at = Some((x, y));
        }
        e
    }

    /// What a click at `(x, y)` does, as `click` says, but for where a menu
    /// it opens is drawn.
    fn click_on(&mut self, x: u16, y: u16, right: bool) -> Effect {
        let spot = self.spot_at(x, y);
        // As a key is: what the wheel scrolled is brought back into sight.
        let press = |app: &mut App, code: KeyCode| {
            app.unwheel();
            app.pressed(KeyEvent::new(code, KeyModifiers::NONE))
        };
        // Where HEAD being moved may not go: below its last commit marked
        // `!`, which is why.
        let low = self.head_here().map_or(0, crate::head::Head::locked);
        let lock = self
            .head_here()
            .and_then(crate::head::Head::lock_said)
            .unwrap_or_default();
        match &mut self.mode {
            Mode::Menu(m) => {
                return match spot {
                    Some(Spot::Item(i)) => {
                        m.sel = i;
                        press(self, KeyCode::Enter)
                    }
                    // A choice picked, the item not done yet; ← → then
                    // pick in its dropdown.
                    Some(Spot::Choice(i, d, k)) => {
                        (m.sel, m.choice) = (i, d);
                        let picked = m
                            .items
                            .get_mut(i)
                            .filter(|i| i.enabled)
                            .and_then(|i| i.choices.get_mut(d))
                            .filter(|c| c.list.get(k).is_some_and(|ch| ch.enabled))
                            .map(|c| {
                                c.picked = k;
                                (c.of, c.pick())
                            });
                        if let Some((of, pick)) = picked {
                            self.picked_choice(of, pick);
                        }
                        Effect::None
                    }
                    Some(Spot::Box) => Effect::None,
                    // Out of the menu, on the comment it asks about as well:
                    // Esc, which closes the menu, or goes back to writing
                    // that comment.
                    _ => press(self, KeyCode::Esc),
                };
            }
            // The ask dialog: a click on a line opens the list of its
            // options, as Enter there does; on a button, presses it; out of
            // the box, Esc, which cancels. The list open, a click on one of
            // its options picks it, as Enter there does, and a click
            // anywhere else closes the list alone, as Esc there does.
            Mode::Ask(d) if d.list.is_some() => {
                return match spot {
                    Some(Spot::AskOption(k)) => {
                        d.list = Some(k);
                        press(self, KeyCode::Enter)
                    }
                    _ => press(self, KeyCode::Esc),
                };
            }
            Mode::Ask(d) => {
                return match spot {
                    Some(Spot::AskLine(k)) => {
                        d.line = k;
                        press(self, KeyCode::Enter)
                    }
                    Some(Spot::AskButton(b)) => {
                        (d.line, d.button) = (ask_dialog::BUTTONS_LINE, b);
                        press(self, KeyCode::Enter)
                    }
                    Some(Spot::Box) => Effect::None,
                    _ => press(self, KeyCode::Esc),
                };
            }
            // The dialog of the views of the interdiffs, as the ask dialog: a
            // click on a line opens the list of its values, as Enter there
            // does; on a button, presses it; out of the box, Esc, which puts
            // back what it opened on. The list open, a click on one of its
            // values sets it, as Enter there does, and a click anywhere else
            // closes the list alone, as Esc there does.
            Mode::Views(d) if d.list.is_some() => {
                return match spot {
                    Some(Spot::ViewsOption(k)) => {
                        d.list = Some(k);
                        press(self, KeyCode::Enter)
                    }
                    _ => press(self, KeyCode::Esc),
                };
            }
            Mode::Views(d) => {
                return match spot {
                    Some(Spot::ViewsLine(k)) => {
                        (d.line, d.list) = (k, None);
                        press(self, KeyCode::Enter)
                    }
                    Some(Spot::ViewsButton(b)) => {
                        (d.line, d.button) = (views_dialog::BUTTONS_LINE, b);
                        press(self, KeyCode::Enter)
                    }
                    Some(Spot::Box) => Effect::None,
                    _ => press(self, KeyCode::Esc),
                };
            }
            // The dialog asking before patches that should not change are
            // changed, as the ask dialog: a click in its field puts the
            // cursor there; on a button, presses it, Change them doing
            // nothing while the field does not say accept; out of the box,
            // Esc, which cancels.
            Mode::Protected(d) => {
                return match spot {
                    Some(Spot::ProtectedField) => {
                        d.line = protected_dialog::FIELD_LINE;
                        Effect::None
                    }
                    Some(Spot::ProtectedButton(b)) => {
                        (d.line, d.button) = (protected_dialog::BUTTONS_LINE, b);
                        press(self, KeyCode::Enter)
                    }
                    Some(Spot::Box) => Effect::None,
                    _ => press(self, KeyCode::Esc),
                };
            }
            // The dialog that takes the number of the bug drafted, as that
            // one: a click in its field puts the cursor there; on a button,
            // presses it, Put it in the title doing nothing while the field
            // holds no bug's number; out of the box, Esc, which cancels.
            Mode::Bug(d) => {
                return match spot {
                    Some(Spot::BugField) => {
                        d.line = bug_dialog::FIELD_LINE;
                        Effect::None
                    }
                    Some(Spot::BugButton(b)) => {
                        let d = (**d).clone();
                        self.bug_press(BugDialog {
                            line: bug_dialog::BUTTONS_LINE,
                            button: b,
                            ..d
                        })
                    }
                    Some(Spot::Box) => Effect::None,
                    _ => press(self, KeyCode::Esc),
                };
            }
            Mode::Help { back, .. } => {
                self.mode = (**back).clone();
                return Effect::None;
            }
            // A reference's preview: a click in it goes there, out of it
            // closes it.
            Mode::Preview(_) => {
                if matches!(spot, Some(Spot::Box)) {
                    return press(self, KeyCode::Enter);
                }
                self.mode = Mode::Normal;
                return Effect::None;
            }
            // Lines being named, or a line typed, in a box or in the bottom
            // bar (the search of the middle): a click out of it goes back.
            // But a test button of the Configure screen, pressed, the line
            // typed staying: the bell's rings at the level being typed.
            Mode::Prompt(_) if matches!(spot, Some(Spot::Setting(_, Some(Column::Test)))) => {
                if let Some(Spot::Setting(i, _)) = spot {
                    self.click_test(i);
                }
                return Effect::None;
            }
            Mode::Lines(_) | Mode::Prompt(_) | Mode::Find(_) => {
                if !matches!(spot, Some(Spot::Box)) {
                    return press(self, KeyCode::Esc);
                }
                return Effect::None;
            }
            // What the agent writes, read in place: folded.
            Mode::Stream { .. } => {
                self.mode = Mode::Normal;
                return Effect::None;
            }
            // A patch being moved goes where clicked, and is put down there
            // with a click on it.
            Mode::Moving { to, .. } => {
                if let Some(Spot::Patch(Some(at))) = spot {
                    if *to == at {
                        return press(self, KeyCode::Enter);
                    }
                    *to = at;
                }
                return Effect::None;
            }
            // HEAD being moved goes under the patch clicked (under the
            // header, at the base), and is put down there with a click on it,
            // or on its own row, where it is drawn; not below its last commit
            // marked `!`, which is said.
            Mode::MovingHead { to } => {
                match spot {
                    Some(Spot::Patch(at)) => {
                        let there = at.map_or(0, |at| at + 1);
                        if there < low {
                            self.status = lock;
                            return Effect::None;
                        }
                        if *to == there {
                            return press(self, KeyCode::Enter);
                        }
                        *to = there;
                    }
                    Some(Spot::HeadRow) => return press(self, KeyCode::Enter),
                    _ => {}
                }
                return Effect::None;
            }
            // A comment being written: a click in its box, with either
            // button, puts the cursor where the click is; a click out of the
            // box is Esc, and picks nothing of what is under it.
            Mode::Edit(e) => {
                if !matches!(spot, Some(Spot::Editor)) {
                    return press(self, KeyCode::Esc);
                }
                if let Some(b) = self.edit_box.get() {
                    let (dx, dy) = (x.saturating_sub(b.x), y.saturating_sub(b.y));
                    e.ed.click(dx.into(), dy.into(), b.width.into(), b.height.into());
                }
                return Effect::None;
            }
            Mode::Normal => {}
        }
        // On the review of a submit, a right click anywhere opens its menu,
        // as Esc does there; a click with the left button does nothing, as
        // the review's lines are no spot to pick.
        if right && self.on_submit() {
            self.menu_here();
            return Effect::None;
        }
        let Some(spot) = spot else {
            return Effect::None;
        };
        // The button `< stacked >`, pressed by either button: its menu, next
        // to the click; a test button of the Configure screen, pressed.
        if spot == Spot::Stacked {
            self.mode = Mode::Menu(self.stacked_menu());
            return Effect::None;
        }
        if let Spot::Setting(i, Some(Column::Test)) = spot {
            self.click_test(i);
            return Effect::None;
        }
        let was = self.on(spot);
        if !self.pick_spot(spot) {
            return Effect::None;
        }
        if right {
            return press(self, KeyCode::Char(' '));
        }
        if was {
            return press(self, KeyCode::Enter);
        }
        Effect::None
    }

    /// The mouse over `(x, y)` of the screen. Over a line the mouse only
    /// marks (`Spot::marked`: a side pane's, the patches' or the comments',
    /// and a list's): that line marked as under it, and not picked, the line
    /// picked staying so until a click. Elsewhere, what is there picked, as
    /// the arrows would, so that a click does on it what Enter does: in a
    /// menu, its item; a patch being moved goes there, and HEAD being moved
    /// under the patch. Not the search's scope, which a pick steps, nor
    /// while a comment is written, nor over what `?` says. The mouse is in
    /// use from then on, until the next key (`wheel`).
    pub fn hover(&mut self, x: u16, y: u16) {
        self.mouse = true;
        let spot = self.spot_at(x, y);
        self.hovered = spot.filter(|s| s.marked() && matches!(self.mode, Mode::Normal));
        self.hovered_on = self.screen;
        let Some(spot) = spot else { return };
        let low = self.head_here().map_or(0, crate::head::Head::locked);
        // The ask dialog's buttons that can be pressed: the mouse picks
        // those alone.
        let pressable = match &self.mode {
            Mode::Ask(d) => self.ask_buttons(d),
            _ => [true; 3],
        };
        match &mut self.mode {
            Mode::Menu(m) => {
                // Over a dropdown, ← → pick in it.
                match spot {
                    Spot::Choice(i, d, _) => (m.sel, m.choice) = (i, d),
                    Spot::Item(i) if m.sel != i => (m.sel, m.choice) = (i, 0),
                    _ => {}
                }
            }
            // The list of a line's options open: over an option, the list's
            // cursor goes there, and nothing else moves.
            Mode::Ask(d) if d.list.is_some() => {
                if let Spot::AskOption(k) = spot {
                    d.list = Some(k);
                }
            }
            Mode::Ask(d) => match spot {
                Spot::AskLine(k) => d.line = k,
                Spot::AskButton(b) if pressable[b.at()] => {
                    (d.line, d.button) = (ask_dialog::BUTTONS_LINE, b);
                }
                _ => {}
            },
            // The dialog of the views of the interdiffs, as the ask dialog:
            // over a value of the list open, its cursor there; else over a
            // line or a button, the cursor there.
            Mode::Views(d) if d.list.is_some() => {
                if let Spot::ViewsOption(k) = spot {
                    d.list = Some(k);
                }
            }
            Mode::Views(d) => match spot {
                Spot::ViewsLine(k) => d.line = k,
                Spot::ViewsButton(b) => (d.line, d.button) = (views_dialog::BUTTONS_LINE, b),
                _ => {}
            },
            // The dialog asking before patches that should not change are
            // changed, as the ask dialog: over its field, the cursor there;
            // over a button that can be pressed, there, Change them only once
            // the field says accept.
            Mode::Protected(d) => match spot {
                Spot::ProtectedField => d.line = protected_dialog::FIELD_LINE,
                Spot::ProtectedButton(b) if b != protected_dialog::CHANGE || d.ready() => {
                    (d.line, d.button) = (protected_dialog::BUTTONS_LINE, b);
                }
                _ => {}
            },
            // The dialog that takes the number of the bug drafted, as that
            // one: over its field, the cursor there; over a button that can
            // be pressed, there.
            Mode::Bug(d) => match spot {
                Spot::BugField => d.line = bug_dialog::FIELD_LINE,
                Spot::BugButton(b) if d.pressable(b) => {
                    (d.line, d.button) = (bug_dialog::BUTTONS_LINE, b)
                }
                _ => {}
            },
            Mode::Moving { to, .. } => {
                if let Spot::Patch(Some(at)) = spot {
                    *to = at;
                }
            }
            Mode::MovingHead { to } => {
                if let Spot::Patch(at) = spot {
                    *to = at.map_or(0, |at| at + 1).max(low);
                }
            }
            // Not onto the banner, nor off it: it opens and closes under a
            // key or a click, not under the mouse going by, which would move
            // what is under the mouse. Nor the search's scope, which a pick
            // steps, as → does: a click steps it, the mouse going by does not.
            Mode::Normal
                if !spot.marked()
                    && spot != Spot::SearchScope
                    && matches!(spot, Spot::Banner | Spot::BannerLine(_)) == self.on_banner =>
            {
                self.pick_spot(spot);
            }
            _ => {}
        }
    }

    /// The mouse gone from the screen: no line marked as under it.
    pub fn unhover(&mut self) {
        self.hovered = None;
    }

    /// The line the mouse is over and only marks (`hovered`), underlined
    /// where it was drawn, each cell of it: once the panes are drawn, under
    /// what is drawn over them.
    fn underline_hovered(&self, buf: &mut Buffer) {
        let Some(spot) = self.hovered else { return };
        let area = buf.area;
        for (r, _) in self.spots.borrow().iter().filter(|(_, s)| *s == spot) {
            for (x, y) in
                (r.top()..r.bottom()).flat_map(|y| (r.left()..r.right()).map(move |x| (x, y)))
            {
                if area.contains(ratatui::layout::Position::new(x, y)) {
                    buf[(x, y)].modifier.insert(Modifier::UNDERLINED);
                }
            }
        }
    }

    /// `spot` picked, as the arrows would: whether it is one to pick.
    fn pick_spot(&mut self, spot: Spot) -> bool {
        if !matches!(
            spot,
            Spot::Item(_)
                | Spot::Choice(..)
                | Spot::Box
                | Spot::Editor
                | Spot::AskLine(_)
                | Spot::AskButton(_)
                | Spot::AskOption(_)
                | Spot::ViewsLine(_)
                | Spot::ViewsButton(_)
                | Spot::ViewsOption(_)
                | Spot::ProtectedField
                | Spot::ProtectedButton(_)
                | Spot::BugField
                | Spot::BugButton(_)
        ) {
            let banner = matches!(spot, Spot::Banner | Spot::BannerLine(_));
            if banner && !self.on_banner {
                self.open_banner(0);
            }
            self.on_banner = banner;
        }
        match spot {
            Spot::Banner => {}
            Spot::BannerLine(i) => self.banner_sel = i,
            Spot::ReviewLine(i) => {
                if let Some(r) = &mut self.reviewing {
                    r.sel = i;
                    r.in_main = false;
                }
            }
            Spot::Found(i) => {
                if let Some(s) = &mut self.searching {
                    s.sel = i;
                }
            }
            Spot::SearchScope => self.step_scope(),
            Spot::WhyLine(i) => self.pick_why_line(i),
            Spot::Patch(None) => {
                self.half_beside(Focus::List);
                self.focus = Focus::List;
                self.on_stack = true;
            }
            // As the arrows would: a file clicked shows in the middle, and
            // its patch, clicked from it, from the patch's start.
            Spot::Patch(Some(i)) => {
                self.half_beside(Focus::List);
                self.list_to(i, None);
                self.focus = Focus::List;
            }
            Spot::File(k) => {
                self.half_beside(Focus::List);
                self.list_to(self.sel, Some(k));
                self.focus = Focus::List;
            }
            Spot::HeadRow => {
                self.half_beside(Focus::List);
                self.focus = Focus::List;
                self.pick_head_row();
            }
            Spot::Row(i) => {
                self.focus = Focus::Diff;
                self.cursor = i;
            }
            // Into the other half of the middle split in two, its cursor
            // there.
            Spot::Beside(i) => {
                if self.halves.is_none() {
                    return false;
                }
                self.cross_halves();
                self.focus = Focus::Diff;
                self.cursor = i;
            }
            Spot::NotesHead => {
                self.half_beside(Focus::Notes);
                self.focus = Focus::Notes;
                self.notes_head = true;
            }
            Spot::Note(i) => {
                self.half_beside(Focus::Notes);
                self.focus = Focus::Notes;
                self.notes_head = false;
                self.note_sel = i;
            }
            Spot::Pick(i) => {
                if self.screen == Screen::History {
                    if self.pick != i {
                        self.hist_another();
                    }
                    self.hist_focus = HistFocus::List;
                    self.hist_rev = self.history().get(i).map(|e| e.rev);
                }
                self.pick = i;
            }
            Spot::HistRow(i) => {
                self.hist_focus = HistFocus::Diff;
                self.hist_cursor = i;
            }
            Spot::Setting(i, column) => self.pick_setting(i, column),
            Spot::Stacked
            | Spot::Item(_)
            | Spot::Choice(..)
            | Spot::Box
            | Spot::Editor
            | Spot::AskLine(_)
            | Spot::AskButton(_)
            | Spot::AskOption(_)
            | Spot::ViewsLine(_)
            | Spot::ViewsButton(_)
            | Spot::ViewsOption(_)
            | Spot::ProtectedField
            | Spot::ProtectedButton(_)
            | Spot::BugField
            | Spot::BugButton(_) => return false,
        }
        true
    }

    /// What `action` does, said for where the cursor is: on a file's name
    /// (in the review, of a patch looked at closer), a comment is on the
    /// file as a whole; on a file the patches list, the patch is read there.
    fn about_here(&self, action: &Action) -> String {
        let on_file = match self.screen {
            Screen::Review => self
                .review_row()
                .is_some_and(|(_, _, r)| r.kind == Kind::File),
            _ => {
                self.focus == Focus::Diff
                    && self
                        .rows
                        .get(self.cursor)
                        .is_some_and(|r| r.kind == Kind::File)
            }
        };
        // HEAD's interdiff's header, or one of its lines.
        let commit = (self.screen == Screen::Main && self.focus == Focus::Diff)
            .then(|| {
                crate::diff::commit_of(self.rows.get(self.cursor)?.key.as_deref()?)
                    .map(|(_, line)| line.is_some())
            })
            .flatten();
        match action {
            Action::CommentLine if commit == Some(false) => "create a comment on HEAD's commit as a whole: it stays on that commit, by its hash, whatever HEAD does since".into(),
            Action::CommentLine if commit == Some(true) => "create a comment on this line of HEAD's interdiff: it stays on HEAD's commit as it is now, by its hash, and on this line".into(),
            Action::CommentLine if on_file => "create a comment on this file, as a whole".into(),
            Action::Open if self.file_on().is_some() => "read this file".into(),
            // An operation of a change, in its review: on its own.
            Action::MarkPart(true) if self.screen == Screen::Review && self.review_op().is_some_and(|(_, m)| m) => {
                "mark this operation accepted: the stack takes it when the review closes, unless an operation it needs is rejected".into()
            }
            Action::MarkPart(false) if self.screen == Screen::Review && self.review_op().is_some_and(|(_, m)| m) => {
                "mark this operation rejected: the stack does without it when the review closes, unless an operation that is accepted or to review needs it".into()
            }
            // Moving nothing: why, and what you can do, in a view of its own.
            Action::MoveHead(_) if self.head_moves_here().is_some_and(|m| m.case.is_err()) => {
                "see why Move HEAD does not move HEAD of your checkout from where HEAD is, and what you can do in your checkout so that Move HEAD can move HEAD: a view of its own, only to read, with a line for each thing that keeps Move HEAD from moving HEAD, its diff, and stacked's comment saying what to do; Esc there comes back here".into()
            }
            // A lint job's: the linter stopped, or the job dropped.
            Action::AskStop(run) | Action::Stop(run) if self.lint_stop_said(run).is_some() => match self.db.run(run).and_then(crate::lint::step_of) {
                Some(crate::lint::Step::Running) => {
                    "stop the linter: the lint job lands at once, as stopped; nothing changes in the stack, and the fixes it made so far are thrown away".into()
                }
                _ => "drop the waiting lint job: nothing is linted, and nothing changes in the stack".into(),
            },
            // A workspace that cannot be kept: why.
            Action::KeepWorkspace(run) => match ask::keepable(&self.db, run) {
                Ok(w) => format!("{}. It is {w}", about(action)),
                Err(why) => format!("{}. It cannot be kept now: {why}", about(action)),
            },
            Action::UnlockWorkspace(run) | Action::ShowKept(run) if self.db.git_worktree_locked_cache_of(run).is_some() => {
                format!("{}. It is {}", about(action), self.db.git_worktree_locked_cache_of(run).unwrap_or_default())
            }
            // A lint job's stream: the linter's, not the agent's.
            Action::Transcript(run) if self.db.run(run).is_some_and(crate::held::linted) => "read what the linter writes, all of which its run keeps".into(),
            // A comment's ask waiting its turn: of its kind; a round sent
            // back, not going back with the work.
            Action::AskUnsend(change, id) | Action::Unsend(change, id) => match self.db.note(change, id).and_then(|n| n.queued.as_ref()) {
                Some(q) if q.follow => format!(
                    "take the {} on this comment back from the agent's queue: the follow-up you asked from the review does not ask about it, and the comment stays open",
                    banner::ask_said(q)
                ),
                Some(q) if q.on.is_some() => format!(
                    "take the {} on this comment back from the agent's queue: the comment does not go back to the agent with the work you sent back, and stays open",
                    banner::ask_said(q)
                ),
                Some(q) => format!("take the {} on this comment back from the agent's queue: the ask is not sent, and the comment stays open", banner::ask_said(q)),
                None => about(action),
            },
            // Reconcile with HEAD: what it takes now.
            Action::Reconcile => self.reconcile_about(),
            // A view this middle is too narrow for: the room it takes.
            Action::View(l) => match self.room_for(*l) {
                Ok(Some(_)) => format!(
                    "{}. The middle is too narrow for this view: picked, the view makes the comments compact, or hides them or the patches, as little as gives the middle {} columns",
                    about(action),
                    self.cfg.view.split_width
                ),
                Ok(None) => about(action),
                Err(()) => format!(
                    "{}. The screen is too narrow for this view: the middle needs {} columns, even with the patches and the comments hidden",
                    about(action),
                    self.cfg.view.split_width
                ),
            },
            _ => about(action),
        }
    }

    /// A comment written on the line of key `key` of `change`, in `file`,
    /// reading `preview`, in pane `pane`: yours on the line already, what you
    /// said last written again, or added to, if the last word is yours;
    /// else a reply.
    fn comment_on(
        &mut self,
        (change, key, file, preview): (String, String, String, String),
        pane: Focus,
    ) {
        match self
            .db
            .note(&change, &key)
            .map(|n| last_mine(&n.text).is_some())
        {
            Some(true) => self.edit_mine(change, key, pane),
            Some(false) => self.write(Target::Reply { change, id: key }, pane, ""),
            None => self.write(
                Target::Line {
                    change,
                    key,
                    file,
                    preview,
                },
                pane,
                "",
            ),
        }
    }

    /// The line the middle pane's cursor is on, if a comment can go on it:
    /// (change, key, file, preview).
    fn commentable(&self) -> Option<(String, String, String, String)> {
        if self.on_stack || self.focus != Focus::Diff {
            return None;
        }
        let row = self.rows.get(self.cursor)?;
        if row.note.is_some() || !row.kind.commentable() {
            return None;
        }
        let change = self.subject_change()?;
        Some((
            change,
            row.key.clone()?,
            row.path.clone().unwrap_or_default(),
            row.preview.clone().unwrap_or_default(),
        ))
    }

    /// Reads what someone appended to the database, if anything, and what
    /// the work away from the screen came to; and starts what is due away
    /// from it: where HEAD is looked at, and what the Phabricator lines of
    /// the stack's patches need of what is stored, nothing read of
    /// Phabricator.
    pub fn refresh(&mut self) {
        self.undrawn = true;
        self.poll_search();
        let polled = self.poll();
        let len = Db::file_len(&self.path);
        if len != self.db.bytes_read() || polled {
            self.reload_unless_busy();
        }
        self.check_head();
        self.check_kept();
        #[cfg(feature = "moz-phab")]
        self.check_line();
    }

    /// The workspaces kept for you that git no longer reports kept,
    /// unlocked or removed by hand: mended away from the screen
    /// (`ask::mend_kept`), each said once in the status line. Looked at
    /// every two seconds or so while one is kept, git asked then on another
    /// thread; here, a look at the cache in memory alone, and none at git.
    fn check_kept(&mut self) {
        if self.bg.mending
            || self.read_only().is_some()
            || self.db.git_worktree_locked_cache().is_empty()
        {
            return;
        }
        if self
            .bg
            .mended
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.bg.mending = true;
        let path = self.path.clone();
        self.spawn(move || Done::Mended(ask::mend_kept(&path, None).map_err(|e| e.0)));
    }

    /// Reads what was appended: what an edit just wrote, or another
    /// process.
    fn reload(&mut self) {
        self.reload_with(true);
    }

    /// As `reload`, but not while another process holds the database's
    /// lock: a landing holds it while it files what the agent did (the
    /// stack checked to apply, git asked of its worktree), seconds on a big
    /// repository, and the screen would wait on it, keys and all. What it
    /// writes is read at the next look, the file then still longer than
    /// what was read. For the looks of `refresh`; after an edit of its own,
    /// the screen waits (`reload`), to show what it wrote.
    fn reload_unless_busy(&mut self) {
        self.reload_with(false);
    }

    /// `reload`, waiting for the database's lock or not (`wait`).
    fn reload_with(&mut self, wait: bool) {
        // The line of the review the cursor is on, should what lands move
        // that line.
        let reviewed = self.review_line_key();
        let read = match wait {
            true => self.db.catch_up().map(Some),
            false => self.db.catch_up_unless_busy(),
        };
        if let Err(e) = read {
            self.status = e.0;
        }
        // The dialog that kills from an ask's claude, read again: its
        // processes as they are now, closed once claude is gone.
        if let Some(run) = self.killing() {
            let on = match &self.mode {
                Mode::Menu(m) => m.chosen().and_then(|i| match i.action {
                    Action::Kill(_, pid, _) => Some(pid),
                    _ => None,
                }),
                _ => None,
            };
            self.kill_again(&run, on);
        }
        self.review_line_back(reviewed);
        self.fold_done();
        self.prune_waiting();
        // What landed says so, but what waits for review: the banner says
        // that, not to interrupt; and what is being stopped, said once it
        // is.
        let was = std::mem::take(&mut self.going);
        for id in &was {
            if let Some(r) = self.db.run(id)
                && r.state != RunState::Started
                && r.held.is_none()
                && r.what != crate::db::TRY_PUSH
                && !self.bg.stopping.contains(id)
            {
                // A lint job that landed nothing: quietly said; stopped, or
                // dropped, as it was. A reconcile with HEAD, or a pull from
                // Phabricator that brought nothing, failed or was cut short:
                // as it says, the agent having no part in it.
                let stopped =
                    r.summary == crate::lint::STOPPED || r.summary == crate::lint::DROPPED;
                self.status = match (crate::held::linted(r), r.state) {
                    _ if crate::reconcile::is(r) || crate::held::pulled(r) => r.summary.clone(),
                    (true, RunState::Failed) if !stopped => format!(
                        "the linter could not lint the stack {}: {}",
                        r.stack, r.summary
                    ),
                    (true, _) => format!("{}: {}", r.request, r.summary),
                    (false, state) => {
                        let at = crate::thread::asked_at(&ask::at_of(r));
                        format!(
                            "the agent's {}{at} {}: {}",
                            r.what,
                            format!("{state:?}").to_lowercase(),
                            r.summary
                        )
                    }
                };
            }
        }
        #[cfg(feature = "try-push")]
        self.try_push_news(&was);
        // Of every stack, a notice for the pages of `stacked web`, if it
        // keeps them.
        self.notice_landed(&was);
        self.going = going(&self.db);
        self.clamp();
        self.judge();
    }

    /// What the try pushes came to since the screen last looked, `was` the
    /// runs under way then, said in the status line: mach waiting for your
    /// login, with its page and code; pushed; or not made, and why. As the
    /// screen first looks, only a login waiting is said.
    #[cfg(feature = "try-push")]
    fn try_push_news(&mut self, was: &[String]) {
        for id in was {
            if let Some(r) = self.db.run(id)
                && r.what == crate::db::TRY_PUSH
                && r.state == RunState::Failed
                && !self.bg.stopping.contains(id)
            {
                self.status = format!("the try push was not made: {}", r.summary);
            }
        }
        let first = self.bg.pushes.is_none();
        let mut seen = self.bg.pushes.take().unwrap_or_default();
        for r in self.db.live_runs() {
            let Some(p) = r.push.as_ref().filter(|_| r.state == RunState::Started) else {
                continue;
            };
            let (key, said) = match (&p.link, &p.login) {
                (Some(link), _) => (
                    format!("pushed {link}"),
                    (!first).then(|| "the try push is made: its link is a reply on the comment that asked for it".to_string()),
                ),
                (None, Some(l)) => (
                    format!("login {}", l.code),
                    Some(format!(
                        "mach waits for you to log in to push to try: open {} and enter the code {} (the comment's menu has Open the login page)",
                        l.url, l.code
                    )),
                ),
                _ => continue,
            };
            if seen.get(&r.id) != Some(&key) {
                if let Some(said) = said {
                    self.status = said;
                }
                seen.insert(r.id.clone(), key);
            }
        }
        self.bg.pushes = Some(seen);
    }

    fn clamp(&mut self) {
        let n = self.patch_count();
        self.sel = self.sel.min(n.saturating_sub(1));
        if n == 0 {
            self.on_stack = true;
            if !self.list.shown() {
                self.list = PatchesPane::Expanded;
            }
            if self.focus == Focus::List {
                self.on_stack = true;
            }
        }
        // On the main screen only, where the comments pane is: on another
        // (the search, a review, the runs) the focus stays where it was
        // left, for the way back to find it there, whatever is read
        // meanwhile.
        if self.screen == Screen::Main && self.focus == Focus::Notes && !self.notes_shown() {
            self.focus = Focus::Diff;
        }
    }

    /// Runs an edit under the database's lock, then reads what it appended.
    /// It takes the patches that should not change that accept was typed
    /// for (`confirmed`), for its one operation. A write of a stack it makes
    /// refused, as it would change others: the dialog asks about them, and
    /// makes what is being done again once accept is typed (`again`);
    /// with nothing to make again, the bottom line says why it was refused.
    /// Nothing is written either way.
    fn edit<T>(&mut self, f: impl FnOnce(&mut Db) -> Result<T>) -> Option<T> {
        let confirmed = std::mem::take(&mut self.confirmed);
        let out = Db::edit_confirmed(&self.path, &confirmed, f);
        self.reload();
        match out {
            Ok(v) => Some(v),
            Err(crate::db::Failed::Protected(r)) => {
                match self.again.clone() {
                    Some(again) => self.ask_protected(*r, again, false, confirmed),
                    None => self.status = r.said(),
                }
                None
            }
            Err(crate::db::Failed::Error(e)) => {
                self.status = e.0;
                None
            }
        }
    }

    /// How many agents are at work: the asks running, not a try push's
    /// process, which runs mach, nor a lint job's.
    fn running(&self) -> usize {
        self.db
            .live_runs()
            .iter()
            .filter(|r| ask::running(r) && r.what != crate::db::TRY_PUSH && !crate::held::linted(r))
            .count()
    }

    fn ready(&self) -> usize {
        self.db
            .stack_notes(&self.stack)
            .iter()
            .filter(|n| n.queued.as_ref().is_some_and(|q| !q.batched()))
            .count()
    }

    /// How many of the stack's comments are batched.
    fn batched_count(&self) -> usize {
        self.db
            .stack_notes(&self.stack)
            .iter()
            .filter(|n| n.queued.as_ref().is_some_and(|q| q.batched()))
            .count()
    }

    // -- keys ------------------------------------------------------------- //

    /// What the wheel scrolled brings what it picked back into sight: done
    /// by a key, and by a click that acts as one.
    fn unwheel(&mut self) {
        self.wheeled.clear();
        if let Mode::Menu(m) = &mut self.mode {
            m.wheeled = false;
        }
    }

    /// Handles a key; what the loop must do for it.
    pub fn key(&mut self, k: KeyEvent) -> Effect {
        if k.kind == KeyEventKind::Release {
            return Effect::None;
        }
        // A key, typed into a comment too: the mouse is no longer in use,
        // and what the wheel scrolled brings what it picked back into sight.
        // HEAD dragged is dragged no more: Esc leaves it where it was, and
        // the button let go after a key drops nothing.
        self.mouse = false;
        self.unwheel();
        self.held = None;
        // The keys as the settings map them, but in the comment editor,
        // which reads what is typed. A key that does nothing still closes
        // what `?` said.
        // The search reads what is typed too.
        let k = if self.typing() {
            k
        } else {
            match self.cfg.keys.translate(&k) {
                Some(t) => t,
                // In a menu, Tab and shift-Tab, which the settings give
                // nothing on the screens: from one dropdown of an item to
                // the next.
                None if matches!(self.mode, Mode::Menu(_))
                    && matches!(k.code, KeyCode::Tab | KeyCode::BackTab) =>
                {
                    k
                }
                None => {
                    if let Mode::Help { back, .. } = &self.mode {
                        self.mode = (**back).clone();
                    }
                    return Effect::None;
                }
            }
        };
        self.pressed(k)
    }

    /// Whether the keys are typed as text, as they are: in the comment
    /// editor, the lines named to attach, a line typed for a prompt, the
    /// search of the middle, the search's own screen, the dialog where
    /// accept is typed before patches that should not change are changed,
    /// and the one where the number of the bug drafted is typed.
    fn typing(&self) -> bool {
        matches!(
            self.mode,
            Mode::Edit(_)
                | Mode::Lines(_)
                | Mode::Prompt(_)
                | Mode::Find(_)
                | Mode::Protected(_)
                | Mode::Bug(_)
        ) || (self.screen == Screen::Search && matches!(self.mode, Mode::Normal))
    }

    /// The screen drawn again away from the terminal, at the size it was
    /// last drawn, if anything was done since: so that a key does what it
    /// does on the screen as the keys and what came before it left it, as
    /// the terminal draws it after each key, though keys come together from
    /// the browser and from StackED, which draw once all are done. What the
    /// middle shows is built as it is drawn: Home, then Space before
    /// anything was drawn, opened the stack's menu from the patch's rows.
    /// Not while the keys are typed as text, which nothing drawn changes:
    /// a paste, many keys, is drawn once.
    fn caught_up(&mut self) {
        if self.undrawn
            && !self.typing()
            && let Some(area) = self.drawn
        {
            self.draw(&mut Buffer::empty(area));
        }
    }

    /// Key `k`, as the settings map it: done.
    fn pressed(&mut self, k: KeyEvent) -> Effect {
        // ctrl-c is the terminal's, as in every program: out.
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return Effect::Quit;
        }
        self.caught_up();
        self.undrawn = true;
        // The search reads every key: ? and space are typed.
        if self.screen == Screen::Search && matches!(self.mode, Mode::Normal) {
            self.status.clear();
            return self.search_key(k);
        }
        // What can be done here, said: the next key goes back, and does
        // what it does there.
        if let Mode::Help { back, .. } = &self.mode {
            self.mode = (**back).clone();
            if matches!(k.code, KeyCode::Esc | KeyCode::Char('?')) {
                return Effect::None;
            }
        } else if k.code == KeyCode::Char('?')
            && !matches!(
                self.mode,
                Mode::Edit(_)
                    | Mode::Lines(_)
                    | Mode::Prompt(_)
                    | Mode::Find(_)
                    | Mode::Protected(_)
                    | Mode::Bug(_)
            )
            && (self.helps() || self.mode != Mode::Normal)
        {
            self.mode = Mode::Help {
                lines: self.help(),
                back: Box::new(self.mode.clone()),
                top: 0,
            };
            return Effect::None;
        }
        self.status.clear();
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal | Mode::Help { .. } => {}
            Mode::Menu(m) => return self.menu_key(m, k),
            Mode::Ask(d) => return self.ask_key(*d, k),
            Mode::Views(d) => return self.views_key(*d, k),
            Mode::Protected(d) => return self.protected_key(*d, k),
            Mode::Bug(d) => return self.bug_key(*d, k),
            Mode::Preview(p) => return self.preview_key(*p, k),
            Mode::Edit(e) => return self.edit_key(*e, k),
            Mode::Lines(l) => return self.lines_key(*l, k),
            Mode::Prompt(p) => return self.prompt_key(*p, k),
            Mode::Find(f) => return self.find_key(*f, k),
            Mode::Moving { from, to } => {
                self.moving_key(from, to, k);
                return Effect::None;
            }
            Mode::MovingHead { to } => {
                self.head_key(to, k);
                return Effect::None;
            }
            Mode::Stream { change, id, up } => {
                self.stream_key(change, id, up, k);
                return Effect::None;
            }
        }
        // What the menu closes, drops, stops or rejects where the cursor is,
        // as the menu's own item does it; reading, the mark taken back.
        if k.code == KeyCode::Delete {
            return self.delete();
        }
        // On a line of a commit message, the link of the line opened in your
        // browser, as its item in the menu opens it; of several, the menu of
        // them.
        if k.code == crate::keys::Key::OpenLink.event().code {
            return self.open_here();
        }
        // self-review's two keys: 1 for another view of the code, here the
        // menu of them, 2 to read rather than comment, or comment rather
        // than read; and 3, each file whole rather than its hunks, or its
        // hunks again. In the middle split in two, each acts on the half
        // the cursor is in, as `/` does.
        if self.screen == Screen::Main {
            match k.code {
                // HEAD's interdiff: 1 and 3 as on the screens of interdiffs,
                // below.
                KeyCode::Char('1' | '3') if self.head_shown().is_some() => {}
                // As self-review's `/`: the search of the middle.
                KeyCode::Char('/') => {
                    self.open_find();
                    return Effect::None;
                }
                KeyCode::Char('1') => {
                    self.mode = Mode::Menu(self.views_menu());
                    return Effect::None;
                }
                KeyCode::Char('2') => {
                    self.toggle_reading();
                    return Effect::None;
                }
                KeyCode::Char('3') => {
                    self.toggle_whole();
                    return Effect::None;
                }
                KeyCode::Char('0') => {
                    self.anchor_key();
                    return Effect::None;
                }
                // On the Phabricator line: what differs from Phabricator, on
                // a screen of its own; nothing else, reading or not.
                #[cfg(feature = "moz-phab")]
                KeyCode::Char(' ') if self.on_line() => {
                    self.line_space();
                    return Effect::None;
                }
                KeyCode::Char(' ') if self.reading_here() => return self.perform(Action::MarkRead),
                _ => {}
            }
        }
        // 1 on the screens of interdiffs, as in the middle: the dialog of
        // their views.
        if k.code == KeyCode::Char('1') && self.inter_screen() {
            self.open_views();
            return Effect::None;
        }
        // 3 there, drawing the change as a patch of its own, as in the
        // middle: each of its files whole, or as its hunks again.
        if k.code == KeyCode::Char('3') && self.change_drawn() {
            self.toggle_change_whole();
            return Effect::None;
        }
        // Reading, on a patch the review looks at closer: Space marks read,
        // as in the middle.
        if k.code == KeyCode::Char(' ') && self.review_reading_here() {
            return self.perform(Action::MarkRead);
        }
        // Space opens the menu, but on the review of a submit, where Esc
        // does and Space does nothing (`submit_key`).
        if k.code == KeyCode::Char(' ') && !self.on_submit() {
            self.menu_here();
            return Effect::None;
        }
        match self.screen {
            Screen::Main => self.main_key(k),
            Screen::Review => self.review_key(k),
            #[cfg(feature = "moz-phab")]
            Screen::Submit => self.submit_key(k),
            Screen::History => {
                self.history_key(k);
                Effect::None
            }
            Screen::Transcript => {
                self.transcript_key(k);
                Effect::None
            }
            Screen::Text => {
                self.text_key(k);
                Effect::None
            }
            Screen::HeadWhy => self.head_why_key(k),
            Screen::Configure => self.configure_key(k),
            _ => {
                self.list_key(k);
                Effect::None
            }
        }
    }

    fn page(&self) -> usize {
        self.body_h.saturating_sub(1).max(1)
    }

    fn main_key(&mut self, k: KeyEvent) -> Effect {
        // On the banner, open: its keys, whatever pane the cursor was in.
        if self.on_banner {
            return self.banner_key(k);
        }
        if self.focus == Focus::Diff
            && self.compact_drawn()
            && let Some(e) = self.compact_key(k)
        {
            return e;
        }
        let n = self.patch_count();
        let last = n.saturating_sub(1);
        match (self.focus, k.code) {
            (_, KeyCode::Enter) => {
                return match self.enter() {
                    Some(action) => self.perform(action),
                    None => {
                        self.menu_here();
                        Effect::None
                    }
                };
            }
            // Esc goes to the banner first, from any pane, when there is one:
            // the agent's work, open; Esc there comes back here. Without one,
            // it goes back up: from the comments to the middle, from there to
            // the patches, from a file to its patch, from a patch to the
            // stack's header.
            (_, KeyCode::Esc) if !self.banner_lines().is_empty() => self.open_banner(0),
            (Focus::List, KeyCode::Esc) if self.file_on().is_some() => self.list_to(self.sel, None),
            (Focus::List, KeyCode::Esc) if !self.on_stack => self.on_stack = true,
            // Up from the stack's header, the banner's last line, just above.
            (Focus::List, KeyCode::Up) if self.on_stack && !self.banner_lines().is_empty() => {
                let last = self.banner_lines().len() - 1;
                self.open_banner(last);
            }
            (Focus::List, KeyCode::Down) => self.list_step(1),
            (Focus::List, KeyCode::Up) => self.list_step(-1),
            (Focus::List, KeyCode::PageDown) => self.list_step(self.page() as isize),
            (Focus::List, KeyCode::PageUp) => self.list_step(-(self.page() as isize)),
            (Focus::List, KeyCode::Home) => {
                self.on_stack = true;
                self.file_sel = None;
            }
            (Focus::List, KeyCode::End) if n > 0 => self.list_to(last, None),
            (Focus::List, KeyCode::Right) if self.current().is_some() => self.go_to_middle(),
            // Further left than the patches: they list the files of the
            // patch picked, then make way for the middle, hidden.
            (Focus::List, KeyCode::Left) if self.current().is_some() => {
                self.list = self.list.next();
                if !self.list.shown() {
                    self.focus = Focus::Diff;
                }
            }
            // The middle split in two: from one half into the other, as from
            // pane to pane, each half's cursor where it was.
            (Focus::Diff, KeyCode::Left | KeyCode::Esc)
                if self.halves_drawn() && self.in_right() =>
            {
                self.cross_halves()
            }
            (Focus::Diff, KeyCode::Right) if self.halves_drawn() && !self.in_right() => {
                self.cross_halves()
            }
            // To the patches; hidden, they are shown again, expanded. Listing
            // files, on the one the middle's cursor is in.
            (Focus::Diff, KeyCode::Left | KeyCode::Esc) => {
                if !self.list.shown() {
                    self.list = self.list.next();
                }
                self.file_sel = self
                    .file_at_cursor()
                    .zip(self.patch_id())
                    .map(|(k, id)| (id, k));
                self.focus = Focus::List;
            }
            // Into the comments pane, whatever the patch has: listing
            // nothing, its header says why, and its menu has the filter. Put
            // away by hand, it comes back, expanded.
            (Focus::Diff, KeyCode::Right) if self.subject_change().is_some() => {
                if !self.comments.shown() {
                    self.comments = self.comments.next();
                }
                // The comment the cursor is in, else the next one down.
                let at = self.note_at_cursor().unwrap_or_else(|| {
                    let notes = self.notes();
                    notes
                        .iter()
                        .position(|(row, _)| *row >= self.cursor)
                        .unwrap_or(notes.len().saturating_sub(1))
                });
                self.focus = Focus::Notes;
                self.notes_head = self.notes().is_empty();
                self.note_sel = at;
            }
            (Focus::Diff, code) => {
                let last = self.rows.len().saturating_sub(1);
                let was = self.cursor;
                self.cursor = match code {
                    KeyCode::Down => (self.cursor + 1).min(last),
                    KeyCode::Up => self.cursor.saturating_sub(1),
                    KeyCode::PageDown => (self.cursor + self.page()).min(last),
                    KeyCode::PageUp => self.cursor.saturating_sub(self.page()),
                    KeyCode::Home => 0,
                    KeyCode::End => last,
                    _ => self.cursor,
                };
                if self.cursor != was {
                    self.anchor_moved(was);
                }
            }
            (Focus::Notes, KeyCode::Left | KeyCode::Esc) => self.focus = Focus::Diff,
            // Further right than the comments: they say less, a line each,
            // then make way for the middle, which is where it was.
            (Focus::Notes, KeyCode::Right) => {
                self.comments = self.comments.next();
                if !self.comments.shown() {
                    self.focus = Focus::Diff;
                }
            }
            (Focus::Notes, KeyCode::Up) if self.note_sel == 0 => self.notes_head = true,
            (Focus::Notes, KeyCode::Down) if self.notes_head => {
                if !self.notes().is_empty() {
                    self.notes_head = false;
                    self.note_sel = 0;
                }
            }
            (Focus::Notes, KeyCode::Home) => self.notes_head = true,
            (Focus::Notes, code) => {
                let last = self.notes().len().saturating_sub(1);
                self.note_sel = match code {
                    KeyCode::Down => (self.note_sel + 1).min(last),
                    KeyCode::Up => self.note_sel.saturating_sub(1),
                    KeyCode::PageDown => (self.note_sel + self.page() / 2).min(last),
                    KeyCode::PageUp => self.note_sel.saturating_sub(self.page() / 2),
                    KeyCode::End => last,
                    _ => self.note_sel,
                };
            }
            _ => {}
        }
        Effect::None
    }

    /// The files patch `id` modifies, in the order the middle shows them,
    /// each with the lines it adds and removes there and their keys:
    /// counted once, as its versions do not change.
    fn files_of(&self, id: &str) -> std::rc::Rc<Vec<FileStat>> {
        if let Some(f) = self.files_memo.borrow().get(id) {
            return f.clone();
        }
        let files: Vec<FileStat> = crate::rows::parsed(self.db.patch(id))
            .iter()
            .map(|fd| {
                let lines = fd.hunks.iter().flat_map(|h| h.lines.iter());
                let changed: Vec<&crate::diff::Line> =
                    lines.filter(|l| matches!(l.origin, '+' | '-')).collect();
                let added = changed.iter().filter(|l| l.origin == '+').count();
                FileStat {
                    path: fd.path.clone(),
                    added,
                    removed: changed.len() - added,
                    changed: changed
                        .iter()
                        .map(|l| (l.key.clone(), crate::diff::white_space(&l.text)))
                        .collect(),
                }
            })
            .collect();
        let files = std::rc::Rc::new(files);
        self.files_memo
            .borrow_mut()
            .insert(id.to_string(), files.clone());
        files
    }

    /// The files the patches pane lists under the patch picked: its files,
    /// listing them; none on the stack's header, where no patch is picked,
    /// nor while a patch or HEAD is being moved.
    fn files_listed(&self) -> std::rc::Rc<Vec<FileStat>> {
        let moving = matches!(self.mode, Mode::Moving { .. } | Mode::MovingHead { .. });
        match self.patch_id() {
            Some(id) if self.list == PatchesPane::Files && !self.on_stack && !moving => {
                self.files_of(&id)
            }
            _ => std::rc::Rc::new(Vec::new()),
        }
    }

    /// The file the patches pane's cursor is on, of those it lists: none
    /// while the cursor is on a patch, or in another pane.
    pub fn file_on(&self) -> Option<usize> {
        let (id, k) = self.file_sel.as_ref()?;
        let here = self.focus == Focus::List && self.patch_id().as_ref() == Some(id);
        (here && *k < self.files_listed().len()).then_some(*k)
    }

    /// Whether the middle's rows are those of patch `id`.
    fn middle_on(&self, id: &str) -> bool {
        !self.on_stack && self.subject.as_deref() == Some(id)
    }

    /// The row of the middle naming file `path`.
    fn file_row(&self, path: &str) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.kind == Kind::File && r.path.as_deref() == Some(path))
    }

    /// The file of the patch picked the middle's cursor is in, of
    /// `files_of`: from its name down to the next. None in the message,
    /// and before the middle shows the patch.
    fn file_at_cursor(&self) -> Option<usize> {
        let id = self.patch_id().filter(|id| self.middle_on(id))?;
        let above = self.rows.get(..=self.cursor)?;
        let path = above
            .iter()
            .rev()
            .find(|r| r.kind == Kind::File)?
            .path
            .as_deref()?;
        self.files_of(&id).iter().position(|f| f.path == path)
    }

    /// Whether the patches pane's cursor is on HEAD's row: picked there,
    /// and the row drawn.
    pub fn on_head(&self) -> bool {
        self.head_row && !self.on_stack && self.head_here().is_some()
    }

    /// The patches pane's cursor on HEAD's row, the patch picked as it was.
    fn pick_head_row(&mut self) {
        self.on_stack = false;
        self.file_sel = None;
        self.head_row = true;
    }

    /// The lines of the patches pane the cursor stops on, in their order:
    /// the stack's header, the patches and, listing files, those of the
    /// patch picked under it; and HEAD's row, where it is drawn. The rows
    /// of the commits HEAD alone has are drawn only.
    fn list_stops(&self) -> Vec<Stop> {
        let n = self.patch_count();
        let files = self.files_listed().len();
        let slot = self.head_graph(n).map(|g| g.slot);
        let mut out = vec![Stop::Header];
        for i in 0..n {
            if slot == Some(i) {
                out.push(Stop::Head);
            }
            out.push(Stop::Patch(i));
            if i == self.sel {
                out.extend((0..files).map(Stop::File));
            }
        }
        if slot == Some(n) {
            out.push(Stop::Head);
        }
        out
    }

    /// The patches pane's cursor `delta` lines down (up, negative) the list
    /// as it shows it: the stack's header, the patches, HEAD's row and,
    /// listing files, those of the patch picked under it (`list_stops`).
    /// Onto another patch, that one is picked. A line up onto another
    /// patch, the cursor goes on to the last of its files, listed in place
    /// of the others, as a line down from a patch's last file goes on to
    /// the next patch: ↑ goes back up the lines ↓ came down. With no file
    /// listed under that patch, the cursor stays on the patch itself. Up,
    /// it stops on the first line under the header before the header.
    fn list_step(&mut self, delta: isize) {
        if self.patch_count() == 0 {
            return;
        }
        let stops = self.list_stops();
        let here = match self.file_on() {
            _ if self.on_stack => Stop::Header,
            _ if self.on_head() => Stop::Head,
            Some(k) => Stop::File(k),
            None => Stop::Patch(self.sel),
        };
        let at = stops.iter().position(|s| *s == here).unwrap_or(0);
        let to = match at {
            0 if delta > 0 => 1,
            0 | 1 if delta < 0 => 0,
            _ if delta < 0 => at.saturating_sub(delta.unsigned_abs()).max(1),
            _ => (at + delta.unsigned_abs()).min(stops.len() - 1),
        };
        if to == at {
            return;
        }
        match stops[to] {
            Stop::Header => {
                self.on_stack = true;
                self.file_sel = None;
            }
            Stop::Patch(i) if delta == -1 && i != self.sel => {
                self.list_to(i, None);
                if let Some(last) = self.files_listed().len().checked_sub(1) {
                    self.list_to(i, Some(last));
                }
            }
            Stop::Patch(i) => self.list_to(i, None),
            Stop::File(k) => self.list_to(self.sel, Some(k)),
            Stop::Head => self.pick_head_row(),
        }
    }

    /// The patches pane's cursor on patch `sel`, or on its file `file`.
    /// Onto another patch, the middle shows it as it shows any patch
    /// picked; onto a file, that file; back from a file onto its patch,
    /// the patch from its start.
    fn list_to(&mut self, sel: usize, file: Option<usize>) {
        let from_file = !self.on_stack && self.sel == sel && self.file_on().is_some();
        self.on_stack = false;
        self.head_row = false;
        self.sel = sel;
        self.file_sel = file.zip(self.patch_id()).map(|(k, id)| (id, k));
        match file {
            Some(k) => self.show_file(k),
            None if from_file => self.show_patch_start(),
            None => {}
        }
    }

    /// The middle on file `k` of the patch picked: its cursor on the file's
    /// name, that line at the top. At once when the middle shows the patch
    /// already, else once it does.
    fn show_file(&mut self, k: usize) {
        let Some(id) = self.patch_id() else { return };
        let Some(path) = self.files_of(&id).get(k).map(|f| f.path.clone()) else {
            return;
        };
        let row = self.file_row(&path).filter(|_| self.middle_on(&id));
        match row.zip(self.built.clone()) {
            Some((i, built)) => {
                self.cursor = i;
                self.keep = Some((built, i, 0));
            }
            None => {
                self.built = None;
                self.want = Some(Want::File(path));
            }
        }
    }

    /// The middle on the patch picked from its start, its message on the
    /// first line, when it shows the patch.
    fn show_patch_start(&mut self) {
        let here = self.patch_id().is_some_and(|id| self.middle_on(&id));
        if let Some(built) = self.built.clone().filter(|_| here) {
            self.cursor = 0;
            self.keep = Some((built, 0, 0));
        }
    }

    /// Into the middle, from the patches: from a file they list, in that
    /// file, where the middle's cursor is if it is in it, else on its name.
    fn go_to_middle(&mut self) {
        if let Some(k) = self.file_on()
            && self.file_at_cursor() != Some(k)
        {
            self.show_file(k);
        }
        self.focus = Focus::Diff;
    }

    /// The arrows in the compact layout: ↑↓ move down the panes, ← → turn
    /// which of them scrolls, the old side, both, or the new side, and past
    /// those go on to the pane beyond.
    fn compact_key(&mut self, k: KeyEvent) -> Option<Effect> {
        let (p, h, page) = (self.panes.clone(), self.body_h, self.page() as isize);
        match k.code {
            KeyCode::Down => self.compact.step(&p, 1, h),
            KeyCode::Up => self.compact.step(&p, -1, h),
            KeyCode::PageDown => self.compact.step(&p, page, h),
            KeyCode::PageUp => self.compact.step(&p, -page, h),
            KeyCode::Home => self.compact.to_start(),
            KeyCode::End => self.compact.to_end(&p, h),
            KeyCode::Left | KeyCode::Right => {
                if !self.compact.turn(k.code == KeyCode::Right) {
                    return None;
                }
                self.status = self.compact.scroll.name().into();
            }
            _ => return None,
        }
        if let Some(row) = self.compact.settle(&p, h) {
            self.cursor = row;
        }
        Some(Effect::None)
    }

    /// The layout the middle is drawn in, `w` wide: a stack has no sides,
    /// and each half of the middle split in two is unified.
    fn drawn_layout(&self, w: usize) -> Layout {
        match self.layout {
            Layout::Halves => Layout::Unified,
            l if self.no_patch() || (l != Layout::Unified && w < self.cfg.view.split_width) => {
                Layout::Unified
            }
            l => l,
        }
    }

    fn compact_drawn(&self) -> bool {
        self.drawn_layout(self.mid_w) == Layout::Compact
    }

    /// Whether the middle, as last drawn, is wide enough for two sides, or
    /// two halves.
    pub fn sides_fit(&self) -> bool {
        self.middle_w == 0 || self.middle_w >= self.cfg.view.split_width
    }

    /// The menu of 1: the views of the code, the one the code is drawn in
    /// marked and picked; one the screen is too narrow for, even with both
    /// side panes out of sight, saying so.
    fn views_menu(&self) -> Menu {
        let items = Layout::ALL
            .iter()
            .map(|&l| {
                let mark = if l == self.layout { "● " } else { "  " };
                let narrow = if self.room_for(l).is_err() {
                    ": the screen is too narrow"
                } else {
                    ""
                };
                Item::new(format!("{mark}{}{narrow}", l.item()), Action::View(l))
            })
            .collect();
        let mut m = Menu::new("the view", items, None);
        m.sel = Layout::ALL
            .iter()
            .position(|&l| l == self.layout)
            .unwrap_or(0);
        m
    }

    /// View `l`, picked in the menu of 1: the code drawn so from now on,
    /// the side panes first making the room it needs (`room_for`), as the
    /// status line says; not taken when the screen is too narrow for it
    /// even with both side panes out of sight, and that said.
    fn pick_view(&mut self, l: Layout) {
        let Ok(room) = self.room_for(l) else {
            self.status = format!(
                "the screen is too narrow for {}: the middle needs {} columns",
                l.named(),
                self.cfg.view.split_width
            );
            return;
        };
        if l != self.layout {
            self.set_layout(l);
        }
        self.status = match room {
            Some(room) => self.make_room(l, room),
            None => l.said(),
        };
    }

    /// How wide the middle would be on the screen as last drawn, the
    /// patches shown as `list` and the comments, when there are any, as
    /// `comments`.
    fn middle_with(&self, list: PatchesPane, comments: Pane) -> usize {
        let right = if self.notes_shown() {
            comments
        } else {
            Pane::Hidden
        };
        let (l, r) = self.side_widths(self.body_w, list, right, self.writing().map(|e| e.pane));
        let taken = |w: usize| if w > 0 { w + 1 } else { 0 };
        self.body_w.saturating_sub(taken(l) + taken(r))
    }

    /// The side panes as they would leave view `l` the room it needs, when
    /// it needs a wide middle and this one is not: of the comments made
    /// compact, the comments hidden, the patches hidden (listing their
    /// files gives no room), then the patches hidden and the comments
    /// compact, then both hidden, the first that gives the room, so that as
    /// little is hidden as can be. None when the middle has the room, or
    /// was never drawn; Err when the screen is too narrow for `l` even with
    /// both out of sight.
    fn room_for(&self, l: Layout) -> std::result::Result<Option<(PatchesPane, Pane)>, ()> {
        let need = self.cfg.view.split_width;
        if !l.wide() || self.middle_w == 0 || self.middle_with(self.list, self.comments) >= need {
            return Ok(None);
        }
        let comments: &[Pane] = match self.comments {
            _ if !self.notes_shown() => &[],
            Pane::Expanded => &[Pane::Compact, Pane::Hidden],
            Pane::Compact => &[Pane::Hidden],
            Pane::Hidden => &[],
        };
        let mut tries: Vec<(PatchesPane, Pane)> =
            comments.iter().map(|&c| (self.list, c)).collect();
        if self.list.shown() {
            tries.push((PatchesPane::Hidden, self.comments));
            tries.extend(comments.iter().map(|&c| (PatchesPane::Hidden, c)));
        }
        tries
            .into_iter()
            .find(|&(p, c)| self.middle_with(p, c) >= need)
            .map(Some)
            .ok_or(())
    }

    /// The side panes made `(list, comments)`, to make room for view `l`:
    /// the cursor, in a pane hidden, goes into the middle, as it does when
    /// the arrow hides that pane. What was done, said, and how the panes
    /// hidden are shown again.
    fn make_room(&mut self, l: Layout, (list, comments): (PatchesPane, Pane)) -> String {
        let hides_list = self.list.shown() && !list.shown();
        let hides_notes = self.comments.shown() && !comments.shown();
        let compact = self.comments == Pane::Expanded && comments == Pane::Compact;
        if (hides_list && self.focus == Focus::List) || (hides_notes && self.focus == Focus::Notes)
        {
            self.focus = Focus::Diff;
        }
        self.list = list;
        self.comments = comments;
        let view = l.named();
        match (hides_list, hides_notes, compact) {
            (false, false, _) => format!("the comments are made compact to make room for {view}"),
            (false, true, _) => format!(
                "the comments are hidden to make room for {view}: → out of the middle shows them again"
            ),
            (true, false, false) => format!(
                "the patches are hidden to make room for {view}: ← out of the middle shows them again"
            ),
            (true, false, true) => {
                format!(
                    "the patches are hidden and the comments made compact to make room for {view}: ← out of the middle shows the patches again"
                )
            }
            (true, true, _) => format!(
                "the patches and the comments are hidden to make room for {view}: ← and → out of the middle show them again"
            ),
        }
    }

    /// The code drawn as `l` from now on; two sides, or two halves, once
    /// the middle has room for them. Split in two, the other half starts as
    /// the middle is, the cursor in the half beside the pane it is in; no
    /// longer split, the middle is the half the cursor was in.
    pub fn set_layout(&mut self, l: Layout) {
        self.layout = l;
        self.halves = match (l, self.halves.take()) {
            (Layout::Halves, Some(h)) => Some(h),
            (Layout::Halves, None) => Some(Halves {
                right: self.focus == Focus::Notes,
                other: Box::new(self.half_here()),
            }),
            _ => None,
        };
        if l == Layout::Compact {
            self.compact.scroll = Scroll::Both;
            self.compact.cursor = None;
        }
        self.built = None;
    }

    /// The middle's own, as a half of it: the other half's, as the view is
    /// split in two.
    fn half_here(&self) -> Half {
        Half {
            rows: self.rows.clone(),
            built: self.built.clone(),
            subject: self.subject.clone(),
            want: self.want.clone(),
            cursor: self.cursor,
            top: self.top,
            cursor_y: self.cursor_y,
            drawn_rows: self.drawn_rows.clone(),
            mid_w: self.mid_w,
            mid_h: self.mid_h,
            keep: self.keep.clone(),
            hidden: self.hidden.clone(),
            form: self.form,
            panes: self.panes.clone(),
            compact: self.compact.clone(),
            reading: self.reading,
            by_line: self.by_line,
            whole_files: self.whole_files,
        }
    }

    /// The middle's own given for `h`'s, and `h` given the middle's: what
    /// the cursor going into the other half swaps.
    fn swap_half(&mut self, h: &mut Half) {
        use std::mem::swap;
        swap(&mut self.rows, &mut h.rows);
        swap(&mut self.built, &mut h.built);
        swap(&mut self.subject, &mut h.subject);
        swap(&mut self.want, &mut h.want);
        swap(&mut self.cursor, &mut h.cursor);
        swap(&mut self.top, &mut h.top);
        swap(&mut self.cursor_y, &mut h.cursor_y);
        swap(&mut self.drawn_rows, &mut h.drawn_rows);
        swap(&mut self.mid_w, &mut h.mid_w);
        swap(&mut self.mid_h, &mut h.mid_h);
        swap(&mut self.keep, &mut h.keep);
        swap(&mut self.hidden, &mut h.hidden);
        swap(&mut self.form, &mut h.form);
        swap(&mut self.panes, &mut h.panes);
        swap(&mut self.compact, &mut h.compact);
        swap(&mut self.reading, &mut h.reading);
        swap(&mut self.by_line, &mut h.by_line);
        swap(&mut self.whole_files, &mut h.whole_files);
    }

    /// Whether the middle is split in two, as last drawn: the unified view
    /// split in two, with the room it needs, on a patch (the stack's own
    /// view is one).
    fn halves_drawn(&self) -> bool {
        self.halves.is_some()
            && !self.no_patch()
            && self.screen == Screen::Main
            && self.middle_w >= self.cfg.view.split_width
    }

    /// Whether the cursor is in the right half of the middle split in two.
    fn in_right(&self) -> bool {
        self.halves.as_ref().is_some_and(|h| h.right)
    }

    /// Whether the middle's fields hold the right half's own: the half the
    /// cursor is in, or the other one while it is drawn.
    fn right_half_here(&self) -> bool {
        self.halves
            .as_ref()
            .is_some_and(|h| h.right != self.drawing_beside)
    }

    /// The cursor into the other half of the middle split in two: the half
    /// it leaves keeps its own cursor and scroll, and the one it goes into
    /// has its own again.
    fn cross_halves(&mut self) {
        let Some(mut h) = self.halves.take() else {
            return;
        };
        self.swap_half(&mut h.other);
        h.right = !h.right;
        self.halves = Some(h);
    }

    /// The cursor's half of the middle split in two, for the cursor in
    /// `pane`: the half beside it, the left one beside the patches, the
    /// right one beside the comments. What such a pane does in the middle
    /// (a file gone to, a comment, the search), it does in that half, and
    /// the arrows go from it into that half.
    fn half_beside(&mut self, pane: Focus) {
        let right = match pane {
            Focus::List => false,
            Focus::Notes => true,
            Focus::Diff => return,
        };
        if self.halves_drawn() && self.in_right() != right {
            self.cross_halves();
        }
    }

    /// In the unified view split in two, whether the cursor is in the right
    /// half; None in another view.
    pub fn in_right_half(&self) -> Option<bool> {
        self.halves.as_ref().map(|h| h.right)
    }

    /// In the unified view split in two, the half the cursor is not in.
    pub fn other_half(&self) -> Option<&Half> {
        self.halves.as_ref().map(|h| &*h.other)
    }

    /// 2: from commenting to reading a block at a time, to reading a line
    /// at a time, back to commenting.
    fn toggle_reading(&mut self) {
        (self.reading, self.by_line) = match (self.reading, self.by_line) {
            (false, _) => (true, false),
            (true, false) => (true, true),
            (true, true) => (false, false),
        };
        self.built = None;
        let review = self.screen == Screen::Review;
        self.status = match (self.reading, self.by_line) {
            (true, false) if review => READING_IN_REVIEW.into(),
            (true, true) if review => READING_LINES_IN_REVIEW.into(),
            (true, false) => "reading by block: in the code, Space marks a block as read, Delete as unread".into(),
            (true, true) => "reading by line: in the code, Space marks a line as read, Delete takes back the mark holding it".into(),
            (false, _) => "commenting: in the code, Enter comments, Space is the menu".into(),
        };
    }

    /// What 2 goes on to, as the bottom bar says it after `2: `: from
    /// commenting, reading; from reading by block, by line; from reading
    /// by line, commenting.
    fn read_key_does(&self) -> &'static str {
        match (self.reading, self.by_line) {
            (false, _) => "read",
            (true, false) => "by line",
            (true, true) => "comment",
        }
    }

    /// What 2 goes on to, as the help says it after `2 to `.
    fn read_key_help(&self) -> &'static str {
        match (self.reading, self.by_line) {
            (false, _) => {
                "read: to mark the code read, a block at a time, and once more a line at a time"
            }
            (true, false) => "read a line at a time rather than a block, and once more to comment",
            (true, true) => "comment rather than read",
        }
    }

    /// Each file of the patch whole from now on, `on`, or as its hunks.
    pub fn set_whole(&mut self, on: bool) {
        self.whole_files = on;
        self.built = None;
    }

    /// 3: each file of the patch whole, or as its hunks, in every view of
    /// the code, reading or commenting.
    fn toggle_whole(&mut self) {
        self.whole_files = !self.whole_files;
        self.built = None;
        self.status = match (self.whole_files, self.on_stack) {
            (true, true) => "whole files: each patch shows the files it changes whole; the stack itself has no files".into(),
            (false, true) => "hunks: each patch shows the files it changes as their hunks".into(),
            (false, false) => "hunks: each file this patch changes is shown as its hunks".into(),
            (true, false) => match self.whole_here() {
                None => READING_WHOLE.into(),
                Some(Ok(_)) => WHOLE.into(),
                Some(Err(why)) => format!("the files of this patch could not be read whole: {why}"),
            },
        };
    }

    /// The files of the patch the middle shows, whole, when each file is
    /// to be shown so: read, or why they could not be; None while they are
    /// read (the status says so as it starts), and when the hunks are
    /// shown. Read once for each patch, away from the screen.
    fn whole_here(&mut self) -> Option<crate::whole::Read> {
        if !self.whole_files || self.no_patch() {
            return None;
        }
        let key = self.blocks_key()?;
        if let Some(read) = self.wholes.peek(&key) {
            return Some(read);
        }
        let starting = !self.wholes.known(&key);
        let s = self.current()?.clone();
        let (sel, db) = (self.sel, &self.db);
        let got = self
            .wholes
            .get(&key, || match (&self.db.repo_str(), &s.base) {
                (Some(repo), Some(base)) => Ok((
                    PathBuf::from(repo),
                    base.clone(),
                    s.patches[..=sel]
                        .iter()
                        .map(|id| db.patch(id).clone())
                        .collect(),
                )),
                _ => Err(format!(
                    "the stack {} has no base commit to read them on",
                    s.name
                )),
            });
        // Said of the half of the middle the cursor is in alone.
        if got.is_none() && starting && !self.drawing_beside {
            self.status = READING_WHOLE.into();
        }
        got
    }

    /// With the hunks shown, the files of the patch the middle shows, for
    /// the comments of `notes` on lines in no hunk of it, each drawn in a
    /// hunk of its own (`whole::with_comments`): read, or why they could
    /// not be; None while they are read, and when no comment is on such a
    /// line. Read as `3` reads them, once for each patch, and kept with
    /// those, nothing said meanwhile.
    fn around_here(&mut self, notes: &[Note]) -> Option<crate::whole::Read> {
        if self.whole_files || self.no_patch() {
            return None;
        }
        let change = self.shown_patch()?.change.clone();
        let m = crate::view::mode(&change);
        if !notes.iter().any(|n| {
            n.change == change && crate::diff::file_line_of(&n.line).is_some_and(|(of, _)| of == m)
        }) {
            return None;
        }
        let key = self.blocks_key()?;
        if let Some(read) = self.wholes.peek(&key) {
            return Some(read);
        }
        let s = self.current()?.clone();
        let (sel, db) = (self.sel, &self.db);
        self.wholes
            .get(&key, || match (&self.db.repo_str(), &s.base) {
                (Some(repo), Some(base)) => Ok((
                    PathBuf::from(repo),
                    base.clone(),
                    s.patches[..=sel]
                        .iter()
                        .map(|id| db.patch(id).clone())
                        .collect(),
                )),
                _ => Err(format!(
                    "the stack {} has no base commit to read them on",
                    s.name
                )),
            })
    }

    /// `0`: the middle's cursor anchored on its line of the
    /// screen, or free again; said, the anchor's line the one the cursor is
    /// on now.
    fn anchor_key(&mut self) {
        self.anchored = !self.anchored;
        let key = self.cfg.keys.label(crate::keys::Key::Anchor);
        self.status = if self.anchored {
            format!(
                "the cursor is anchored: ↑ and ↓ move the code under it, as far as the code goes; {key} frees it"
            )
        } else {
            format!("the cursor is free: ↑ and ↓ move it down the screen; {key} anchors it")
        };
    }

    /// The middle's cursor moved by the arrows from row `was`: anchored, its
    /// new row drawn on the line of the screen `was` was drawn on, the code
    /// moving under it (`keep`, as Space reading on does), but where the code
    /// can go no further, the cursor going on down the screen, or up it.
    /// Not in the compact layout, whose arrows move its panes.
    fn anchor_moved(&mut self, was: usize) {
        if !self.anchored || self.drawn_layout(self.mid_w) == Layout::Compact {
            return;
        }
        let Some((built, y)) = self.built.clone().zip(
            self.cursor_y
                .filter(|&y| self.drawn_rows.contains(&(was, y))),
        ) else {
            return;
        };
        // As low as the last row on the bottom line leaves it.
        let i = self.cursor;
        let y = y
            .max((i + self.mid_h).saturating_sub(self.rows.len()))
            .min(i);
        self.keep = Some((built, i, y));
    }

    /// What `0` does, in the terminal, as the help says it.
    fn anchor_help(&self) -> Option<String> {
        if self.drawn_layout(self.mid_w) == Layout::Compact {
            return None;
        }
        let keys = match self.terminal {
            true => "↑↓, pgup and pgdn, and the wheel, which the terminal sends as ↑↓,",
            false => "↑↓, pgup and pgdn",
        };
        Some(match self.anchored {
            true => format!(
                "The cursor is anchored on its line of the screen: {keys} move the code under it, as far as the code goes. Press 0 to free it."
            ),
            false => format!(
                "Press 0 to anchor the cursor on its line of the screen: {keys} then move the code under it rather than the cursor down the screen."
            ),
        })
    }

    /// What 3 does, as the help says it.
    fn whole_help(&self) -> &'static str {
        match self.whole_files {
            true => "3 to see each file as its hunks again",
            false => "3 to see each file whole rather than its hunks",
        }
    }

    /// Whether the files of the patch the middle shows are being read, to
    /// show each whole.
    fn whole_reading(&self) -> bool {
        self.whole_files
            && !self.no_patch()
            && self.blocks_key().is_some_and(|k| self.wholes.going(&k))
    }

    /// Waits for the files being read to show whole, and for the changes
    /// of versions being read (`change::Reader`).
    pub fn wait_files(&mut self) {
        self.whole_here();
        let notes = self.shown_notes();
        self.around_here(&notes);
        self.wholes.wait();
        self.changes.wait();
    }

    /// The line of the middle the cursor is on, when it is in no hunk, each
    /// file shown whole: its number, and its file.
    fn outside_here(&self) -> Option<(usize, String)> {
        if self.screen != Screen::Main || self.focus != Focus::Diff || self.on_banner {
            return None;
        }
        let r = self.rows.get(self.cursor).filter(|r| r.outside)?;
        Some((r.new_no?, r.path.clone()?))
    }

    /// The line in no hunk the cursor is on, as `outside_here` says, when
    /// no comment goes on it: its file as the patch leaves it has no line
    /// there to key it by.
    fn outside_unkeyed(&self) -> Option<(usize, String)> {
        self.outside_here()
            .filter(|_| self.rows.get(self.cursor).is_some_and(|r| r.key.is_none()))
    }

    /// The menu of where the cursor is; on a line in no hunk, the status
    /// saying why it has no comment to write.
    fn menu_here(&mut self) {
        self.mode = Mode::Menu(self.main_menu());
        if let Some((n, path)) = self.outside_unkeyed() {
            self.status =
                format!("line {n} of {path} is in no hunk of this patch: no comment goes on it");
        }
    }

    /// Whether the reading mode has the middle's keys: a patch is there,
    /// and the cursor is in it, on a row of its code. A comment's rows keep
    /// the keys they have when commenting: Space is the comment's menu,
    /// Delete closes it, Enter replies; nothing is marked read there. Nor
    /// on the Phabricator line, where Space shows what differs, on a screen
    /// of its own.
    pub fn reading_here(&self) -> bool {
        self.reading
            && self.screen == Screen::Main
            && self.focus == Focus::Diff
            && !self.no_patch()
            && !self.on_banner
            && self.patch_id().is_some()
            && !self.on_comment_row()
            && !self.on_line_row()
    }

    /// Whether the middle's cursor is on a row of a comment: its head, a
    /// turn, the agent's stream under it, a reference.
    fn on_comment_row(&self) -> bool {
        self.rows.get(self.cursor).is_some_and(|r| r.note.is_some())
    }

    /// Whether the middle's cursor is on a row of the Phabricator line over
    /// the patch's message: the line, or a piece of it folded.
    fn on_line_row(&self) -> bool {
        self.rows.get(self.cursor).is_some_and(|r| r.phab)
    }

    /// Whether the cursor is there, in the middle of the main screen, where
    /// Space shows what differs from Phabricator, on a screen of its own:
    /// never, built without the `moz-phab` feature, as no row is the line's.
    pub fn on_line(&self) -> bool {
        self.screen == Screen::Main
            && self.focus == Focus::Diff
            && !self.on_banner
            && !self.on_stack
            && self.on_line_row()
    }

    /// The rows over patch `p`'s message, `w` wide: the Phabricator line
    /// (`line_rows`); none built without the `moz-phab` feature.
    fn phab_rows(&self, p: &Patch, w: usize) -> Vec<Row> {
        #[cfg(feature = "moz-phab")]
        return self.line_rows(p, w);
        #[cfg(not(feature = "moz-phab"))]
        {
            let _ = (p, w);
            Vec::new()
        }
    }

    /// The current patch's key for its blocks.
    fn blocks_key(&self) -> Option<String> {
        let s = self.current()?;
        Some(crate::reading::key(
            s.base.as_deref(),
            s.patches.get(..=self.sel)?,
        ))
    }

    /// The current patch's code blocks, once found; they are looked for
    /// meanwhile.
    fn blocks(&mut self) -> Option<Arc<Blocks>> {
        let s = self.current()?.clone();
        self.blocks_of(&s, self.sel)
    }

    /// The code blocks of patch `at` of stack `s`, once found; they are
    /// looked for meanwhile, away from the screen. The main view's patch,
    /// and a patch a review looks at closer, as the work leaves it.
    fn blocks_of(&mut self, s: &Stack, at: usize) -> Option<Arc<Blocks>> {
        let key = crate::reading::key(s.base.as_deref(), s.patches.get(..=at)?);
        if let Some(b) = self.finder.peek(&key) {
            return Some(b);
        }
        let job = match (&self.db.repo_str(), &s.base) {
            (Some(repo), Some(base)) => Some((
                PathBuf::from(repo),
                base.clone(),
                s.patches[..=at]
                    .iter()
                    .map(|id| self.db.patch(id).clone())
                    .collect(),
            )),
            _ => None,
        };
        self.finder.get(&key, || job)
    }

    /// Waits for the code blocks being looked for.
    pub fn wait_blocks(&mut self) {
        self.blocks();
        self.finder.wait();
    }

    /// Whether the reading mode reads the patch a review looks at closer,
    /// its marks held with the review, rather than the middle's patch, its
    /// marks made on the stack.
    fn reading_in_review(&self) -> bool {
        self.screen == Screen::Review
    }

    /// The reading mode where it reads (`reading_in_review`): `f` given what
    /// reads it (`Reading`), from the rows there, and the row the cursor is
    /// on. None while the patch's blocks are looked for.
    fn with_reading<T>(&self, f: impl FnOnce(&Reading, usize) -> T) -> Option<T> {
        if self.reading_in_review() {
            return self.review_reading(f);
        }
        let blocks = self.blocks_found(self.finder.peek(&self.blocks_key()?))?;
        let p = self.shown_patch()?;
        let read = crate::progress::read_keys(&self.db, p);
        let marks = crate::progress::marks(&self.db, p);
        let marks: Vec<(usize, &crate::db::Mark)> =
            marks.iter().map(|(rev, m)| (*rev, m)).collect();
        let r = Reading {
            rows: &self.rows,
            blocks: &blocks,
            read: &read,
            marks: &marks,
            whitespace: self.cfg.view.whitespace_needs_review,
        };
        Some(f(&r, self.cursor))
    }

    /// The code blocks the reading mode goes by, `found` or not: reading a
    /// line at a time goes by none, and waits for none.
    fn blocks_found(&self, found: Option<Arc<Blocks>>) -> Option<Arc<Blocks>> {
        match found {
            None if self.by_line => Some(Arc::new(Blocks::new())),
            found => found,
        }
    }

    /// What Space and Delete would do at the cursor, in the reading mode:
    /// None while the patch's blocks are looked for.
    #[allow(clippy::type_complexity)]
    fn reading_at(&self) -> Option<(Option<Block>, Option<(usize, HashSet<String>)>)> {
        match self.by_line {
            true => self.with_reading(|r, i| (r.line_to_mark(i), r.line_to_unmark(i))),
            false => self.with_reading(|r, i| (r.to_mark(i), r.to_unmark(i))),
        }
    }

    /// The code blocks of the patch the reading mode reads, once found;
    /// looked for meanwhile.
    fn reading_blocks(&mut self) -> Option<Arc<Blocks>> {
        match self.reading_in_review() {
            true => self.review_blocks(),
            false => self.blocks(),
        }
    }

    /// The patch the reading mode reads.
    fn reading_patch(&self) -> Option<Patch> {
        match self.reading_in_review() {
            true => self.review_patch().map(|(_, p)| p),
            false => self.shown_patch().cloned(),
        }
    }

    /// The line in no hunk the cursor is on, each file whole, where no mark
    /// goes: in the middle alone, as a review shows no file whole.
    fn reading_outside(&self) -> Option<(usize, String)> {
        self.outside_here().filter(|_| !self.reading_in_review())
    }

    /// Lines `keys` marked read, as one mark: on the stack, or, in a
    /// review, held with it until it closes. Whether it is.
    fn put_read(&mut self, mut keys: Vec<String>) -> bool {
        if self.reading_in_review() {
            let Some(p) = self.reading_patch() else {
                return false;
            };
            keys.sort();
            keys.dedup();
            let Some(rv) = self.reviewing.as_mut() else {
                return false;
            };
            rv.read.push(crate::held::Read { patch: p.id, keys });
            return true;
        }
        let Some(change) = self.subject_change() else {
            return false;
        };
        if self.edit(|db| db.mark_read(&change, keys)).is_none() {
            return false;
        }
        self.rebuild_now();
        true
    }

    /// Mark `rev` taken back, as `Reading::to_unmark` names it: on the
    /// stack, by its rev; in a review, by its place among the review's.
    /// Whether it is.
    fn take_read(&mut self, rev: usize) -> bool {
        if self.reading_in_review() {
            let Some(rv) = self.reviewing.as_mut().filter(|rv| rev < rv.read.len()) else {
                return false;
            };
            rv.read.remove(rev);
            return true;
        }
        let Some(change) = self.subject_change() else {
            return false;
        };
        self.edit(|db| db.take_back(&change, rev)).is_some()
    }

    /// What the margin marks, reading: what Space would mark read at the
    /// cursor, or else what Delete would unmark; nothing where they mark
    /// nothing (`here` false: a comment's rows, the Phabricator line, the
    /// other half of the middle split in two).
    fn reading_ticks(&mut self, here: bool) -> (Tick, HashSet<String>) {
        self.reading_blocks();
        match self.reading_at() {
            _ if !here => (Tick::ToRead, HashSet::new()),
            Some((Some(t), _)) => (Tick::ToRead, t.new),
            Some((None, Some((_, gone)))) => (Tick::ToUnread, gone),
            _ => (Tick::ToRead, HashSet::new()),
        }
    }

    /// Space, reading: marks the block at the cursor read, then goes on to
    /// the next line not read; with all read there, goes on. In a review,
    /// the mark is held with it, and made as it closes on the patch
    /// accepted.
    fn mark_read(&mut self) {
        let review = self.reading_in_review();
        if !review && self.subject_change().is_none() {
            return;
        }
        if !self.by_line && self.reading_blocks().is_none() {
            self.status = "still finding this patch's code blocks".into();
            return;
        }
        // A line in no hunk, as on any line no mark goes on: on to the next
        // line not read.
        let outside = self.reading_outside().map(|(n, path)| {
            format!("line {n} of {path} is in no hunk of this patch, so no read mark goes on it")
        });
        let Some(at) = self.with_reading(|_, i| i) else {
            return;
        };
        let next = |app: &App| app.with_reading(|r, _| r.next_unread(at, true)).flatten();
        match self.reading_at().and_then(|(mark, _)| mark) {
            Some(t) => {
                let n = t.new.len();
                let mut keys: Vec<String> = t.keys.into_iter().collect();
                // The sections of the message it holds all of: read so in
                // any version that has them.
                if let Some(p) = self.reading_patch() {
                    keys = crate::progress::with_sections(&p, keys);
                }
                if !self.put_read(keys) {
                    return;
                }
                let held = if review {
                    ", marked read once the review closes with this patch accepted"
                } else {
                    ""
                };
                self.status = format!("read: {}, {n} line{}{held}", t.what, plural(n));
                match next(self) {
                    Some(j) => self.reading_on(at, j),
                    None => self.status += " · nothing left to read below",
                }
            }
            None => match next(self) {
                Some(j) => {
                    self.reading_on(at, j);
                    self.status = match outside {
                        Some(why) => format!("{why}: on to the next line not read"),
                        None => "all read there: on to the next line not read".into(),
                    };
                }
                None => {
                    self.status = match outside {
                        Some(why) => format!("{why}, and nothing is left to read below"),
                        None => "nothing left to read below".into(),
                    }
                }
            },
        }
    }

    /// The cursor on from row `at` to row `j`, reading on: in the middle
    /// (`read_on`), or on the patch a review looks at closer.
    fn reading_on(&mut self, at: usize, j: usize) {
        match self.reading_in_review() {
            true => self.review_read_on(at, j),
            false => self.read_on(j),
        }
    }

    /// The cursor on to row `j`, reading on. On the middle line of the
    /// middle, or under it, it stays on its line, the rows coming up under
    /// it; above, it goes down to the row where it is drawn, as far as the
    /// middle line, the rows coming up from there.
    fn read_on(&mut self, j: usize) {
        let middle = self.mid_h / 2;
        let y = self.cursor_y.map(|y| match y >= middle {
            true => y,
            false => self
                .drawn_rows
                .iter()
                .find(|d| d.0 == j)
                .map_or(middle, |d| d.1.min(middle)),
        });
        self.keep = self.built.clone().zip(y).map(|(built, y)| (built, j, y));
        self.cursor = j;
    }

    /// Delete, reading: takes back the latest mark around the cursor; in a
    /// review, of those made in it alone.
    fn mark_unread(&mut self) {
        let review = self.reading_in_review();
        if !review && self.subject_change().is_none() {
            return;
        }
        if let Some((n, path)) = self.reading_outside() {
            self.status =
                format!("line {n} of {path} is in no hunk of this patch: no read mark is on it");
            return;
        }
        if !self.by_line && self.reading_blocks().is_none() {
            self.status = "still finding this patch's code blocks".into();
            return;
        }
        match self.reading_at().and_then(|(_, unmark)| unmark) {
            Some((rev, gone)) => {
                if self.take_read(rev) {
                    let n = gone.len();
                    let held = if review { ", no longer marked read as the review closes" } else { "" };
                    self.status = format!("unread: {n} line{}{held}", plural(n));
                }
            }
            None if review => self.status = "nothing here is marked read in this review: Delete takes back only what you marked read in it".into(),
            None => self.status = "nothing here is marked read".into(),
        }
    }

    /// The rows, built again now rather than when next drawn.
    fn rebuild_now(&mut self) {
        let w = self
            .built
            .as_deref()
            .and_then(|b| b.split('\0').nth(1)?.parse().ok())
            .unwrap_or(80);
        self.built = None;
        self.rebuild(w);
    }

    /// The changed lines of patch `id`: each one's key, and whether it is
    /// blank (`progress::changed_lines`).
    fn changed_lines(&mut self, id: &str) -> Arc<Vec<(String, bool)>> {
        if let Some(c) = self.changed.get(id) {
            return c.clone();
        }
        let keys = Arc::new(crate::progress::changed_lines(self.db.patch(id)));
        self.changed.insert(id.into(), keys.clone());
        keys
    }

    /// How far the review of the stack is, worked out again once the
    /// database changed.
    fn keep_progress(&mut self) {
        let at = (self.stack.clone(), self.db.changes());
        if self.progress.as_ref().is_none_or(|(was, _)| *was != at) {
            let p = crate::progress::progress(
                &self.db,
                &self.stack,
                &mut self.changed,
                self.cfg.view.whitespace_needs_review,
            );
            self.progress = Some((at, p));
        }
    }

    /// How many of patch `id`'s changed lines that need reading are read,
    /// of how many.
    fn read_of(&mut self, id: &str) -> (usize, usize) {
        let whitespace = self.cfg.view.whitespace_needs_review;
        let lines = self.changed_lines(id);
        let read = crate::progress::read_keys(&self.db, self.db.patch(id));
        let keys: Vec<&String> = lines
            .iter()
            .filter(|(_, blank)| whitespace || !blank)
            .map(|(k, _)| k)
            .collect();
        (
            keys.iter().filter(|k| read.contains(**k)).count(),
            keys.len(),
        )
    }

    /// The file and line (from 1) of the code the middle's cursor is on, as
    /// the patch leaves it: a line of a diff, a hunk's header, a file's.
    fn code_place(&self) -> Option<(String, usize)> {
        if self.no_patch() {
            return None;
        }
        code_of(self.rows.get(self.cursor)?)
    }

    /// The line (from 1) of the patch's mail the middle's cursor is on.
    fn mail_place(&self) -> Option<usize> {
        if self.no_patch() {
            return None;
        }
        let p = self.db.patch(&self.patch_id()?);
        mail_of(p, self.rows.get(self.cursor)?)
    }

    /// What enter does where the cursor is, when that is not the menu.
    pub fn enter(&self) -> Option<Action> {
        if self.screen != Screen::Main {
            return None;
        }
        match self.focus {
            Focus::List if self.on_head() => Some(Action::ReadHead),
            Focus::List if self.on_stack => None,
            Focus::List => (self.patch_count() > 0).then_some(Action::Open),
            Focus::Notes if self.notes_head => None,
            Focus::Notes => (!self.notes().is_empty()).then_some(Action::GoToNote),
            // Reading too: Delete, not Enter, takes a mark back.
            Focus::Diff => {
                // A reference a comment attached: its lines, previewed.
                if let Some(r) = self
                    .rows
                    .get(self.target_row())
                    .and_then(|row| row.reference.clone())
                {
                    return Some(Action::ShowRef(Box::new(r)));
                }
                // A comment a reference points at: there.
                if let Some((change, id)) = self
                    .rows
                    .get(self.target_row())
                    .and_then(|row| row.points.clone())
                {
                    return Some(Action::GoToPointed(change, id));
                }
                // A web link: shown whole, to open.
                if let Some(url) = self
                    .rows
                    .get(self.target_row())
                    .and_then(|row| row.link.clone())
                {
                    return Some(Action::ShowLink(url));
                }
                // Work sent back: opened as it was then.
                if let Some(w) = self
                    .rows
                    .get(self.target_row())
                    .and_then(|row| row.work.clone())
                {
                    return Some(Action::ShowWork(Box::new(w)));
                }
                // A line naming references: the one it names, or which.
                if self
                    .rows
                    .get(self.target_row())
                    .is_some_and(|row| !row.names.is_empty() || !row.patches.is_empty())
                {
                    return Some(Action::Named);
                }
                if let Some(n) = self.picked() {
                    // Closed: its menu, to reopen it.
                    if self.is_closed(&n) {
                        return None;
                    }
                    if self.db.collapsed(&n.change, &n.id) {
                        return Some(Action::Expand);
                    }
                    let busy = self.busy();
                    let held = self
                        .held_replies()
                        .get(&(n.change.clone(), n.id.clone()))
                        .cloned();
                    // Its workspace kept for you: where it is, unless its
                    // work waits for your review.
                    let kept = busy
                        .get(&(n.change.clone(), n.id.clone()))
                        .map(|(_, run)| run.clone())
                        .filter(|run| self.db.git_worktree_locked_cache_of(run).is_some());
                    return Some(if let Some(run) = kept.clone().filter(|_| held.is_none()) {
                        Action::ShowKept(run)
                    } else if busy.contains_key(&(n.change.clone(), n.id.clone())) && kept.is_none()
                    {
                        Action::OpenStream
                    } else if let Some((run, k)) = held {
                        // Its reply waiting for review: taken at once, when
                        // replies are all its work holds and that work goes
                        // on from none under review; else reviewed with it.
                        let alone = self
                            .db
                            .run(&run)
                            .is_some_and(|r| crate::held::can_take(&self.db, r).is_ok());
                        if alone {
                            Action::TakeReply(run, k)
                        } else {
                            Action::Review(run, Some(crate::held::Part::Reply(k)))
                        }
                    } else if last_mine(&n.text).is_some() {
                        // The last word yours: a reply would only add to it.
                        Action::EditMine
                    } else {
                        Action::Reply
                    });
                }
                self.commentable().map(|_| Action::CommentLine)
            }
        }
    }

    /// What Delete does where the cursor is, when it does something: the
    /// action of the menu's item that closes, drops, stops or rejects what
    /// the cursor is on, an item ending with "…" asking first; reading, on
    /// the code in the middle, the mark around the cursor taken back.
    pub fn delete_here(&self) -> Option<Action> {
        self.deleting()?.ok()
    }

    /// What Delete does where the cursor is: an action, or nothing and why,
    /// for the status line to say; None where it does nothing to say.
    fn deleting(&self) -> Option<std::result::Result<Action, String>> {
        match self.screen {
            Screen::Main if self.on_banner => match self.banner_lines().get(self.banner_sel)? {
                BannerLine::Landed(run) => Some(self.reject_work_here(run)),
                BannerLine::Comment(change, id) => self.comment_deleting(self.db.note(change, id)?),
                // A try push: following it stopped, or the push.
                #[cfg(feature = "try-push")]
                BannerLine::Push(run) => Some(Ok(Action::AskStop(run.clone()))),
                // The stack's lint job: the linter stopped, or the job
                // dropped.
                BannerLine::Lint(run) => self
                    .lint_stop_said(run)
                    .map(|_| Ok(Action::AskStop(run.clone()))),
                // The stack's reconcile with HEAD waiting its turn: dropped;
                // and its pull from Phabricator, but as it reads
                // Phabricator or is made.
                BannerLine::Reconcile(run) => Some(Ok(Action::AskDropReconcile(run.clone()))),
                #[cfg(feature = "moz-phab")]
                BannerLine::Pull(run) => self.pull_deleting(run),
                // A submit read: rejected, nothing sent.
                #[cfg(feature = "moz-phab")]
                BannerLine::Submit(name, change) => {
                    Some(Ok(Action::DropSubmit(name.clone(), change.clone())))
                }
                _ => None,
            },
            Screen::Main => match self.focus {
                Focus::List if self.current().is_none() || self.on_head() => None,
                Focus::List => {
                    let action = if self.on_stack {
                        Action::AskDeleteStack
                    } else if let Some(k) = self.file_on() {
                        Action::AskDropFile(self.files_listed().get(k)?.path.clone())
                    } else if self.patch_count() > 0 {
                        Action::AskDrop
                    } else {
                        return None;
                    };
                    // Not while the agent changes the stack, as the menu says.
                    Some(match self.by_hand() {
                        Some(why) => Err(why),
                        None => Ok(action),
                    })
                }
                Focus::Diff if self.reading_here() => Some(Ok(Action::MarkUnread)),
                Focus::Notes if self.notes_head => None,
                Focus::Diff | Focus::Notes => self.comment_deleting(&self.picked()?),
            },
            Screen::Review if self.review_reading_here() => Some(Ok(Action::MarkUnread)),
            Screen::Review => self.review_deleting(),
            Screen::Configure => self.setting_deleting(),
            Screen::Runs => {
                let r = *self.runs_newest().get(self.pick)?;
                // A reconcile with HEAD waiting its turn: dropped; and a pull
                // from Phabricator, but as it reads Phabricator or is made.
                if crate::reconcile::is(r) && r.state == RunState::Started {
                    return Some(Ok(Action::AskDropReconcile(r.id.clone())));
                }
                #[cfg(feature = "moz-phab")]
                if review::is(r) && r.state == RunState::Started && r.pull.is_some() {
                    return self.pull_deleting(&r.id);
                }
                // A lint job under way, running or waiting its turn.
                let lint = crate::lint::step_of(r).is_some();
                (lint || (ask::running(r) && !crate::held::linted(r)))
                    .then(|| Ok(Action::AskStop(r.id.clone())))
            }
            _ => None,
        }
    }

    /// What Delete does on comment `c`, as its menu has it: the agent that
    /// works on it stopped; taken out of the batch, or back from the agent's
    /// queue, once asked, the comment open; else closed, with the comments
    /// its answer opened if it opened some. Nothing on one closed, nor on one
    /// whose reply waits for your review, as the status line says.
    fn comment_deleting(&self, c: &Note) -> Option<std::result::Result<Action, String>> {
        if self.is_closed(c) {
            return Some(Err("this comment is closed already".into()));
        }
        let key = (c.change.clone(), c.id.clone());
        if let Some((_, run)) = self.busy().get(&key) {
            if let Some(w) = self.db.git_worktree_locked_cache_of(run) {
                return Some(Err(format!(
                    "this comment's workspace is kept for you in {w}: unlock the workspace first, from the comment's menu, to close it"
                )));
            }
            return Some(Ok(Action::AskStop(run.clone())));
        }
        if let Some((run, k)) = self.held_replies().get(&key) {
            return Some(Err(format!(
                "{} waits for your review: review it before closing this comment",
                self.reply_said(run, *k)
            )));
        }
        Some(Ok(match &c.queued {
            Some(q) if q.batched() => Action::Unbatch,
            Some(_) => Action::AskUnsend(c.change.clone(), c.id.clone()),
            None if !self
                .db
                .opened_from(&self.stack, &c.change, &c.id)
                .is_empty() =>
            {
                Action::AskCloseOpened
            }
            None => Action::AskCloseComment,
        }))
    }

    /// The comment the menu's items for a comment act on: on the banner, its
    /// line's, which Delete acts on there; else the one picked.
    fn comment_here(&self) -> Option<Note> {
        if self.screen == Screen::Main && self.on_banner {
            return match self.banner_lines().get(self.banner_sel)? {
                BannerLine::Comment(change, id) => self.db.note(change, id).cloned(),
                #[cfg(feature = "try-push")]
                BannerLine::Push(run) => self
                    .db
                    .run(run)
                    .and_then(|r| r.push.as_ref())
                    .and_then(|p| self.db.note(&p.change, &p.id))
                    .cloned(),
                _ => None,
            };
        }
        self.picked()
    }

    /// Delete: what `deleting` says, done; or why nothing is, said.
    fn delete(&mut self) -> Effect {
        match self.deleting() {
            Some(Ok(action)) => self.perform(action),
            Some(Err(why)) => {
                self.status = why;
                Effect::None
            }
            None => Effect::None,
        }
    }

    /// What Delete does where the cursor is, as the bottom bar says it.
    fn delete_hint(&self) -> Option<String> {
        let said = match self.delete_here()? {
            Action::AskCloseComment => "close it",
            Action::AskCloseOpened => "close it and those it opened",
            Action::AskStop(run) if self.screen == Screen::Runs => {
                self.lint_stop_said(&run).unwrap_or("stop it")
            }
            Action::AskStop(run) => self
                .push_stop_said(&run)
                .or_else(|| self.lint_stop_said(&run))
                .unwrap_or("stop the agent"),
            Action::AskUnsend(..) => "take it back from the queue",
            Action::AskDropReconcile(_) => "drop the waiting reconcile",
            #[cfg(feature = "moz-phab")]
            Action::AskDropPull(_) => "drop the waiting pull",
            #[cfg(feature = "moz-phab")]
            Action::DropSubmit(..) => "reject sending it",
            Action::Unbatch => "remove it from the batch",
            Action::AskDrop => "drop it",
            Action::AskDeleteStack => "delete the stack",
            Action::AskDropFile(_) => "drop its changes",
            Action::MarkUnread => "unread",
            Action::MarkPart(_) => "reject",
            Action::ToolState(..) => "refuse it",
            Action::MarkAnswer(..) => "stop it",
            Action::CloseAsking(..) => "close it with the review",
            Action::AskTakeYoursBack => "take it back",
            Action::AskRejectWork(_) => "reject all remaining",
            Action::UnsetSetting(..) => "take it out of the file",
            _ => return None,
        };
        Some(format!("delete: {said}"))
    }

    /// What Delete does where the cursor is, as `?` says it, and whether it
    /// asks first.
    fn delete_help(&self) -> Option<String> {
        let a = self.delete_here()?;
        let asks = matches!(
            a,
            Action::AskCloseComment
                | Action::AskCloseOpened
                | Action::AskStop(_)
                | Action::AskUnsend(..)
                | Action::AskDropReconcile(_)
                | Action::AskDrop
                | Action::AskDeleteStack
                | Action::AskDropFile(_)
                | Action::AskTakeYoursBack
                | Action::AskRejectWork(_)
        );
        #[cfg(feature = "moz-phab")]
        let asks = asks || matches!(a, Action::AskDropPull(_));
        let first = if asks { " Delete asks first." } else { "" };
        Some(format!("Press Delete to {}.{first}", self.about_here(&a)))
    }

    /// What can be done where the cursor is, said: what enter does first,
    /// then the menu, then where the arrows go.
    pub fn help(&self) -> Vec<String> {
        let mut out = Vec::new();
        match &self.mode {
            Mode::Menu(m) => {
                if let Some(item) = m.chosen() {
                    out.push(format!(
                        "Press Enter to {}.",
                        self.about_here(&item.doing())
                    ));
                    // Each dropdown: ← → pick in the one the menu is on, and
                    // Tab goes to another.
                    let on = m.choice.min(item.choices.len().saturating_sub(1));
                    for (d, c) in item.choices.iter().enumerate() {
                        let keys = if d == on {
                            "Press ← →"
                        } else {
                            "Press Tab, then ← →,"
                        };
                        out.push(match c.of {
                            EFFORT => format!(
                                "{keys} to pick the effort the agent is asked at, as claude's --effort takes it: {}. The effort picked is this item's alone, and kept for no other ask.",
                                Effort::listed()
                            ),
                            MODEL => format!(
                                "{keys} to pick the model the agent is asked with, by its full id as claude's --model takes it: {}. The model picked is this item's alone, and kept for no other ask.",
                                Model::listed()
                            ),
                            configure::SETTING => {
                                let each: Vec<&str> = c.list.iter().map(|ch| ch.shown.as_str()).collect();
                                format!("{keys} to pick its value: {}. Enter writes the one picked in the file; nothing is written before.", each.join(", "))
                            }
                            _ => {
                                let each: Vec<String> = c.list.iter().map(|ch| format!("{}, {}", ch.shown, ch.said)).collect();
                                format!("{keys} to pick {}: {}. What is picked is kept for this stack.", c.what, each.join("; "))
                            }
                        });
                    }
                }
                out.push("Press ↑↓ for another item, Esc to close the menu.".into());
                return out;
            }
            Mode::Ask(d) => return self.ask_help(d),
            Mode::Views(d) => return self.views_help(d),
            Mode::Protected(d) => return self.protected_help(d),
            Mode::Bug(d) => return self.bug_help(d),
            Mode::Moving { to, .. } => {
                out.push(format!(
                    "Press Enter to put {} there, at {}.",
                    self.patch_title(),
                    to + 1
                ));
                out.push("Press ↑↓ to place it elsewhere, Esc to leave it where it was.".into());
                return out;
            }
            Mode::MovingHead { to } => {
                out.push(format!(
                    "Press Enter to move HEAD of your checkout to {}: detached there, your branch as it is. The checkout does not change before.",
                    crate::head::place(&self.stack, *to)
                ));
                out.push("Press ↑↓ to place it elsewhere, Esc to leave it where it was.".into());
                if let Some(lock) = self.head_here().and_then(crate::head::Head::lock_said) {
                    out.push(format!("{lock}. Move HEAD keeps every commit up to it as it is, so no place below it is offered."));
                }
                return out;
            }
            Mode::Stream { change, id, .. } if self.pushing(change, id) => {
                out.push("Press ↑↓ (pgup pgdn home end) to scroll what mach wrote for the try push, Esc to fold it. Once the try push is over, the stream folds on its own.".into());
                return out;
            }
            Mode::Stream { .. } => {
                out.push("Press ↑↓ (pgup pgdn home end) to scroll what the agent wrote, Esc to fold it. Once the agent is done, the stream folds on its own.".into());
                return out;
            }
            Mode::Preview(_) => {
                out.push("These are the lines the agent points at, numbered.".into());
                out.push("Press Enter to go there: to the line in its patch when the patch's diff has it, else to the file whole, at that line; ↑↓ to scroll; Esc to go back.".into());
                return out;
            }
            _ => {}
        }
        match self.screen {
            Screen::Main if self.on_banner => {
                let pulling = if cfg!(feature = "moz-phab") {
                    ", then the stack's pull from Phabricator, from when it is asked to when it is made: reading Phabricator, with the revision it reads, waiting its turn, or being made"
                } else {
                    ""
                };
                let pushes = if cfg!(feature = "try-push") {
                    " Try pushes, followed: each try push under way, with where it is, on Lando, then on Treeherder."
                } else {
                    ""
                };
                let submits = if cfg!(feature = "moz-phab") {
                    " Submits to Phabricator, ready to send: each submit read and not sent yet, which waits there until you open it."
                } else {
                    ""
                };
                out.push(format!(
                    "The banner says what waits on you on this stack, a line for each, in sections. Read only: what landed and changes nothing, the agent's answers and the comments pulled from Phabricator. Edits: what changes the stack, the one you review now first, then those going on from it, as if you accept it, which you review after it{pulling}. Nothing of it is applied before you review it. The linter: the stack's lint, waiting its turn or running, with where it is.{pushes}{submits} Then the batch, the comments you asked the agent about later, to send together, and every comment open, the most recently updated first, marked as the comments pane marks it, with where it stands."
                ));
                out.push(match self.banner_lines().get(self.banner_sel) {
                    Some(BannerLine::Landed(_)) => "Press Enter to review this one.".to_string(),
                    Some(BannerLine::Batch) => {
                        "Press Enter to pick what to send: the batch's edits to a single agent, its answers to a single agent or fanned out, an agent each; and which comments are in it.".into()
                    }
                    #[cfg(feature = "try-push")]
                    Some(BannerLine::Push(_)) => {
                        "This try push is followed on Lando, then on Treeherder, every few minutes while stacked runs: once its tasks are done, its summary lands here for your review. Press Enter to go to the comment that asked for it.".into()
                    }
                    Some(BannerLine::Lint(_)) => {
                        "The linter lints the stack, patch by patch, away from the screen, one lint at a time of every stack: what it fixes lands here for your review. Press Enter to read what it writes.".into()
                    }
                    Some(BannerLine::Reconcile(_)) => format!("{}. Press Enter for its menu, to drop it.", self.reconcile_waits()),
                    // The stack's pull: where it is; waiting its turn, its
                    // menu.
                    #[cfg(feature = "moz-phab")]
                    Some(BannerLine::Pull(run)) => match (self.pull_said(run), self.pull_menu(run)) {
                        (Some(said), Some(_)) => format!("{said}. Press Enter for its menu, to drop it."),
                        (Some(said), None) => format!("{said}."),
                        (None, _) => "This pull from Phabricator is no longer under way.".into(),
                    },
                    #[cfg(feature = "moz-phab")]
                    Some(BannerLine::Submit(..)) => "What this submit sends to Phabricator was read, and nothing is sent yet: it waits here until you open it, and stays once you cancel it, until it is sent, or its patch changes. Press Enter to see what it sends, as it was read, and send it or not.".into(),
                    _ => "Press Enter to go to this comment.".into(),
                });
                out.extend(self.delete_help());
                out.push("Press ↑↓ for another line, and ↓ past the last for the stack; Space to pick one, to review, send, go to, or take out of the queue; Esc to go back where you were.".into());
            }
            Screen::Review if self.review_pulled() => {
                out.push(
                    "The review of a pull from Phabricator: the stack operations of its change, when it brings new versions of the patches or new patches, each accepted or rejected on its own; then the comments opened, the replies, the comments edited on Phabricator, and the comments filed before whose suggested edit stacked now reads. None of those is rejected: closing the review files every one of them, and a reply to a comment you closed reopens that comment."
                        .into(),
                );
                out.push(match self.review_ops().is_some() {
                    true => "Press ↑↓ for another part; Enter to accept the operation the cursor is on, or to put it back to review, and Delete to reject it; → to scroll what it looks like, → again to see it wide, the list out of sight, and ← to come back; Esc, then Close review, to apply the operations you accepted and file the comments.".into(),
                    false => "Press ↑↓ for another part; → to scroll what it looks like, → again to see it wide, the list out of sight, and ← to come back; Esc, then Close review, to file them.".into(),
                });
                out.extend(self.delete_help());
            }
            Screen::Review => {
                out.push(
                    "The review of what landed, the agent's work or the comments pulled from Phabricator: the stack operations of a change, the comments opened, the replies. Each is accepted or rejected, each stack operation on its own; rejecting every stack operation rejects the comments too."
                        .into(),
                );
                if self
                    .reviewing
                    .as_ref()
                    .is_some_and(|rv| rv.in_main && rv.in_patch)
                    && self.review_patch().is_some()
                {
                    if self.review_dropped() {
                        out.push("This is a patch the work drops, as the stack has it now: there is no line of it to comment on or to read. Press ↑↓ for a line; ← to go back to the stack diff.".into());
                    } else {
                        out.push("This is the patch as the work leaves it. Press ↑↓ for a line, and Enter to write a comment on it, or on the comment under it; ← to go back to the stack diff.".into());
                        out.push(match self.reading {
                        true => format!("Reading: Space marks the {} at the cursor read and goes on to the next line not read, and Delete takes back the latest mark you made in this review there, as in the middle. What you mark here is held with the review, saved with your marks: it is marked read once the review closes only if the stack it leaves holds this version of the patch, its operation accepted, or the patch left as it was; else it is dropped with the patch. Press 2 to {}.", if self.by_line { "line" } else { "block" }, self.read_key_help()),
                        false => "Press 2 to read rather than comment: Space then marks a block of the patch read (2 once more, a line), held until the review closes, and marked read then if the patch is accepted.".into(),
                    });
                    }
                } else if self.reviewing.as_ref().is_some_and(|rv| rv.in_main)
                    && self.review_on_diff()
                {
                    out.push("This is the stack diff of the change, each new version's interdiff under it. Press ↑↓ for a line, and Enter to go to that line in its patch as the work leaves it, to write a comment there; on a patch the work drops, to the patch as the stack has it, to read.".into());
                } else {
                    out.push("Press Enter to accept the part the cursor is on, or, accepted, to put it back to review; Delete to reject it; Space for its menu, to reject it too, or to reply to the agent's reply or to a comment it opened; → to scroll what it looks like, → again to see it wide, the list out of sight, and ← to come back. On the stack operations, → goes into the stack diff, where Enter on a line goes to it in its patch as the work leaves it, to comment on it, or, a patch the work drops, as the stack has it.".into());
                }
                out.extend(self.inter_help());
                out.extend(self.delete_help());
                // The stack operations: each on its own, and what each needs;
                // or the change as one, and why.
                if self
                    .review_ops()
                    .is_some_and(|o| o.marked().next().is_some())
                {
                    out.push("The stack operations are a line for each patch, and one for the base when the change rebases, each accepted, rejected or to review on its own; a noop changes nothing, and has no mark. Closing the review, the stack becomes the stack as the operations accepted leave it: a patch whose operation is rejected stays as it was, where it was. An operation needs another when its patch does not apply without the other's: rejecting one is refused while an operation accepted or to review needs it, and accepting one while one it needs is rejected, the status line saying which, so that operations are rejected from the leaves inward. When an operation's patch as it was would not apply on what the others leave, the operation that makes it so goes with it, marked with it once you say so. On an operation, the right pane says what it needs and what needs it. On their title, Enter accepts every operation, and Delete rejects every one; Space on any other line has Mark all operations accepted and Mark all operations rejected. Accepted in part, the change is not the stack that the edits going on from it went on from: they are dropped and asked again, as for a rejection.".into());
                    out.push("What each operation needs was worked out once, as the work landed, for each operation rejected alone, and stored with the work: marking an operation is decided from it at once, and checks nothing. Two operations rejected together may still leave a patch that applies on neither: closing the review in part checks the stack the operations accepted leave first, the status line saying so meanwhile, and refuses to close if that stack does not apply, saying which patch does not apply and what it needs.".into());
                }
                if let Some(why) = self.review_whole_why() {
                    out.push(why);
                }
                // A try push's: its tasks, and what closing does with them.
                #[cfg(feature = "try-push")]
                if self
                    .reviewing
                    .as_ref()
                    .and_then(|rv| self.work(&rv.run))
                    .is_some_and(|(_, h)| !h.tasks.is_empty())
                {
                    out.push("The tasks are the CI tasks the agent selected for a try push, as the comment asked: accept those to push, and reject the others. On a task, the right pane shows why the agent selected it, as its comment, and Space has Reply to it: your answer goes back to the agent with the work, and asked as a try push again, the agent selects the tasks again, those it selects coming into this review. Closing the review with tasks accepted is where they are pushed to try; with none accepted, nothing is pushed.".into());
                }
                // The tools the agent could not use: their three states.
                if self
                    .reviewing
                    .as_ref()
                    .and_then(|rv| self.work(&rv.run))
                    .is_some_and(|(_, h)| !h.tools.is_empty())
                {
                    out.push("The tools the agent could not use are a section of their own, each refused until you allow it. On a tool, the right pane shows why the agent needed it, as its comment, and the calls it tried. Press Enter to allow the tool from now on: its rule is saved in the checkout's own .stacked/local.toml, for this kind of ask, once the work is sent back or its review closes. Press Delete to refuse it again. Space has its menu, to allow it for this work alone (every round of this work until its review closes, and nothing saved), to widen its rule, or to reply to what the agent said of it. With a tool allowed, Esc can send the work back to the agent though you wrote nothing.".into());
                }
                // The answers made on the stack before the change: their
                // three marks, and when they count.
                if !self.answer_items().is_empty() {
                    out.push("The answers made on the stack before the change are a section of their own, each running or waiting for your review. Each is marked keep, restart or stop before the review can close with the change accepted. Kept, an answer goes on as it is, or waits for your review as it is, and the heading of its reply then says how many edits old the stack it was asked on is. Restarted, it is asked again on the stack the change makes. Stopped, its agent is stopped, or what it brought back is thrown away unseen, and its comment stays open, not asked again. On an answer, the right pane shows its comment, and what each mark does. Press Enter to keep it, and Delete to stop it; Space has its menu, to restart it too, or to mark every answer at once. The marks count only once the change is accepted: rejected or sent back, the change leaves the stack as it is, and the answers go on as they are.".into());
                }
                // A follow-up going, and what a build and test asked as one
                // found: their sections.
                if !self.review_following().is_empty() {
                    out.push("The follow-up you asked from this review is a section of its own, on top, while it goes: what it brings back comes into this review once it lands. Closing the review stops it, and what it would bring back is thrown away.".into());
                }
                if self
                    .reviewing
                    .as_ref()
                    .and_then(|rv| self.work(&rv.run))
                    .is_some_and(|(_, h)| h.found())
                {
                    out.push("What a build and test asked as a follow-up found is a section of its own, to read: nothing of it is accepted or rejected. Its replies go in their threads as the review closes, after the reply before them there, unless the work's change or that reply is rejected; what it found of each patch is not filed. Space on a reply of it has Reply to it.".into());
                }
                out.push("What you write in the review of the agent's work goes back to the agent with that work, from the dialog that Esc's Send it back to the agent… opens, which sets what the agent may do: a permission that changes the stack rejects the work, and the agent is asked again, starting from this work; one that only reads asks a follow-up, the work staying waiting for your review, and what the follow-up brings back comes into this review.".into());
                if self.review_yours() > (0, 0) {
                    out.push("On a line of what you wrote, under \"what you wrote\", press Enter to mark it send back or save, and Delete to take it back; Space has its menu, to write it again too. Saved, as it is when written, it does not go back with the work: it stays an ordinary open comment once the review closes, and your answer to a reply goes into the thread after the reply. Your answers to why a try push selected its tasks and to what the agent said of a tool always go back: Enter writes them again.".into());
                }
                out.push(if self.review_sent() > (0, 0) {
                    "Press Esc to send the work back to the agent with what you wrote, to save your marks, or to throw them away.".into()
                } else {
                    "Press Esc to save your marks, to throw them away, or to close the review: what you accepted is applied then.".into()
                });
            }
            Screen::Search => {
                out.push(
                    "The search: on the left, where it looks (all, patch, comment, history) and what it looks for, then what it finds, as it finds it; on the right, the match picked, in its context."
                        .into(),
                );
                out.push("Type what to look for; ← → change where it looks; Tab takes the search before that is suggested; ↑↓ pick a match; Enter goes there; Esc goes back.".into());
            }
            Screen::Main if self.reading_here() => {
                match self.reading_at() {
                    _ if self.outside_here().is_some() => {
                        let (n, path) = self.outside_here().unwrap_or_default();
                        out.push(format!(
                            "Line {n} of {path} is in no hunk of this patch, so no read mark goes on it. Press Space to go on to the next line not read."
                        ));
                    }
                    None => out.push(
                        "Press Space to mark this block as read, once this patch's code blocks are found: they are being looked for."
                            .into(),
                    ),
                    Some((mark, unmark)) => {
                        let what = if self.by_line { "line" } else { "block" };
                        out.push(match mark {
                            Some(t) => format!(
                                "Press Space to mark this {what} as read: {}, {} line{} not read yet.",
                                t.what,
                                t.new.len(),
                                plural(t.new.len())
                            ),
                            None if self.by_line => "Press Space to go on to the next line not read: this line is read, or has nothing to read, as a header or a line of context.".into(),
                            None => "Press Space to go on to the next line not read: all is read here.".into(),
                        });
                        out.push(match unmark {
                            Some((_, gone)) if self.by_line => format!(
                                "Press Delete to take back the mark holding this line, whole: the latest, {} line{}.",
                                gone.len(),
                                plural(gone.len())
                            ),
                            Some((_, gone)) => format!(
                                "Press Delete to mark this block as unread: the latest mark here, {} line{}.",
                                gone.len(),
                                plural(gone.len())
                            ),
                            None => format!("Delete marks a {what} as unread: nothing here is marked read."),
                        });
                    }
                }
                // Enter does what it does commenting; where that is
                // nothing, it is the menu.
                out.push(match self.enter() {
                    Some(a) => format!("Press Enter to {}.", self.about_here(&a)),
                    None => "Press Enter for all that can be done here.".into(),
                });
                out.extend(self.open_help());
                out.push(match self.by_line {
                    true => format!("Press 2 to go back to commenting, where Space is the menu; 1 for another view of the code; {}.", self.whole_help()),
                    false => format!(
                        "Press 2 to read a line at a time, and once more to go back to commenting, where Space is the menu; 1 for another view of the code; {}.",
                        self.whole_help()
                    ),
                });
                out.push(THREE_KEYS.into());
                out.extend(self.view_help());
                out.push(self.arrows_help());
                out.extend(self.anchor_help());
            }
            // On the Phabricator line: what it says, and what Space does
            // there; Enter is the menu.
            #[cfg(feature = "moz-phab")]
            Screen::Main if self.on_line() => {
                out.extend(self.line_help());
                out.push(self.arrows_help());
                let whole = self.whole_help();
                out.push(format!(
                    "Press 1 to pick the view of the code: {VIEWS}; 2 to {}; {whole}.",
                    self.read_key_help()
                ));
                out.push(THREE_KEYS.into());
                out.extend(self.view_help());
            }
            Screen::Main => {
                // On a patch marked, or on HEAD's row: what that is, first.
                out.extend(self.marks_help());
                // In the comments pane listing nothing: why.
                if self.focus == Focus::Notes && self.notes().is_empty() {
                    out.push(self.nothing_listed());
                }
                if let Some((n, path)) = self.outside_unkeyed() {
                    out.push(format!(
                        "Line {n} of {path} is in no hunk of this patch, so no comment goes on it: the lines drawn dim are in no hunk."
                    ));
                }
                if let Some(a) = self.enter() {
                    out.push(format!("Press Enter to {}.", self.about_here(&a)));
                }
                out.extend(self.open_help());
                out.extend(self.delete_help());
                let here = match self.focus {
                    Focus::List if self.on_stack => {
                        "on the stack: its comments, sending them, and the stack's own menu"
                    }
                    Focus::Notes if self.notes_head => {
                        "on the comments listed: sending them all, and what is listed"
                    }
                    _ => "here",
                };
                out.push(format!("Press Space for all that can be done {here}."));
                if !self.banner_lines().is_empty() {
                    out.push("Press Esc for the banner, open: the agent's work on this stack; Esc there comes back here.".into());
                }
                match self.focus {
                    Focus::List => {
                        out.push(match (self.list, self.file_on()) {
                            (_, Some(_)) => "Press ↑↓ for another file of this patch, ↑ above the first for the patch itself, ↓ under the last for the next patch; → to read this file; ← to hide the patches.",
                            (PatchesPane::Files, None) => "Press ↑↓ for another patch, or the stack at the top; → to read it; ← to hide the patches. From the patch picked, ↓ goes to its files, listed under it, and ↑ goes to the last file of the patch above, whose files are listed in place of them.",
                            _ => "Press ↑↓ for another patch, or the stack at the top; → to read it; ← to list the files of the patch picked under it, then ← again to hide the patches.",
                        }
                        .into());
                        if self.reading && !self.files_listed().is_empty() {
                            out.push("Each file listed under the patch says how many of its changed lines are left to mark read, as 7 left, or ✓ once all of them are read.".into());
                        }
                        out.extend(self.sync_help());
                    }
                    Focus::Diff if self.head_shown().is_some() => {
                        out.push("This is HEAD's interdiff: the stack diff from the stack to HEAD, drawn as History… draws one. Press Enter on a line to write a comment on it, and on its header for a comment on HEAD's commit as a whole: each stays on that commit, by its hash, whatever HEAD does since. Press ← to go back to HEAD's line.".into());
                        out.push(self.arrows_help());
                    }
                    Focus::Diff => {
                        out.push(self.arrows_help());
                        out.extend(self.anchor_help());
                    }
                    // Listing nothing: where ← goes, and whether the pane
                    // goes with it.
                    Focus::Notes if self.notes().is_empty() => out.push(if !self.notes_to_show() {
                        "Press ← to go back to the middle, where → comes back here: with no comment to show, the pane goes as you leave it.".to_string()
                    } else {
                        "Press ← to go back to the middle, where → comes back here; → for less of the comments: a line each, then hidden.".to_string()
                    }),
                    Focus::Notes => out.push(
                        "Press ↑↓ for another comment, or the list at the top (the middle stays where it is, and shows it at its top or bottom); ← to go back; → for less of the comments: a line each, then hidden."
                            .into(),
                    ),
                }
                let whole = self.whole_help();
                if self.head_shown().is_some() {
                    // HEAD's interdiff: the views of the interdiffs.
                    out.extend(self.inter_help());
                } else {
                    out.push(format!(
                        "Press 1 to pick the view of the code: {VIEWS}; 2 to {}; {whole}.",
                        self.read_key_help()
                    ));
                    out.push(THREE_KEYS.into());
                }
                out.extend(self.view_help());
                if let Some(why) = self.read_only() {
                    out.push(format!("This stack is {why}. Comments can still be added."));
                }
            }
            Screen::Tree => {
                if let Some(l) = tree::graph(&self.db, &self.stack).get(self.pick) {
                    let on = self.db.head(&self.stack).map(|(r, _)| r) == Some(l.rev);
                    if on {
                        out.push(format!("@{} is the stack you are editing.", l.rev));
                    } else {
                        let op = self
                            .db
                            .node(l.rev)
                            .map(|s| s.op.clone())
                            .unwrap_or_default();
                        out.push(format!("Press Enter to edit from @{}: {op}.", l.rev));
                    }
                }
                out.push("Press Space for what this edit changed, and more.".into());
                out.push("Press ↑↓ for another stack of the tree, Esc to go back.".into());
            }
            Screen::Stacks => {
                if let Some(s) = self.db.stacks().get(self.pick) {
                    out.push(format!("Press Enter to switch to {}.", s.name));
                }
                out.push("Press ↑↓ for another stack, Esc to go back.".into());
            }
            Screen::Runs => {
                match self.runs_newest().get(self.pick) {
                    // What waits its turn: its menu, to drop it.
                    Some(r) if crate::reconcile::is(r) && r.state == RunState::Started => {
                        out.push(format!(
                            "{}. Press Enter for its menu, to drop it.",
                            self.reconcile_waits_of(&r.stack)
                        ));
                    }
                    #[cfg(feature = "moz-phab")]
                    Some(r)
                        if review::is(r)
                            && r.state == RunState::Started
                            && r.pull.is_some()
                            && self.pull_said(&r.id).is_some() =>
                    {
                        let said = self.pull_said(&r.id).unwrap_or_default();
                        out.push(match self.pull_menu(&r.id) {
                            Some(_) => format!("{said}. Press Enter for its menu, to drop it."),
                            None => format!("{said}."),
                        });
                    }
                    Some(r) if crate::lint::step_of(r) == Some(crate::lint::Step::Waiting) => {
                        out.push("This lint job waits its turn. Press Enter to see what the linter writes, or to drop it.".into());
                    }
                    Some(r) if ask::running(r) => out.push(
                        "Press Enter to see what the agent is writing, or to stop it.".into(),
                    ),
                    Some(_) => out.push("Press Enter to see how it went.".into()),
                    None => out.push("Nothing has run yet.".into()),
                }
                out.extend(self.delete_help());
                out.push("Press ↑↓ for another run, Esc to go back.".into());
            }
            Screen::Versions => {
                out.push("Press Enter, or Space, to put this version back in the stack, or read it whole.".into());
                out.push("Press ↑↓ for another version, Esc to go back.".into());
                out.extend(self.inter_help());
            }
            Screen::History => {
                out.push("The history lists what changed the stack: its edits, and the moves of its head (undo, redo, select, delete); beside each, the stack diff from the stack before it to the one after: + added, − dropped, ~ a new version (what changed in it under it), ↕ moved.".into());
                match self.hist_focus {
                    HistFocus::List => {
                        out.push(
                            "Press Enter to go to the stack it made, in the tree of edits.".into(),
                        );
                        out.push("Press Space to ask the agent about it, answer only, or to start a new database from there.".into());
                        out.push("Press ↑↓ for another, → to scroll its stack diff; Esc to leave the history.".into());
                    }
                    HistFocus::Diff => {
                        out.push("Press ↑↓ (pgup pgdn home end) to scroll, ← for the history. Only to look at: Esc leaves the history, to edit or comment.".into());
                    }
                }
                out.extend(self.inter_help());
            }
            Screen::Transcript | Screen::Text => {
                out.push("Press ↑↓ (pgup pgdn home end) to scroll, Esc to go back.".into());
                out.extend(self.inter_help());
            }
            #[cfg(feature = "moz-phab")]
            Screen::Submit => out.extend(self.submit_help()),
            Screen::HeadWhy => out.extend(self.head_why_help()),
            Screen::Configure => out.extend(self.configure_help()),
        }
        // On a line of a commit message: the key that opens its links, said
        // after Enter in the middle, and here elsewhere.
        if self.screen != Screen::Main {
            out.extend(self.open_help());
            // Esc there, on the review of a submit, said with the rest.
            if !self.on_submit() {
                out.push("Press Space for the menu.".into());
            }
        }
        let mut out: Vec<String> = out.into_iter().map(|l| self.say_keys(l)).collect();
        // The search's keys are its own, whatever the settings map: said
        // as they are.
        if self.screen == Screen::Main && !self.on_banner {
            out.push(self.find_help());
        }
        out
    }

    /// `text`, which names the keys as they are by default, naming them as
    /// the settings have them.
    pub fn say_keys(&self, text: String) -> String {
        use crate::keys::Key;
        let keys = &self.cfg.keys;
        if *keys == crate::keys::Keymap::default() {
            return text;
        }
        let l = |k: Key| keys.label(k);
        let lower = |k: Key| keys.label(k).to_lowercase();
        let arrows = format!("{}{}", l(Key::Up), l(Key::Down));
        let pages = format!(
            "{} {} {} {}",
            lower(Key::PageUp),
            lower(Key::PageDown),
            lower(Key::Home),
            lower(Key::End)
        );
        [
            ("pgup pgdn home end", pages),
            ("↑↓", arrows),
            ("↑", l(Key::Up)),
            ("↓", l(Key::Down)),
            ("←", l(Key::Left)),
            ("→", l(Key::Right)),
            ("Enter", l(Key::Enter)),
            ("Space", l(Key::Menu)),
            ("Esc", l(Key::Back)),
            ("Delete or Backspace", l(Key::Delete)),
            ("Press Delete", format!("Press {}", l(Key::Delete))),
            ("; Delete to", format!("; {} to", l(Key::Delete))),
            ("and Delete to", format!("and {} to", l(Key::Delete))),
            (
                "Delete asks first",
                format!("{} asks first", l(Key::Delete)),
            ),
            ("Delete marks", format!("{} marks", l(Key::Delete))),
            ("enter:", format!("{}:", lower(Key::Enter))),
            ("space:", format!("{}:", lower(Key::Menu))),
            ("esc:", format!("{}:", lower(Key::Back))),
            ("delete:", format!("{}:", lower(Key::Delete))),
            ("?:", format!("{}:", l(Key::Help))),
            ("Press ?", format!("Press {}", l(Key::Help))),
            ("Press 1 ", format!("Press {} ", l(Key::View))),
            ("; 1 for", format!("; {} for", l(Key::View))),
            ("Press 2 ", format!("Press {} ", l(Key::Read))),
            ("; 2 to", format!("; {} to", l(Key::Read))),
            ("Press 3 ", format!("Press {} ", l(Key::Whole))),
            ("; 3 to", format!("; {} to", l(Key::Whole))),
            ("Press 0 ", format!("Press {} ", l(Key::Anchor))),
            (
                "1, 2 and 3 go",
                format!(
                    "{}, {} and {} go",
                    l(Key::View),
                    l(Key::Read),
                    l(Key::Whole)
                ),
            ),
            (
                "1, 2, 3 and / act",
                format!(
                    "{}, {}, {} and {} act",
                    l(Key::View),
                    l(Key::Read),
                    l(Key::Whole),
                    l(Key::Find)
                ),
            ),
            ("1: view", format!("{}: view", l(Key::View))),
            ("2: read", format!("{}: read", l(Key::Read))),
            ("2: comment", format!("{}: comment", l(Key::Read))),
            ("2: by line", format!("{}: by line", l(Key::Read))),
            ("3: whole", format!("{}: whole", l(Key::Whole))),
            ("3: hunks", format!("{}: hunks", l(Key::Whole))),
        ]
        .into_iter()
        .fold(text, |t, (from, to)| t.replace(from, &to))
    }

    /// What `?` says in the patches pane of the mark after the status of
    /// each patch's revision, while the pane has the column of the
    /// statuses: what `✓`, `✗` and `↻` say, as the Phabricator line says
    /// it, and what no mark says; reading, that the `✓` at the end of a
    /// patch's line says something else.
    fn sync_help(&self) -> Option<String> {
        if Self::status_col(&self.statuses_said()) == (0, 0) {
            return None;
        }
        let mut said = "After the letter in brackets, the status of a patch's revision on Phabricator, ✓ says that Phabricator has this exact version of the patch, as the Phabricator line over the patch's message says in sync: the revision's latest diff does what the patch does, its title and summary are those a submit sends, and a submit would not change its parent. ✗ says that the diff, the title or summary, or the parent differs; the line says which. ↻ says that a submit changed the revision since it was last fetched, so that what stacked shows of it is from before that submit: Fetch the latest from Phabricator to see it as it is now. A revision a submit made has ↻ with no letter, until it is fetched. With no mark after the letter, the revision is not read and compared yet, or Phabricator does not have it.".to_string();
        if self.reading {
            said += " In the reading mode, the ✓ at the end of a patch's line says something else: all of the patch's lines are read.";
        }
        Some(said)
    }

    /// Where the arrows go from the middle.
    fn arrows_help(&self) -> String {
        if self.compact_drawn() {
            let mut keys = format!(
                "Press ↑↓ (pgup pgdn home end) to move; ← → to scroll the old side, both or the new side (now {})",
                self.compact.scroll.name()
            );
            keys += ", and past them, ← for the patches";
            if self.subject_change().is_some() {
                keys += if self.notes_shown() {
                    ", → for the comments"
                } else {
                    ", → to show the comments"
                };
            }
            return format!("{keys}.");
        }
        let mut keys = "Press ↑↓ (pgup pgdn home end) to move".to_string();
        // The middle split in two: ← → from one half to the other first.
        let halves = self.halves_drawn();
        keys += match (halves && self.in_right(), self.list.shown()) {
            (true, _) => ", ← for the left half",
            (false, true) => ", ← for the patches",
            (false, false) => ", ← to show the patches",
        };
        if halves && !self.in_right() {
            keys += ", → for the right half";
        } else if self.subject_change().is_some() {
            keys += if self.notes_shown() {
                ", → for the comments"
            } else {
                ", → to show the comments"
            };
        }
        format!("{keys}.")
    }

    /// What the help says of the view of the code, when it is more than one
    /// column: the middle too narrow for it, that the code is unified
    /// meanwhile, and how the room is made; split in two, what each half
    /// has of its own. A stack has no sides, nor halves.
    fn view_help(&self) -> Option<String> {
        if self.no_patch() || !self.layout.wide() {
            return None;
        }
        if !self.sides_fit() {
            return Some(format!(
                "The middle is under {} columns, too narrow for {}: the code is unified until the middle has room. Press 1 and pick the view again to make the room.",
                self.cfg.view.split_width,
                self.layout.named()
            ));
        }
        (self.layout == Layout::Halves).then(|| HALVES.to_string())
    }

    /// History…'s keys: ↑↓ in the pane the cursor is in, ← → from one to
    /// the other, enter on a record goes to it; esc leaves. The stack diff
    /// is only to look at: nothing is edited, nor asked, from it.
    fn history_key(&mut self, k: KeyEvent) {
        match (self.hist_focus, k.code) {
            (_, KeyCode::Esc) => self.screen = Screen::Main,
            (HistFocus::List, KeyCode::Right) => {
                if self.hist_entry().is_some() {
                    self.hist_focus = HistFocus::Diff;
                }
            }
            (HistFocus::List, _) => {
                let was = self.pick;
                self.list_key(k);
                if self.pick != was {
                    self.hist_another();
                }
            }
            (HistFocus::Diff, KeyCode::Left) => self.hist_focus = HistFocus::List,
            (HistFocus::Diff, KeyCode::Enter) => {
                self.status =
                    "the stack diff is only to look at: esc leaves the history, to edit or comment"
                        .into();
            }
            (HistFocus::Diff, code) => {
                let last = self.hist_rows.len().saturating_sub(1);
                self.hist_cursor = match code {
                    KeyCode::Down => (self.hist_cursor + 1).min(last),
                    KeyCode::Up => self.hist_cursor.saturating_sub(1),
                    KeyCode::PageDown => (self.hist_cursor + self.page()).min(last),
                    KeyCode::PageUp => self.hist_cursor.saturating_sub(self.page()),
                    KeyCode::Home => 0,
                    KeyCode::End => last,
                    _ => self.hist_cursor,
                };
            }
        }
    }

    /// Another record of History… picked, by the arrows or by a click: its
    /// stack diff from its first line, with no line of the record before
    /// to keep.
    fn hist_another(&mut self) {
        (self.hist_cursor, self.hist_top) = (0, 0);
        (self.hist_keep, self.hist_line) = (None, None);
    }

    /// The record History…'s cursor is on.
    pub fn hist_entry(&self) -> Option<Entry> {
        self.history().get(self.pick).cloned()
    }

    /// The lists: the tree, the stacks, the runs, the versions, the
    /// history.
    fn list_key(&mut self, k: KeyEvent) {
        let last = self.picks().saturating_sub(1);
        match k.code {
            KeyCode::Down => self.pick = (self.pick + 1).min(last),
            KeyCode::Up => self.pick = self.pick.saturating_sub(1),
            KeyCode::PageDown => self.pick = (self.pick + self.page()).min(last),
            KeyCode::PageUp => self.pick = self.pick.saturating_sub(self.page()),
            KeyCode::Home => self.pick = 0,
            KeyCode::End => self.pick = last,
            KeyCode::Enter => self.choose(),
            KeyCode::Esc | KeyCode::Left => self.screen = Screen::Main,
            _ => {}
        }
        if self.screen == Screen::History {
            self.hist_rev = self.history().get(self.pick).map(|e| e.rev);
        }
    }

    fn transcript_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Up => self.scroll += 1,
            KeyCode::Down => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::PageUp => self.scroll += self.page(),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(self.page()),
            KeyCode::Home => self.scroll = usize::MAX / 2,
            KeyCode::End => self.scroll = 0,
            KeyCode::Esc | KeyCode::Left => self.screen = Screen::Runs,
            _ => {}
        }
        self.keep_transcript();
    }

    fn text_key(&mut self, k: KeyEvent) {
        let page = self.page();
        let Some(t) = self.text.as_mut() else {
            self.screen = Screen::Main;
            return;
        };
        let last = t.lines.len().saturating_sub(1);
        match k.code {
            KeyCode::Down => t.scroll = (t.scroll + 1).min(last),
            KeyCode::Up => t.scroll = t.scroll.saturating_sub(1),
            KeyCode::PageDown => t.scroll = (t.scroll + page).min(last),
            KeyCode::PageUp => t.scroll = t.scroll.saturating_sub(page),
            KeyCode::Home => t.scroll = 0,
            KeyCode::End => t.scroll = last,
            KeyCode::Esc | KeyCode::Left => self.screen = t.back,
            _ => {}
        }
    }

    fn menu_key(&mut self, mut m: Menu, k: KeyEvent) -> Effect {
        match k.code {
            KeyCode::Down => m.step(true),
            KeyCode::Up => m.step(false),
            KeyCode::Home => {
                m.sel = m.items.len() - 1;
                m.step(true);
            }
            KeyCode::End => {
                m.sel = 0;
                m.step(false);
            }
            // On an item with choices, another one picked in the dropdown
            // the menu is on, and kept; none past either end.
            KeyCode::Left | KeyCode::Right => {
                if let Some((of, pick)) = m
                    .dropdown_mut()
                    .and_then(|c| c.step(k.code == KeyCode::Right))
                {
                    self.picked_choice(of, pick);
                }
            }
            // On an item with more than one dropdown, the next one, or the
            // one before, round past either end: ← → pick in it.
            KeyCode::Tab | KeyCode::BackTab => {
                let n = m.chosen().map_or(0, |i| i.choices.len());
                if n > 1 {
                    let at = m.choice.min(n - 1);
                    m.choice = if k.code == KeyCode::Tab {
                        (at + 1) % n
                    } else {
                        (at + n - 1) % n
                    };
                }
            }
            KeyCode::Esc | KeyCode::Char(' ') => {
                // A comment written stays being written.
                if let Some(e) = self.pending.take() {
                    self.mode = Mode::Edit(Box::new(e));
                }
                return Effect::None;
            }
            // On the review's rows picking whether the comments that asked
            // close, and whether HEAD follows the stack: the other pick,
            // round past the last, the menu staying.
            KeyCode::Enter
                if m.chosen()
                    .is_some_and(|i| matches!(i.action, Action::AskingAll | Action::HeadSync)) =>
            {
                if let Some((of, pick)) = m
                    .items
                    .get_mut(m.sel)
                    .and_then(|i| i.choices.first_mut())
                    .map(|c| c.cycle())
                {
                    self.picked_choice(of, pick);
                }
            }
            // On a tool the agent could not use, its state or its rule
            // picked, or on an answer made on the stack before the change,
            // its mark: the menu again as it is now, its box checked, the
            // cursor where it was, or on its state once its rule changed.
            KeyCode::Enter
                if m.chosen().is_some_and(|i| {
                    matches!(
                        i.action,
                        Action::ToolState(..) | Action::ToolRule(..) | Action::MarkAnswer(..)
                    )
                }) =>
            {
                let action = m
                    .chosen()
                    .map(|i| i.action.clone())
                    .unwrap_or(Action::Cancel);
                self.perform(action.clone());
                let mut again = self.main_menu();
                let at = again
                    .items
                    .iter()
                    .position(|i| i.action == action)
                    .or_else(|| again.items.iter().position(|i| i.check == Some(true)));
                again.sel = at.unwrap_or(again.sel);
                again.at = m.at;
                m = again;
            }
            KeyCode::Enter => {
                return match m.chosen() {
                    Some(item) => {
                        // An ask goes with the model and at the effort its
                        // dropdowns pick.
                        (self.at_model, self.at_effort) = (item.model(), item.effort());
                        let e = self.perform(item.doing());
                        (self.at_model, self.at_effort) = (None, None);
                        // The same menu built again, a box checked in it: it
                        // stays where it was drawn.
                        if let Mode::Menu(again) = &mut self.mode
                            && again.title == m.title
                        {
                            again.at = m.at;
                        }
                        e
                    }
                    None => Effect::None,
                };
            }
            _ => {}
        }
        self.mode = Mode::Menu(m);
        Effect::None
    }

    fn edit_key(&mut self, mut e: Edit, k: KeyEvent) -> Effect {
        let changed = match e.ed.key(k) {
            Op::Stay => {
                self.mode = Mode::Edit(Box::new(e));
                return Effect::None;
            }
            Op::Close => false,
            Op::Done(_) => true,
        };
        // A reference attached or detached: changed too.
        let changed =
            changed || (self.attachable(&e.target) && e.attached != self.attached_of(&e.target));
        // Esc asks what to do with what is written, changed or not: it may
        // be saved and sent as it is. Not with nothing written, as nothing
        // would be saved; nor with nothing changed, if the agent cannot be
        // asked from it.
        let send = self.can_send_target(&e.target);
        let w = self.read_only().is_none();
        let ask = send && w;
        // A mention naming no reference attached: the agent is not asked
        // until it does.
        let broken = e.ed.broken();
        let named = broken.is_empty();
        let note = self.read_only().map(String::from).or_else(|| {
            (!named).then(|| format!("{} names no reference attached: attach one, or write it otherwise, to ask the agent", broken.join(", ")))
        });
        let refs: Vec<Item> = match self.attachable(&e.target) {
            true if e.attached.is_empty() => {
                vec![Item::new("Attach a reference…", Action::AttachRef)]
            }
            true => vec![
                Item::new("Attach a reference…", Action::AttachRef),
                Item::new("Detach a reference…", Action::DetachRef),
            ],
            false => vec![],
        };
        if self.nothing_written(&e) || !(changed || ask) {
            self.settle_edit(&e, false);
            return Effect::None;
        }
        // Left as it was, nothing is saved nor thrown away: it is asked as
        // it is, or left so. Changed, a comment written again throws away
        // the changes alone.
        let again = matches!(e.target, Target::Edit { .. } | Target::Turn { .. });
        let rest = [
            Item::line(),
            match (changed, again) {
                (false, _) => Item::new("Leave it as it is", Action::LeaveAsItIs),
                (true, true) => Item::new("Throw the changes away", Action::ThrowChanges),
                (true, false) => Item::new("Throw it away", Action::ThrowAway),
            },
            Item::new("Keep writing", Action::KeepWriting),
        ];
        // The ask dialog: changed, it saves the comment first, then asks
        // about it; left as it was, it asks about it as it is.
        let asking = Item::new("Ask agent…", Action::AskAgent(AskOf::Written { changed }))
            .when(named && (w || !changed));
        if self.answer_only(&e.target) {
            let mut items = vec![];
            if send {
                items.push(Item {
                    label: "Ask agent, answer only…".into(),
                    ..asking
                });
            }
            if changed {
                items.push(Item::new("Save it", Action::Save));
            }
            items.extend(refs);
            items.extend(rest);
            self.pending = Some(e);
            self.mode = Mode::Menu(Menu::new("the question", items, note));
            return Effect::None;
        }
        let mut items = vec![];
        if changed {
            items.push(Item::new("Save it", Action::Save));
        }
        if send {
            items.push(asking);
        }
        items.extend(refs);
        items.extend(rest);
        self.pending = Some(e);
        self.mode = Mode::Menu(Menu::new("the comment", items, note));
        Effect::None
    }

    /// What Esc does in the editor `e`, as `edit_key` decides it: changed,
    /// it asks whether to save, send or throw away; left as it was, whether
    /// to send it as it is; else it closes the editor.
    fn esc_does(&self, e: &Edit) -> &'static str {
        let ask = self.can_send_target(&e.target) && self.read_only().is_none();
        match (self.nothing_written(e), e.ed.modified(), ask) {
            (false, true, true) => "esc: save, send or throw away",
            (false, true, false) => "esc: save or throw away",
            (false, false, true) => "esc: send as it is, or leave it",
            _ => "esc: close",
        }
    }

    /// Whether the editor `e` holds nothing that saving it would keep: no
    /// text, or, as the conversation is rewound, only the lines stacked
    /// wrote.
    fn nothing_written(&self, e: &Edit) -> bool {
        let text = e.ed.text();
        if let Target::Rewind { change, id, from } = &e.target
            && let Some(n) = self.db.note(change, id)
        {
            return without_written(&text, &rewind_written(&n.text, *from)).is_empty();
        }
        text.trim().is_empty()
    }

    /// The turns of a comment that the editor writes again, so that its
    /// rows do not show them too: the comment's id, then from which turn,
    /// to the one after the last.
    fn written_turns(&self) -> Option<(String, (usize, usize))> {
        match &self.writing()?.target {
            Target::Edit { change, id } => {
                let k = last_mine_at(&self.db.note(change, id)?.text)?;
                Some((id.clone(), (k, k + 1)))
            }
            Target::Turn { id, turn, .. } => Some((id.clone(), (*turn, *turn + 1))),
            Target::Rewind { id, from, .. } => Some((id.clone(), (*from, usize::MAX))),
            _ => None,
        }
    }

    /// Whether a comment written for `t` can be sent once saved: not while
    /// claude works on the thread; a turn written again, if the last word
    /// is yours, as it is for asking. Not in a review, as what is written
    /// there goes back to the agent with the work.
    fn can_send_target(&self, t: &Target) -> bool {
        if self.screen == Screen::Review {
            return false;
        }
        match t {
            // Rewound, the last word is yours.
            Target::Reply { change, id }
            | Target::Edit { change, id }
            | Target::Rewind { change, id, .. } => {
                !self.busy().contains_key(&(change.clone(), id.clone()))
            }
            Target::Turn { change, id, .. } => {
                !self.busy().contains_key(&(change.clone(), id.clone()))
                    && self.db.note(change, id).is_some_and(ask::sendable)
            }
            _ => true,
        }
    }

    /// Whether what is written for `t` may only be asked to answer: a
    /// question on the history, or a turn of one.
    fn answer_only(&self, t: &Target) -> bool {
        match t {
            Target::About(_) => true,
            Target::Reply { change, id }
            | Target::Edit { change, id }
            | Target::Turn { change, id, .. }
            | Target::Rewind { change, id, .. } => {
                self.db.note(change, id).is_some_and(|n| n.about.is_some())
            }
            _ => false,
        }
    }

    /// What the turn `t` writes again says now: what you said last, or the
    /// turn it is; the references it attaches left out, as it keeps them.
    fn mine_of(&self, t: &Target) -> Option<String> {
        let body = match t {
            Target::Edit { change, id } => last_mine(&self.db.note(change, id)?.text),
            Target::Turn { change, id, turn } => all_turns(&self.db.note(change, id)?.text)
                .into_iter()
                .nth(*turn)
                .filter(|t| !t.deleted)
                .map(|t| t.body),
            _ => None,
        };
        body.map(|b| crate::refs::split(&b).0)
    }

    /// Opens what you said last on comment (change, id) in an editor in
    /// `pane`, to write it again or add to it.
    fn edit_mine(&mut self, change: String, id: String, pane: Focus) {
        self.write_again(Target::Edit { change, id }, pane);
    }

    /// Opens the turn of a comment `t` writes again in an editor in `pane`,
    /// as `write` does: not while the agent works on it, off its queue
    /// meanwhile.
    fn write_again(&mut self, t: Target, pane: Focus) {
        let Some(text) = self.mine_of(&t) else { return };
        self.write(t, pane, &text);
    }

    /// Once a comment is written on, or not: taken off the agent's queue
    /// for it, it goes back on as it was, or with a reply `changed` it; a
    /// turn written again waits to be asked again.
    fn settle_edit(&mut self, e: &Edit, changed: bool) {
        let (
            Target::Reply { change, id }
            | Target::Edit { change, id }
            | Target::Turn { change, id, .. }
            | Target::Rewind { change, id, .. },
            Some(q),
        ) = (&e.target, &e.held)
        else {
            return;
        };
        let reply = matches!(e.target, Target::Reply { .. });
        if changed && !reply {
            self.status = "edited: off the agent's queue, until you ask again".into();
            return;
        }
        match ask::requeue(&self.path, change, id, q.clone()) {
            Ok(()) if changed => {
                self.status = format!(
                    "your reply is added: back on the agent's queue ({})",
                    q.said()
                )
            }
            Ok(()) => self.status = format!("as it was: back on the agent's queue ({})", q.said()),
            Err(err) => self.status = err.0,
        }
        self.reload();
        self.launch();
    }

    /// A key while HEAD is being moved: ↑↓ place it, past the places below
    /// its last commit marked `!`, and only Enter moves the checkout, once
    /// the mode is left; Esc leaves it where it was.
    fn head_key(&mut self, to: usize, k: KeyEvent) {
        let last = self.patch_count();
        let low = self.head_here().map_or(0, crate::head::Head::locked);
        let to = match k.code {
            KeyCode::Down => (to + 1).min(last),
            KeyCode::Up => to.saturating_sub(1).max(low),
            KeyCode::Home => low,
            KeyCode::End => last,
            KeyCode::Esc => return,
            KeyCode::Enter => return self.move_head(to),
            _ => to,
        };
        self.mode = Mode::MovingHead { to };
    }

    /// HEAD of the checkout stacked runs in moved to the current stack with
    /// its first `n` patches, away from the screen: detached there, the
    /// status line saying what came of it.
    fn move_head(&mut self, n: usize) {
        self.move_head_after(n, String::new());
    }

    /// As `move_head`, the status line saying `said` first.
    fn move_head_after(&mut self, n: usize, said: String) {
        if !self.head_to_move() {
            self.status = format!("{said}HEAD is being moved already");
            return;
        }
        self.head_moves(n, said);
    }

    /// HEAD of the checkout about to be moved: moving from now on, as the
    /// bar says; false if it is being moved already.
    pub(super) fn head_to_move(&mut self) -> bool {
        if self.bg.doing.contains(&MOVING_HEAD) {
            return false;
        }
        self.bg.doing.push(MOVING_HEAD);
        true
    }

    /// HEAD moved, once `head_to_move` said it may be, as `move_head_after`
    /// moves it.
    pub(super) fn head_moves(&mut self, n: usize, said: String) {
        self.status = format!(
            "{said}moving HEAD to {}…",
            crate::head::place(&self.stack, n)
        );
        let (path, name, here) = (self.path.clone(), self.stack.clone(), self.checkout.clone());
        self.spawn(move || {
            Done::Said(
                MOVING_HEAD,
                format!(
                    "{said}{}",
                    crate::head::move_to(&path, &name, &here, n).unwrap_or_else(|e| e.0)
                ),
            )
        });
    }

    /// HEAD following the stack to its top as a review closes, once
    /// `head_to_move` said it may be: from `seen`, the commit it was seen
    /// in sync with the stack at (`head::follow`).
    pub(super) fn head_follows(&mut self, said: String, seen: String) {
        self.status = format!(
            "{said}moving HEAD to {}…",
            crate::head::place(&self.stack, self.patch_count())
        );
        let (path, name, here) = (self.path.clone(), self.stack.clone(), self.checkout.clone());
        self.spawn(move || {
            Done::Said(
                MOVING_HEAD,
                format!(
                    "{said}{}",
                    crate::head::follow(&path, &name, &here, &seen).unwrap_or_else(|e| e.0)
                ),
            )
        });
    }

    fn moving_key(&mut self, from: usize, mut to: usize, k: KeyEvent) {
        let last = self.patch_count().saturating_sub(1);
        match k.code {
            KeyCode::Down => to = (to + 1).min(last),
            KeyCode::Up => to = to.saturating_sub(1),
            KeyCode::Home => to = 0,
            KeyCode::End => to = last,
            KeyCode::Esc => return,
            KeyCode::Enter if to == from => return,
            KeyCode::Enter => {
                // Taken by the agent meanwhile: no place would do.
                if let Some(why) = self.by_hand() {
                    self.status = why;
                    return;
                }
                // Refused as it would change a patch that should not change:
                // the dialog asks, and puts it there once accept is typed.
                if self.move_patch_to(from, to) || matches!(self.mode, Mode::Protected(_)) {
                    return;
                }
                // Refused, and the status line says why: it can go elsewhere.
            }
            _ => {}
        }
        self.mode = Mode::Moving { from, to };
    }

    /// The patch picked up at `from` put down at `to`, as what is being
    /// done (`again`): whether it moved there, the cursor following it.
    fn move_patch_to(&mut self, from: usize, to: usize) -> bool {
        let name = self.stack.clone();
        let was = self.again.replace(Again::Move { from, to });
        let moved = self
            .edit(|db| {
                ops::by_hand(db, &name)?;
                ops::move_patch(db, &name, from, to)
            })
            .is_some();
        self.again = was;
        if moved {
            self.sel = to;
        }
        moved
    }

    /// What the agent writes, read in place, folded once the agent is done
    /// with its comment, for the keys to be the screen's again; and said,
    /// what it brought too when that waits for your review (what landed
    /// says so after). Read from the help, it is folded there, for the
    /// help to go back to the screen.
    fn fold_done(&mut self) {
        let busy = self.busy();
        let done = |m: &Mode| match m {
            Mode::Stream { change, id, .. }
                if !busy.contains_key(&(change.clone(), id.clone())) =>
            {
                Some((change.clone(), id.clone()))
            }
            _ => None,
        };
        let at = match &mut self.mode {
            Mode::Help { back, .. } => {
                let at = done(back);
                if at.is_some() {
                    **back = Mode::Normal;
                }
                at
            }
            m => {
                let at = done(m);
                if at.is_some() {
                    *m = Mode::Normal;
                }
                at
            }
        };
        let Some((change, id)) = at else { return };
        // Nothing brought back, its work waits all the same while the
        // comment is still open.
        let empty = self.db.live_runs().into_iter().any(|r| {
            r.held.as_ref().is_some_and(crate::held::Held::is_empty)
                && crate::held::waiting(&self.db, r)
                && crate::held::asking_of(r)
                    .iter()
                    .any(|(c, i)| *c == change && *i == id)
        });
        self.status = match crate::held::reply_waiting(&self.db, &change, &id) {
            Some(_) => "the agent is done: what it brought waits for your review".into(),
            None if empty => "the agent is done, and brought nothing back: its work waits for your review all the same, to close this comment or keep it open".into(),
            None => "the agent is done: what it wrote is folded".into(),
        };
    }

    fn stream_key(&mut self, change: String, id: String, mut up: usize, k: KeyEvent) {
        let page = (self.body_h / 2).max(5);
        match k.code {
            KeyCode::Esc => return,
            KeyCode::Up => up += 1,
            KeyCode::Down => up = up.saturating_sub(1),
            KeyCode::PageUp => up += page,
            KeyCode::PageDown => up = up.saturating_sub(page),
            KeyCode::Home => up = usize::MAX / 4,
            KeyCode::End => up = 0,
            _ => {}
        }
        // No further up than its start.
        if let Some((_, run)) = self.busy().get(&(change.clone(), id.clone())) {
            let all = ask::tail(&self.db, run, usize::MAX).len();
            up = up.min(all.saturating_sub(page));
        }
        self.mode = Mode::Stream { change, id, up };
    }

    /// Reply `k` that run `run` holds, said: `the agent's reply`, `ann's
    /// edit`.
    fn reply_said(&self, run: &str, k: usize) -> String {
        self.db
            .run(run)
            .and_then(|r| r.held.as_ref())
            .and_then(|h| h.replies.get(k))
            .map_or("the agent's reply".into(), |rp| rp.said())
    }

    /// Whether `?` says what can be done where the cursor is: not on the
    /// main screen without a stack, where there is nothing to do but what
    /// the menu has.
    fn helps(&self) -> bool {
        !(self.screen == Screen::Main && self.current().is_none())
    }

    /// The open comments of the stack Close all closes, its own and its
    /// patches', and how many it leaves open: those with the agent, or
    /// whose reply waits for your review, as one comment is closed only
    /// once neither is so.
    fn closable(&self) -> (Vec<Note>, usize) {
        let (busy, held) = (self.busy(), self.held_replies());
        let (mut free, mut kept) = (Vec::new(), 0);
        for n in self.db.stack_notes(&self.stack) {
            let key = (n.change.clone(), n.id.clone());
            if busy.contains_key(&key) || held.contains_key(&key) {
                kept += 1;
            } else {
                free.push(n.clone());
            }
        }
        (free, kept)
    }

    /// The comments listed in the comments pane, of the stack's or the
    /// patch's: what Send all sends, the sendable ones.
    fn listed_sendable(&self, way: Way) -> Vec<(String, String)> {
        let busy = self.busy();
        let held = self.held_replies();
        self.notes()
            .iter()
            .filter_map(|(_, id)| self.db.note(&self.subject_change()?, id))
            .filter(|n| ask::sendable(n) && !busy.contains_key(&(n.change.clone(), n.id.clone())))
            .filter(|n| !held.contains_key(&(n.change.clone(), n.id.clone())))
            // A build and test, and a try push, of the stack or a patch as
            // a whole.
            .filter(|n| ask::fits_way(&self.db, n, way))
            // On the history: asked about to answer only.
            .filter(|n| way == Way::Answer || n.about.is_none())
            .map(|n| (n.change.clone(), n.id.clone()))
            .collect()
    }

    /// The items for the menu's end, everywhere: undo, redo, the view, the
    /// runs, quit. But on the review of a submit, whose menu sends it or
    /// not, and has the view of its code (`submit_items`), alone.
    fn common(&self, items: &mut Vec<Item>) {
        if self.on_submit() {
            return;
        }
        let h = self.by_hand().is_none();
        items.push(Item::line());
        // Nothing is edited from History…, nor from a review, nor from what
        // a submit sends, nor from why Move HEAD does not move HEAD, only
        // looked at.
        let edits = !matches!(
            self.screen,
            Screen::History | Screen::Review | Screen::HeadWhy | Screen::Configure
        ) && !self.on_submit();
        if edits && (self.current().is_some() || self.db.names().contains(&self.stack.as_str())) {
            if let Some((_, op)) = self.db.undo_target(&self.stack) {
                items.push(Item::new(format!("Undo: {op}"), Action::Undo).when(h));
            }
            if let Some((_, op)) = self.db.redo_target(&self.stack) {
                items.push(Item::new(format!("Redo: {op}"), Action::Redo).when(h));
            }
        }
        if self.current().is_some() && self.screen != Screen::Search {
            items.push(Item::new("Search…", Action::Search));
        }
        if self.db.has_runs() {
            let label = match self.running() {
                0 => "Runs…".to_string(),
                n => format!("Runs… (agent ●{n})"),
            };
            items.push(Item::new(label, Action::Runs));
        }
        // The settings, everywhere, as the button `< stacked >` has them;
        // but on their own screen.
        if self.screen != Screen::Configure {
            items.push(Item::new("Configure…", Action::Configure));
        }
        items.push(Item::line());
        items.push(Item::new("Quit", Action::Quit));
    }

    /// Where a file of a patch is edited by hand, as radio buttons: a copy
    /// of it alone, this checkout, or the stack's own worktree. This
    /// checkout grayed while Move HEAD would not move HEAD, or a commit is
    /// marked `!` (`here_edits_why`).
    fn edit_choices(&self) -> Choices {
        let pwd = match self.here_edits_why() {
            None => {
                "this checkout, moved to the patch for the edit, then back where it was".to_string()
            }
            Some(why) => format!(
                "this checkout, moved to the patch for the edit, then back where it was: grayed, as {why}"
            ),
        };
        let list = vec![
            Choice::new(
                "tmp",
                "tmp/file",
                "a copy of the file alone, in a temporary folder",
                None,
            ),
            Choice::new("pwd", "pwd", pwd, None).when(self.here_edits_why().is_none()),
            Choice::new(
                "worktree",
                format!(".stacked/{}/user", self.stack),
                format!(
                    "the stack's own worktree, .stacked/{}/user in its repository, kept between edits",
                    self.stack
                ),
                None,
            ),
        ];
        Choices::new("edit", "where", list, self.db.choice(&self.stack, "edit"))
    }

    /// The effort an ask goes at, as a dropdown drawn as one, `Effort
    /// [high]`: the effort `at`, that of what was asked before, if given;
    /// else the one the ask dialog opens with (`agent.ask_effort`), if set;
    /// else high. What is picked in it is the item's alone: no other ask
    /// starts at it.
    fn effort_choices(&self, at: Option<Effort>) -> Choices {
        let list = Effort::ALL
            .iter()
            .map(|e| {
                Choice::new(
                    e.name(),
                    e.name(),
                    format!("claude's --effort {}", e.name()),
                    None,
                )
            })
            .collect();
        let at = at.or(self.cfg.agent.ask_effort).unwrap_or_default();
        Choices {
            named: Some("Effort"),
            ..Choices::new(EFFORT, "effort", list, Some(at.name()))
        }
    }

    /// The model an ask goes with, as a dropdown drawn as one, `Model
    /// [claude-opus-5-5]`: the model of id `at`, that of what was asked
    /// before, if given and in the list; else the one the ask dialog opens
    /// with (`agent.ask_model`), if set; else the strongest. What is picked in
    /// it is the item's alone: no other ask starts with it.
    fn model_choices(&self, at: Option<&str>) -> Choices {
        let list = Model::ALL
            .iter()
            .map(|m| Choice::new(m.id(), m.id(), format!("claude's --model {}", m.id()), None))
            .collect();
        let at = at
            .and_then(Model::parse)
            .or(self.cfg.agent.ask_model)
            .unwrap_or(Model::STRONGEST);
        Choices {
            named: Some("Model"),
            ..Choices::new(MODEL, "model", list, Some(at.id()))
        }
    }

    /// Where a comment is written, as radio buttons: here, in an editor in
    /// place (`here`), or in $EDITOR (`editor`).
    fn write_choices(&self, here: Action, editor: Action) -> Choices {
        let list = vec![
            Choice::new(
                "here",
                "here",
                "in an editor in place, where it will show",
                Some(here),
            ),
            Choice::new(
                "editor",
                "in $EDITOR",
                "in $EDITOR, a file of its own",
                Some(editor),
            ),
        ];
        Choices::new("write", "where", list, self.db.choice(&self.stack, "write"))
    }

    /// Where this stack's files are edited by hand, as its menus picked.
    fn edit_place(&self) -> ops::Place {
        ops::Place::named(
            self.db.choice(&self.stack, "edit").unwrap_or("tmp"),
            &self.checkout,
        )
    }

    /// `pick`, kept for this stack as its choice of `of`.
    fn pick_choice(&mut self, of: &str, pick: &str) {
        let name = self.stack.clone();
        self.edit(|db| db.set_choice(&name, of, pick));
    }

    /// A choice picked in a menu: kept for the stack; but the review's own
    /// rows, not kept for the stack: the comments that asked marked so in
    /// the review, and whether HEAD follows the stack kept for the review;
    /// and the model and the effort, kept nowhere, the item's alone.
    fn picked_choice(&mut self, of: &str, pick: &str) {
        match of {
            "asking" => self.mark_all_asking(pick == "close"),
            "head" => self.head_stays(pick == "stay"),
            // A setting's value, written once Enter does the item.
            EFFORT | MODEL | configure::SETTING => {}
            _ => self.pick_choice(of, pick),
        }
    }

    /// Whether the screen is the review of what a submit to Phabricator
    /// sends.
    fn on_submit(&self) -> bool {
        #[cfg(feature = "moz-phab")]
        {
            self.screen == Screen::Submit
        }
        #[cfg(not(feature = "moz-phab"))]
        {
            false
        }
    }

    /// All that can be done where the cursor is, then the menu's end.
    pub fn main_menu(&self) -> Menu {
        let w = self.read_only().is_none();
        // Edited by hand: not while the agent changes the stack.
        let hands = self.by_hand();
        let h = hands.is_none();
        let n = self.patch_count();
        let mut title = self.stack.clone();
        let mut items = Vec::new();
        // Why the items about Phabricator of the Phabricator line's menu
        // are grayed, if any is: HEAD holding the submit back, or a reason
        // of its own; what differs from its revision.
        let mut phab_why: Vec<String> = Vec::new();
        // What the menu says of the messages its item wraps, if it has one.
        let mut wraps: Option<String> = None;
        // Why the stack's lint is grayed, but for what edits by hand say.
        let mut lint_why: Option<String> = None;
        // Why a tool the agent could not use is not offered from now on.
        let mut tool_why: Option<String> = None;
        // Why Reconcile with HEAD is grayed, if it is.
        let mut reconcile_why: Option<String> = None;
        // Why a setting's item of the Configure screen is grayed, if one is.
        let mut setting_why: Option<String> = None;
        match (self.screen, self.focus) {
            // The cell the cursor is on: what sets it, and takes it out of its
            // file; or its test.
            (Screen::Configure, _) => {
                (title, setting_why) = self.setting_items(&mut items);
            }
            // What landed, to review; the comments open, to go to.
            (Screen::Main, _) if self.on_banner => {
                title = "what waits on you".into();
                self.banner_items(&mut items);
            }
            (Screen::Review, _) => {
                title = "this part of what landed".into();
                self.review_items(&mut items);
                if items.iter().any(|i| {
                    matches!(
                        i.action,
                        Action::ToolState(_, crate::refusals::Allow::Always)
                    ) && !i.enabled
                }) {
                    tool_why = self
                        .tool_local()
                        .err()
                        .map(|why| format!("Allowed from now on is not offered: {why}."));
                }
            }
            // HEAD's row: Move HEAD, which says why, and what you can do, when
            // it would not move HEAD.
            (Screen::Main, Focus::List) if self.on_head() => {
                title = self
                    .head_here()
                    .map_or("HEAD".into(), |h| format!("HEAD {}", h.on()));
                items.push(Item::new("Comment on this commit…", Action::CommentHead));
                items.push(Item::new("Move HEAD…", Action::MoveHead(None)));
                items.push(
                    Item::new("Reconcile with HEAD", Action::Reconcile)
                        .when(self.reconcile_why().is_none()),
                );
                reconcile_why = self.reconcile_why();
                // One waiting its turn: dropped from the queue.
                items.extend(self.reconcile_drop_item());
            }
            (Screen::Main, Focus::List) if self.on_stack => {
                title = format!("the stack {}", self.stack);
                if self.current().is_some() {
                    items.push(Item::new("Comment on the stack…", Action::CommentStack));
                    self.send_all_items(&mut items, true);
                    items.push(Item::new(FILTER, Action::ShowMenu));
                    items.push(
                        Item::new("Close all comments…", Action::AskCloseAll)
                            .when(!self.closable().0.is_empty()),
                    );
                    items.push(Item::line());
                    items.push(
                        Item::new("Edit the stack as a list in $EDITOR", Action::EditList)
                            .when(h && n > 0),
                    );
                    let label = |k: usize, w: usize| {
                        format!(
                            "Wrap the long lines of {k} {} at {w} columns",
                            if k == 1 { "message" } else { "messages" }
                        )
                    };
                    if let Some((item, said)) = self.wrap_item(0..n, label) {
                        items.push(item);
                        wraps = Some(said);
                    }
                    let (item, why) = self.lint_item();
                    items.push(item);
                    lint_why = why;
                    // The stack's lint job waiting its turn: dropped from the
                    // queue.
                    let waiting = crate::lint::pending(&self.db, &self.stack)
                        .filter(|r| crate::lint::step_of(r) == Some(crate::lint::Step::Waiting));
                    items.extend(waiting.and_then(|r| self.lint_stop_item(&r.id)));
                    items.push(Item::new("Tree of edits…", Action::Tree));
                    items.push(Item::new("History…", Action::History));
                    if self.head_here().is_some() {
                        items.push(Item::new("Move HEAD…", Action::MoveHead(None)));
                    }
                    // Every item of the stack about Phabricator, in a menu of
                    // its own (`phab_menus`): its pull, the drop of its pull
                    // waiting its turn, and the fetch.
                    self.phab_entry(&mut items, PhabOf::Stack);
                    items.push(Item::line());
                }
                if self.db.stacks().iter().any(|s| s.name != self.stack) {
                    items.push(Item::new("Switch stack…", Action::Stacks));
                }
                // No stack here: the ways to make one, at once; else in a
                // menu of their own.
                if self.current().is_none() {
                    title = "a new stack".into();
                    self.new_stack_items(&mut items);
                } else {
                    items.push(Item::new("New stack…", Action::NewStack));
                }
                if self.current().is_some() {
                    items.push(Item::new("Delete this stack…", Action::AskDeleteStack).when(h));
                }
            }
            (Screen::Main, Focus::List) if n > 0 => {
                title = self.patch_title();
                items.push(Item::new("Read this patch", Action::Open));
                items.push(Item::new("Comment on this patch…", Action::CommentPatch));
                // Its choices counted on this patch's comments, which the
                // middle shows.
                items.push(Item::new(FILTER, Action::ShowMenu));
                items.push(Item::new("Move this patch…", Action::MovePatch).when(h && n > 1));
                if self.head_here().is_some() {
                    items.push(Item::new("Move HEAD…", Action::MoveHead(Some(self.sel))));
                }
                // Its commit marked: its message, and every other marked,
                // taken into the stack.
                if self.mark_here().is_some() {
                    items.push(
                        Item::new("Reconcile with HEAD", Action::Reconcile)
                            .when(self.reconcile_why().is_none()),
                    );
                    reconcile_why = self.reconcile_why();
                    items.extend(self.reconcile_drop_item());
                }
                items.push(Item::new("Edit this patch in $EDITOR", Action::EditPatch).when(h));
                if let Some((item, said)) = self.wrap_item([self.sel], |_, w| {
                    format!("Wrap the long lines of this patch's message at {w} columns")
                }) {
                    items.push(item);
                    wraps = Some(said);
                }
                items.push(Item::new("Drop this patch…", Action::AskDrop).when(h));
                items.push(Item::new("Versions of this patch…", Action::Versions));
                // Every item of this patch about Phabricator, in a menu of
                // its own (`phab_menus`).
                self.phab_entry(&mut items, PhabOf::Patch);
            }
            #[cfg(feature = "moz-phab")]
            (Screen::Submit, _) => {
                title = "what is sent to Phabricator".into();
                self.submit_items(&mut items);
                // On a line of the title and summary: its links, after the
                // rest, Space then Enter sending it as before.
                items.push(Item::line());
                items.extend(self.link_items());
            }
            (Screen::Main, Focus::Notes) if self.notes_head => {
                title = "the comments listed".into();
                self.send_all_items(&mut items, !self.on_stack);
                items.push(Item::new(FILTER, Action::ShowMenu));
            }
            (Screen::Main, Focus::Diff | Focus::Notes) => {
                if let Some(c) = self.picked() {
                    title = match by_of(&c) {
                        By::You => "your comment".into(),
                        By::Agent => crate::thread::named_at(
                            "agent's comment",
                            &crate::thread::opened_at(&c.text),
                        ),
                        By::Reviewer => format!("{}'s comment", c.by.clone().unwrap_or_default()),
                    };
                    if self.is_closed(&c) {
                        title = format!("{title}, closed");
                    }
                    self.comment_items(&c, &mut items, w);
                    // On a line of its text: each of the line's links, to
                    // open in your browser, after the rest.
                    items.push(Item::line());
                    items.extend(self.comment_link_items(&c));
                } else {
                    // On the Phabricator line: every item of the patch about
                    // Phabricator, as its `Phabricator` menu has them, under
                    // the same title.
                    if self.on_line()
                        && let Some(p) = self.phab_items(PhabOf::Patch)
                    {
                        title = p.title;
                        items.extend(p.items);
                        phab_why = p.why;
                    }
                    if self.commentable().is_some() {
                        // A file's name: the file as a whole.
                        let file = self
                            .rows
                            .get(self.cursor)
                            .is_some_and(|r| r.kind == Kind::File);
                        // HEAD's interdiff's header: HEAD's commit as a whole.
                        let commit = self
                            .rows
                            .get(self.cursor)
                            .and_then(|r| crate::diff::commit_of(r.key.as_deref()?))
                            .is_some_and(|(_, line)| line.is_none());
                        let preview = self
                            .rows
                            .get(self.cursor)
                            .and_then(|r| r.preview.clone())
                            .unwrap_or_default();
                        title = match (commit, file) {
                            (true, _) => format!("commit: {preview}"),
                            (false, true) => format!("file: {preview}"),
                            (false, false) => format!("line: {preview}"),
                        };
                        let choices =
                            self.write_choices(Action::CommentLine, Action::CommentInEditor);
                        let label = match (commit, file) {
                            (true, _) => "Comment on this commit",
                            (false, true) => "Comment on this file",
                            (false, false) => "Comment on this line",
                        };
                        items.push(Item::new(label, Action::CommentLine).with(choices));
                    }
                    // A line of the message: each of its links, to open in
                    // your browser.
                    items.extend(self.link_items());
                    // Edited by hand, where the cursor is.
                    if self.focus == Focus::Diff && !self.no_patch() && self.patch_id().is_some() {
                        items.push(Item::line());
                        if let Some((file, _)) = self.code_place() {
                            let short = file.rsplit('/').next().unwrap_or(&file).to_string();
                            items.push(
                                Item::new(
                                    format!("Edit {short} here in $EDITOR"),
                                    Action::EditCode,
                                )
                                .when(h)
                                .with(self.edit_choices()),
                            );
                        }
                        items.push(
                            Item::new("Edit this patch in $EDITOR", Action::EditPatch).when(h),
                        );
                    }
                }
            }
            (Screen::Tree, _) => {
                if let Some(l) = tree::graph(&self.db, &self.stack).get(self.pick) {
                    title = format!("@{}", l.rev);
                    items.push(Item::new("Edit from this one", Action::EditFrom(l.rev)).when(h));
                    items.push(Item::new(
                        "What this edit changed…",
                        Action::WhatChanged(l.rev),
                    ));
                }
            }
            (Screen::History, _) => {
                if let Some(e) = self.history().get(self.pick) {
                    title = format!("@{}", e.rev);
                    // The question written first, which the menu Esc opens
                    // there asks about, through the ask dialog.
                    items.push(Item::new(
                        "Ask agent about this, answer only…",
                        Action::AskAbout(e.rev),
                    ));
                    if !self.about(e.rev).is_empty() {
                        items.push(Item::new("Go to its comments", Action::GoToAbout(e.rev)));
                    }
                    items.push(Item::line());
                    items.push(Item::new(
                        "Start a new database here…",
                        Action::AskTrim(e.rev),
                    ));
                    // On a line of a message in its stack diff: the line's
                    // links, after the rest, to open in your browser.
                    items.push(Item::line());
                    items.extend(self.link_items());
                }
            }
            (Screen::Versions, _) => {
                if let Some((p, _)) = self.versions_list().get(self.pick) {
                    title = "this version".into();
                    let current = self.current().is_some_and(|s| s.patches.contains(&p.id));
                    items.push(
                        Item::new(
                            "Put this version back in the stack",
                            Action::UseVersion(p.id.clone()),
                        )
                        .when(h && !current),
                    );
                    if self.whole {
                        items.push(Item::new(
                            "Read what changed from the version before",
                            Action::Whole(false),
                        ));
                    } else {
                        items.push(Item::new("Read it whole", Action::Whole(true)));
                    }
                }
            }
            _ => {}
        }
        self.common(&mut items);
        // In a review, what waits is what is reviewed, and edited by hand
        // from there: nothing it holds back is said.
        let mut why: Vec<String> = hands
            .filter(|_| self.screen != Screen::Review)
            .into_iter()
            .collect();
        why.extend(lint_why);
        why.extend(tool_why);
        why.extend(reconcile_why);
        why.extend(setting_why);
        // An edit by hand in this checkout grayed: why.
        if items.iter().any(|i| {
            i.enabled
                && i.choices
                    .iter()
                    .any(|c| c.of == "edit" && c.list.iter().any(|ch| !ch.enabled))
        }) {
            why.extend(
                self.here_edits_why()
                    .map(|w| format!("Editing in this checkout (pwd) is grayed: {w}.")),
            );
        }
        why.extend(phab_why);
        let mut m = Menu::new(title, items, (!why.is_empty()).then(|| why.join("\n")));
        // What the item wrapping messages wraps, said whether or not an item
        // is grayed.
        if let Some(w) = wraps {
            m.note = Some(match m.note.take() {
                Some(n) => format!("{n}\n{w}"),
                None => w,
            });
        }
        m
    }

    /// The item that wraps the long lines of the messages of the patches at
    /// `places` (from 0) that have some to wrap, at the width the settings
    /// give (`wrap::wrapped`), its label made by `label` from how many
    /// messages have some and the width; offered while the stack may be
    /// edited by hand. With it, what the menu says of those messages. None
    /// when none has any.
    fn wrap_item(
        &self,
        places: impl IntoIterator<Item = usize>,
        label: impl Fn(usize, usize) -> String,
    ) -> Option<(Item, String)> {
        let width = self.cfg.view.message_width;
        let s = self.current()?;
        let long: Vec<(usize, usize)> = places
            .into_iter()
            .filter_map(|at| {
                Some((
                    at,
                    crate::wrap::wrapped(&self.db.patch(s.patches.get(at)?).message, width)?.long,
                ))
            })
            .collect();
        if long.is_empty() {
            return None;
        }
        let action = Action::WrapMessages(long.iter().map(|&(at, _)| at).collect());
        let item = Item::new(label(long.len(), width), action).when(self.by_hand().is_none());
        Some((item, crate::wrap::said(&long, width)))
    }

    /// The item that lints the stack, naming the command of its checkout's
    /// linter (`Lint the stack (./mach lint --fix)`), and, grayed, why, but
    /// for what edits by hand being refused says, which the menu says: the
    /// stack has no patch, its checkout has no linter, or lint is off there.
    /// Grayed too while the stack may not be edited by hand, a lint job of
    /// it waiting or running among the reasons.
    fn lint_item(&self) -> (Item, Option<String>) {
        let linter = crate::lint::linter_of(&self.db, &self.stack);
        let label = match linter.command() {
            Some(c) => format!("Lint the stack ({c})"),
            None => "Lint the stack".to_string(),
        };
        let why = match self.patch_count() {
            0 => Some(crate::lint::EMPTY),
            _ => linter.why_not(),
        };
        let ok = why.is_none() && self.by_hand().is_none();
        (
            Item::new(label, Action::Lint).when(ok),
            why.map(String::from),
        )
    }

    /// The item of a header that asks about the comments listed that can be
    /// asked about, through the ask dialog: build and test among the ways
    /// there if `test`. Grayed while none can be.
    fn send_all_items(&self, items: &mut Vec<Item>, test: bool) {
        let w = self.read_only().is_none();
        let mut ways = vec![Way::Answer, Way::Change];
        if test {
            ways.push(Way::Test);
        }
        let any = ways
            .into_iter()
            .any(|way| !self.listed_sendable(way).is_empty());
        items.push(
            Item::new(
                "Ask agent about all…",
                Action::AskAgent(AskOf::Listed { test }),
            )
            .when(w && any),
        );
    }

    fn comment_items(&self, c: &Note, items: &mut Vec<Item>, w: bool) {
        // Closed: to reopen as it was, or to see what it went through.
        if self.is_closed(c) {
            items.push(Item::new("Reopen it", Action::Reopen));
            items.push(Item::new("History of this comment…", Action::NoteHistory));
            return;
        }
        let busy = self.busy();
        let with = busy.get(&(c.change.clone(), c.id.clone()));
        // Its workspace kept for you: locked as while the agent works on it,
        // but no agent works on it.
        let kept = with
            .map(|(_, run)| run.clone())
            .filter(|run| self.db.git_worktree_locked_cache_of(run).is_some());
        let open = with.is_none();
        let with = with.filter(|_| kept.is_none());
        // Its reply from the agent waiting for review: nothing is written on
        // it before.
        let held = self
            .held_replies()
            .get(&(c.change.clone(), c.id.clone()))
            .cloned();
        let open = open && held.is_none();
        // Collapsed: expanded first, as enter does.
        let collapsed = self.db.collapsed(&c.change, &c.id);
        if collapsed {
            items.push(Item::new("Expand this comment", Action::Expand));
        }
        // The turn the cursor is on, in the middle, may be written again,
        // whoever said it; elsewhere on the comment, what you said last, if
        // the last word is yours, as enter does. Not while the agent works
        // on it, or its reply waits.
        let here = self.turn_here(c);
        let last = last_mine_at(&c.text);
        match &here {
            Some((i, t)) if Some(*i) != last => {
                let choices =
                    self.write_choices(Action::EditTurn(*i), Action::EditTurnInEditor(*i));
                items.push(
                    Item::new(format!("Edit {}", t.name(*i)), Action::EditTurn(*i))
                        .when(open)
                        .with(choices),
                );
            }
            _ if last.is_some() => {
                let what = if thread_turns(&c.text).len() > 1 {
                    "reply"
                } else {
                    "comment"
                };
                let choices = self.write_choices(Action::EditMine, Action::EditMineInEditor);
                items.push(
                    Item::new(format!("Edit your {what}"), Action::EditMine)
                        .when(open)
                        .with(choices),
                );
            }
            _ => {}
        }
        items.push(
            Item::new("Reply", Action::Reply)
                .when(open)
                .with(self.write_choices(Action::Reply, Action::CommentInEditor)),
        );
        // Rewound from your turn there, or from yours above it: what comes
        // after it goes. Not from your last word, which Edit writes again.
        if let Some((i, _)) = &here
            && let Some(from) = rewind_from(&c.text, *i)
            && Some(from) != last
        {
            let what = all_turns(&c.text)[from].name(from);
            let choices = self.write_choices(Action::Rewind(*i), Action::RewindInEditor(*i));
            items.push(
                Item::new(
                    format!("Rewind the conversation from {what}"),
                    Action::Rewind(*i),
                )
                .when(open)
                .with(choices),
            );
        }
        items.push(Item::line());
        // A try push linked in it: followed as stacked follows its own.
        #[cfg(feature = "try-push")]
        for link in crate::try_push::try_links(&c.text).into_iter().take(3) {
            items.push(
                Item::new(
                    format!("Follow the try push {}…", crate::try_push::link_said(&link)),
                    Action::Monitor(link),
                )
                .when(open && w),
            );
        }
        if let Some(run) = &kept {
            items.extend(self.kept_items(run));
        }
        match with {
            // Its try push under way: what mach writes, the page its login
            // waits on, the push once made; and the way to stop it.
            #[cfg(feature = "try-push")]
            Some((_, run)) if self.push_stop_said(run).is_some() => {
                items.push(Item::new(
                    "Read what mach writes for the try push",
                    Action::OpenStream,
                ));
                let p = self
                    .db
                    .run(run)
                    .and_then(|r| r.push.clone())
                    .unwrap_or_default();
                if let Some(l) = &p.login {
                    items.push(Item::new(
                        "Open the login page…",
                        Action::ShowLink(l.url.clone()),
                    ));
                }
                if let Some(link) = &p.link {
                    items.push(Item::new(
                        "Open the try push on Treeherder…",
                        Action::ShowLink(link.clone()),
                    ));
                }
                let stop = if p.link.is_some() {
                    "Stop following the try push…"
                } else {
                    "Stop the try push…"
                };
                items.push(Item::new(stop, Action::AskStop(run.clone())));
            }
            Some((_, run)) => {
                items.push(Item::new(
                    "Read what the agent is writing",
                    Action::OpenStream,
                ));
                items.push(Item::new("Stop the agent…", Action::AskStop(run.clone())));
                if ask::answered(&self.db, run) {
                    items.push(Item::new("Kill…", Action::AskKill(run.clone())));
                }
            }
            // Taken at once into the thread, as enter does, when replies are
            // all its work holds and that work goes on from none under
            // review; else only reviewed with that work.
            None if held.is_some() => {
                let (run, k) = held.clone().unwrap();
                let r = self.db.run(&run);
                let alone = r.is_some_and(|r| crate::held::can_take(&self.db, r).is_ok());
                if alone {
                    items.push(Item::new(
                        format!("Accept {}", self.reply_said(&run, k)),
                        Action::TakeReply(run.clone(), k),
                    ));
                }
                let review = match r {
                    Some(r) if crate::held::pulled(r) => "Review the comments pulled…".to_string(),
                    _ => format!(
                        "Review {}…",
                        crate::thread::named_at(
                            "the agent's work",
                            &r.map(ask::at_of).unwrap_or_default()
                        )
                    ),
                };
                items.push(Item::new(
                    review,
                    Action::Review(run, Some(crate::held::Part::Reply(k))),
                ));
            }
            // In the batch: sent now, on its own, with the model and at the
            // effort it was batched with unless others are picked, or taken
            // out.
            None if c.queued.as_ref().is_some_and(|q| q.batched()) => {
                let (said, model, at) = c.queued.as_ref().map_or(("", None, None), |q| {
                    (q.said(), q.model.as_deref(), q.effort)
                });
                let item = Item::new(format!("Send it now ({said})"), Action::SendNow).when(w);
                items.push(
                    item.with(self.model_choices(model))
                        .with(self.effort_choices(at)),
                );
                items.push(Item::new("Remove it from the batch", Action::Unbatch));
            }
            // Waiting its turn: taken back, once asked, the comment open.
            None if c.queued.is_some() => items.push(Item::new(
                "Take it back from the agent's queue…",
                Action::AskUnsend(c.change.clone(), c.id.clone()),
            )),
            // Locked, its workspace kept for you: not asked again.
            None if kept.is_some() => {}
            // The ask dialog, now or later: on the history, to answer only.
            None => {
                let label = if c.about.is_some() {
                    "Ask agent, answer only…"
                } else {
                    "Ask agent…"
                };
                let action = Action::AskAgent(AskOf::Comment(c.change.clone(), c.id.clone()));
                items.push(Item::new(label, action).when(w && ask::sendable(c)));
            }
        }
        if let Some(rev) = c.about {
            items.push(Item::line());
            items.push(Item::new(
                format!("Go to @{rev} in the history"),
                Action::GoToHistory(rev),
            ));
        }
        items.push(Item::line());
        if self.focus == Focus::Notes {
            items.push(Item::new("Go to it", Action::GoToNote));
        }
        if !self
            .db
            .opened_from(&self.stack, &c.change, &c.id)
            .is_empty()
        {
            items.push(Item::new(
                "Go to the comments it opened",
                Action::GoToOpened,
            ));
            items.push(
                Item::new(
                    "Close it and the comments it opened…",
                    Action::AskCloseOpened,
                )
                .when(open),
            );
        }
        if c.moved.is_some() {
            items.push(Item::new("Go to where it came from", Action::GoToOrigin));
        }
        if !collapsed {
            items.push(Item::new("Collapse this comment", Action::Collapse));
        }
        items.push(Item::new("History of this comment…", Action::NoteHistory));
        items.push(Item::new("Close this comment…", Action::AskCloseComment).when(open));
    }

    /// The items of the workspace kept for you as run `run` left it, the
    /// comment's and the review's: where it is, and the way to unlock it.
    pub(super) fn kept_items(&self, run: &str) -> Vec<Item> {
        let w = self.read_only().is_none();
        vec![
            Item::new(
                "Show where its workspace is kept…",
                Action::ShowKept(run.to_string()),
            ),
            Item::new(
                "Unlock the workspace",
                Action::UnlockWorkspace(run.to_string()),
            )
            .when(w),
        ]
    }

    /// What `action` does, done (`act`), as what is being done (`again`):
    /// a write of a stack it makes refused, as it would change patches that
    /// should not change, the dialog that asks about them does it again once
    /// accept is typed. An edit by hand in $EDITOR that may change such
    /// patches is asked about before the editor opens, so that no edit is
    /// lost to a refusal after it (`hand_refused`); once accept is typed,
    /// the editor opens, and what was confirmed goes with the edit
    /// (`hand_ok`).
    fn perform(&mut self, action: Action) -> Effect {
        if let Some(refused) = self.hand_refused(&action) {
            let also = std::mem::take(&mut self.hand_once);
            self.ask_protected(refused, Again::Action(action), true, also);
            return Effect::None;
        }
        let hand = protected_dialog::hand_edit(&action);
        let was = self.again.replace(Again::Action(action.clone()));
        let e = self.act(action);
        self.again = was;
        // The edit by hand $EDITOR opens on: confirmed for what it was
        // confirmed for, an edit it goes on with for that edit's too.
        if let Some(continuing) = hand
            && e != Effect::None
        {
            let once = std::mem::take(&mut self.hand_once);
            match continuing {
                true => self.hand_ok.extend(once),
                false => self.hand_ok = once,
            }
        }
        e
    }

    /// What `action` does, done, as `perform` does it.
    fn act(&mut self, action: Action) -> Effect {
        let name = self.stack.clone();
        match action {
            Action::Line | Action::Cancel | Action::Said => {}
            Action::NewStack => {
                let mut items = Vec::new();
                self.new_stack_items(&mut items);
                self.mode = Mode::Menu(Menu::new("a new stack", items, None));
            }
            Action::FromWorkspace => match self.workspace_menu() {
                Some(m) => self.mode = Mode::Menu(m),
                None => self.status = "not in a git repository: a stack is imported from the checkout stacked runs in".into(),
            },
            Action::ImportBranches => self.mode = Mode::Menu(self.branches_menu()),
            Action::ImportByHand => self.prompt(Asking::Range, ""),
            Action::ImportWith(staged) => {
                if staged {
                    self.import_with.0 = !self.import_with.0;
                } else {
                    self.import_with.1 = !self.import_with.1;
                }
                if let Some(mut m) = self.workspace_menu() {
                    if let Some(k) = m.items.iter().position(|i| i.action == Action::ImportWith(staged)) {
                        m.sel = k;
                    }
                    self.mode = Mode::Menu(m);
                }
            }
            Action::ImportRange(spec) => self.plan_range(&spec),
            Action::ImportIt => self.import_planned(),
            Action::BuildIn(Some(w)) => self.ask_in(w),
            Action::BuildIn(None) => self.prompt(Asking::Workspace, ""),
            Action::NameImport => {
                let name = self.planned.as_ref().map(|p| p.name.clone()).unwrap_or_default();
                self.prompt(Asking::ImportName, &name);
            }
            Action::AgentStack => {
                let want = crate::import::current_branch(&self.checkout).unwrap_or_else(|| "stack".into());
                let name = crate::import::free_name(&self.db, &want);
                self.prompt(Asking::AgentName, &name);
            }
            #[cfg(feature = "moz-phab")]
            Action::FromPhabricator => self.prompt(Asking::Revision, ""),
            Action::Open => {
                self.screen = Screen::Main;
                self.go_to_middle();
            }
            Action::GoToNote => self.go_to_note(),
            Action::Reconcile => self.reconcile(),
            Action::AskDropReconcile(run) => match self.drop_reconcile_ask(&run) {
                Some(m) => self.mode = Mode::Menu(m),
                None => self.status = "this reconcile with HEAD no longer waits its turn".into(),
            },
            Action::DropReconcile(run) => self.drop_reconcile(&run),
            // From the place picked, or HEAD's, never below its last commit
            // marked `!`. While it would not move HEAD: why, and what you
            // can do so that it can, in a view of its own.
            Action::MoveHead(at) => match self.head_moves_here() {
                Some(m) if m.case.is_err() => self.open_head_why(),
                m => {
                    let to = at.map(|at| at + 1).or_else(|| self.head_here().and_then(|h| h.patches()));
                    self.mode = Mode::MovingHead {
                        to: to.unwrap_or(self.patch_count()).max(m.map_or(0, |m| m.locked)),
                    };
                }
            },
            Action::MovePatch => match self.by_hand() {
                Some(why) => self.status = why,
                None => {
                    self.mode = Mode::Moving {
                        from: self.sel,
                        to: self.sel,
                    }
                }
            },
            Action::EditPatch => return Effect::EditPatch { line: self.mail_place() },
            Action::EditCode => {
                if let Some((file, line)) = self.code_place() {
                    return Effect::EditCode { file, line, again: None };
                }
            }
            Action::EditAgain => {
                self.conflict = None;
                if let Some((file, line, kept)) = self.refused.take() {
                    // Of landed work, in its review: there again.
                    if let Some((run, at)) = self.refused_work.take() {
                        let again = Some(kept);
                        return Effect::EditWork {
                            run,
                            edit: WorkEdit::Code { at, file, line, again },
                        };
                    }
                    return Effect::EditCode {
                        file,
                        line,
                        again: Some(kept),
                    };
                }
            }
            Action::EditWorkList | Action::EditWorkPatch(..) | Action::EditWorkFile(..) => {
                if let Some(e) = self.work_edit(&action) {
                    return e;
                }
            }
            Action::Resolve => return Effect::Resolve,
            Action::ThrowEdit => {
                self.refused = None;
                self.refused_work = None;
                self.conflict = None;
                self.hand_ok.clear();
                self.status = "your edit is thrown away".into();
            }
            Action::AskDrop => {
                let title = format!("drop {}?", self.patch_title());
                self.mode = Mode::Menu(Menu::ask(title, Item::new("Drop it", Action::Drop), "Keep it", false));
            }
            Action::Drop => {
                let at = self.sel;
                self.edit(|db| {
                    ops::by_hand(db, &name)?;
                    ops::drop_patches(db, &name, &[at])
                });
            }
            // The patch's only file: the patch would be empty, so dropping it
            // is offered instead.
            Action::AskDropFile(file) => {
                let title = self.patch_title();
                let only = self.patch_id().is_some_and(|id| self.files_of(&id).len() <= 1);
                let mut m = match only {
                    true => Menu::ask(format!("{file} is the only file {title} changes"), Item::new("Drop this patch…", Action::AskDrop), "Keep it", false),
                    false => Menu::ask(format!("drop the changes to {file} from {title}?"), Item::new("Drop them", Action::DropFile(file.clone())), "Keep them", false),
                };
                m.note = Some(match only {
                    true => format!("The patch would be empty without its changes to {file}: drop the patch instead."),
                    false => "The patch without them lands for your review, as an edit by hand does, once the patches after it are seen to still apply on it.".into(),
                });
                self.mode = Mode::Menu(m);
            }
            Action::DropFile(file) => match ops::drop_file(&self.path, &name, self.sel, &file) {
                Ok(done) => self.edited(done, None, None),
                Err(e) => {
                    self.reload();
                    self.status = e.0;
                }
            },
            Action::PutBug(change, n) => self.put_bug(&change, n),
            Action::WrapMessages(places) => match ops::wrap_messages(&self.path, &name, &places, self.cfg.view.message_width) {
                Ok(done) => self.edited(done, None, None),
                Err(e) => {
                    self.reload();
                    self.status = e.0;
                }
            },
            // Queued, it goes in its turn, away from the screen.
            Action::Lint => match crate::lint::ask(&self.path, &name) {
                Ok(said) => {
                    self.reload();
                    self.status = said;
                    self.launch();
                }
                Err(e) => {
                    self.reload();
                    self.status = e.0;
                }
            },
            Action::CommentStack => self.write(Target::Stack, Focus::List, ""),
            // Written under the header of HEAD's interdiff, as Enter there
            // writes it.
            Action::CommentHead => {
                if let Some(h) = self.head_here() {
                    let (key, preview) = (crate::diff::commit_key(&h.commit), head_interdiff::head_said(h));
                    (self.screen, self.focus, self.cursor) = (Screen::Main, Focus::Diff, 0);
                    self.comment_on((stack_change(&self.stack), key, String::new(), preview), Focus::Diff);
                }
            }
            Action::ReadHead => {
                self.screen = Screen::Main;
                self.focus = Focus::Diff;
                // From its header, the interdiff's first line.
                if self.cursor == 0 {
                    self.cursor = self.rows.iter().position(|r| r.drawn.is_some()).unwrap_or(0);
                }
            }
            Action::CommentPatch => {
                if let Some(id) = self.patch_id() {
                    let change = self.db.patch(&id).change.clone();
                    self.write(Target::Patch(change), Focus::List, "");
                }
            }
            // In the review, on a line of a patch looked at closer: the
            // comment of its own that Enter writes there.
            Action::CommentLine if self.screen == Screen::Review => {
                if let Some(target) = self.review_line_comment() {
                    self.write(target, Focus::Diff, "");
                }
            }
            Action::CommentLine => {
                if let Some(line) = self.commentable() {
                    self.comment_on(line, Focus::Diff);
                }
            }
            Action::Reply => {
                if let Some(c) = self.picked() {
                    self.write(Target::Reply { change: c.change, id: c.id }, self.focus, "");
                }
            }
            Action::EditMine => {
                if let Some(c) = self.picked() {
                    self.edit_mine(c.change, c.id, self.focus);
                }
            }
            Action::EditMineInEditor => {
                if let Some(c) = self.picked()
                    && last_mine(&c.text).is_some()
                {
                    return Effect::EditComment(Target::Edit { change: c.change, id: c.id });
                }
            }
            Action::EditTurn(turn) => {
                if let Some(c) = self.picked() {
                    self.write_again(Target::Turn { change: c.change, id: c.id, turn }, self.focus);
                }
            }
            Action::EditTurnInEditor(turn) => {
                if let Some(c) = self.picked() {
                    return Effect::EditComment(Target::Turn { change: c.change, id: c.id, turn });
                }
            }
            // The editor empty for the new text, at its top; under it, as #
            // lines, what goes once it is saved.
            Action::Rewind(turn) => {
                if let Some(c) = self.picked()
                    && let Some(from) = rewind_from(&c.text, turn)
                {
                    let goes = rewound_lines(&c.text, from).join("\n");
                    self.write(Target::Rewind { change: c.change, id: c.id, from }, self.focus, &format!("\n{goes}"));
                    if let Mode::Edit(e) = &mut self.mode {
                        e.ed.to_start();
                    }
                }
            }
            Action::RewindInEditor(turn) => {
                if let Some(c) = self.picked()
                    && let Some(from) = rewind_from(&c.text, turn)
                {
                    return Effect::EditComment(Target::Rewind { change: c.change, id: c.id, from });
                }
            }
            Action::TakeReply(run, k) => {
                let said = self.reply_said(&run, k);
                if self.edit(|db| crate::held::take(db, &run, k)).is_some() {
                    self.status = format!("you accepted {said}: it is in the thread now");
                    self.launch();
                }
            }
            Action::Review(run, part) => self.review_landed(&run, part),
            Action::MarkPart(accept) => match self.review_op() {
                Some((key, _)) => self.mark_op(&key, accept),
                None => {
                    if let Some(p) = self.review_part() {
                        self.mark(p, accept);
                    }
                }
            },
            Action::MarkOpened(accept) => self.mark_all(false, accept),
            Action::MarkReplies(accept) => self.mark_all(true, accept),
            Action::MarkOps(accept) => self.mark(crate::held::Part::Stack, accept),
            Action::MarkOpsWith(keys, accept) => self.mark_ops_with(&keys, accept),
            Action::ReviewSave => self.review_save(),
            Action::ReviewDiscard => {
                // A pull's with no change: nothing marked, all of it filed as
                // it closes.
                let pulled = self.review_pulled() && self.review_ops().is_none();
                self.leave_review();
                self.status = match pulled {
                    true => reviewing::PULL_WAITS.into(),
                    false => "the marks you made since you opened the review are thrown away".into(),
                };
            }
            Action::AskReviewClose(accept) => self.mode = Mode::Menu(self.review_close_ask(accept)),
            Action::ReviewClose(rest) => self.review_close(rest, false),
            Action::CloseAsking(k, close) => self.mark_asking(k, close),
            Action::AskClose => {
                if let Some(m) = self.review_close_menu() {
                    self.mode = Mode::Menu(m);
                }
            }
            // Their rows pick in the menu itself.
            Action::AskingAll | Action::HeadSync => {}
            Action::ShowRef(r) => self.show_ref(&r),
            Action::GoToPointed(change, id) => match crate::refs::find_comment(&self.db, &self.stack, &change, &id) {
                Some((n, true)) => self.go_to(&n.change, &n.id),
                Some((n, false)) => {
                    let lines = crate::thread::said_lines(&n.text).into_iter().map(|l| (l, Style::new())).collect();
                    self.open_text(format!("a closed comment · {}", where_on(&self.db, &self.stack, &n)), lines);
                }
                None => self.status = "that comment is gone".into(),
            },
            Action::ShowLink(url) => self.show_link(url),
            Action::ShowWork(w) => self.show_work(*w),
            Action::OpenLink(url) => self.open_link(url),
            Action::Named => {
                if let Some(a) = self.named() {
                    return self.perform(a);
                }
            }
            Action::AttachRef => self.attach_menu(),
            Action::DetachRef => self.detach_menu(),
            Action::AttachComment(change, id) => {
                if let Some(mut e) = self.pending.take() {
                    let n = self.next_number(&e);
                    e.attached.push(crate::refs::Attached {
                        n,
                        to: crate::refs::To::Comment { change, id },
                    });
                    e.given = n;
                    self.status = format!("attached as r{n}: write @r{n} where you mean it");
                    self.show_attached(&mut e);
                    self.mode = Mode::Edit(Box::new(e));
                }
            }
            Action::AttachLines => {
                if let Some(e) = self.pending.take() {
                    let (text, col) = self.lines_prefill(&e.target);
                    let mut ed = Editor::new(&text).single();
                    ed.set_col(col);
                    self.mode = Mode::Lines(Box::new(Lines { ed, back: e, link: false }));
                }
            }
            Action::AttachLink => {
                if let Some(e) = self.pending.take() {
                    let ed = Editor::new("").single();
                    self.mode = Mode::Lines(Box::new(Lines { ed, back: e, link: true }));
                }
            }
            Action::Detach(n) => {
                if let Some(mut e) = self.pending.take() {
                    if self.named_elsewhere(&e.target, n) {
                        self.status = format!("r{n} is named in another turn of the comment: it stays attached");
                    } else {
                        e.attached.retain(|a| a.n != n);
                        self.status = format!("r{n} is detached");
                    }
                    self.show_attached(&mut e);
                    self.mode = Mode::Edit(Box::new(e));
                }
            }
            Action::ReviewCloseStop(rest) => self.review_close(rest, true),
            Action::Answer(k) => self.review_answer(k),
            Action::ReplyOpened(k) => self.review_reply_opened(k),
            #[cfg(feature = "try-push")]
            Action::AnswerTask(k) => self.review_task_answer(k),
            #[cfg(feature = "try-push")]
            Action::MarkTasks(accept) => self.mark_tasks(accept),
            Action::ToolState(k, a) => self.tool_state(k, a),
            Action::ToolRule(k, j) => self.tool_rule(k, j),
            Action::AnswerTool(k) => self.review_tool_answer(k),
            Action::MarkAnswer(run, m) => self.mark_answer(&run, m),
            Action::MarkAnswers(m) => self.mark_answers(m),
            Action::EditYours => {
                if let Some(y) = self.review_yours_line() {
                    self.review_write_yours(y);
                }
            }
            Action::AskTakeYoursBack => {
                if let Some(m) = self.review_take_back_ask() {
                    self.mode = Mode::Menu(m);
                }
            }
            Action::TakeYoursBack => {
                if let Some(y) = self.review_yours_line() {
                    self.review_take_back(y);
                }
            }
            Action::SendYours(send) => {
                if let Some(y) = self.review_yours_line() {
                    self.review_send_yours(&y, send);
                }
            }
            Action::AskRejectWork(run) => self.ask_reject_work(&run),
            Action::RejectWork(run) => self.reject_work(&run),
            Action::Collapse | Action::Expand => {
                let collapse = matches!(action, Action::Collapse);
                if let Some(c) = self.picked()
                    && self.edit(|db| db.set_collapsed(&c.change, &c.id, collapse)).is_some()
                {
                    // The cursor stays on it, shorter or longer.
                    self.want = Some(Want::Note(c.id));
                    if collapse {
                        self.status = "the comment is collapsed: press Enter on its line to expand it".into();
                    }
                }
            }
            Action::CommentInEditor if self.screen == Screen::Review => {
                if let Some(target) = self.review_line_comment() {
                    return Effect::EditComment(target);
                }
            }
            Action::CommentInEditor => {
                let target = match self.picked() {
                    Some(c) => Target::Reply { change: c.change, id: c.id },
                    None => match self.commentable() {
                        Some((change, key, file, preview)) => Target::Line { change, key, file, preview },
                        None => return Effect::None,
                    },
                };
                return Effect::EditComment(target);
            }
            Action::AskAgent(about) => self.open_ask(about),
            Action::SendNow => {
                if let Some(c) = self.picked()
                    && let Some(q) = c.queued.clone()
                {
                    let effort = self.at_effort.or(q.effort).unwrap_or_default();
                    let model = self.at_model.or(q.model.as_deref().and_then(Model::parse));
                    self.send(
                        vec![(c.change, c.id)],
                        q.way,
                        q.stack,
                        model,
                        effort,
                        q.workspace.clone(),
                    );
                }
            }
            Action::Unbatch => {
                if let Some(c) = self.comment_here() {
                    self.status = match ask::unsend(&self.path, &[(c.change, c.id)]) {
                        Ok(()) => "taken out of the batch: it is not sent".into(),
                        Err(e) => e.0,
                    };
                    self.reload();
                }
            }
            Action::SendBatch(way, fan) => self.send_batch(way, fan, self.at_model, self.at_effort),
            Action::Toggle(change, id) => self.toggle_batched(&change, &id),
            Action::AskUnsend(change, id) => match self.unsend_ask(&change, &id) {
                Some(m) => self.mode = Mode::Menu(m),
                None => self.status = "this comment does not wait its turn in the agent's queue".into(),
            },
            Action::Unsend(change, id) => self.take_back(&change, &id),
            Action::OpenStream => {
                if let Some(c) = self.picked() {
                    self.mode = Mode::Stream {
                        change: c.change,
                        id: c.id,
                        up: 0,
                    };
                }
            }
            #[cfg(feature = "try-push")]
            Action::Monitor(link) => {
                if let Some(c) = self.picked() {
                    let stack = self.stack.clone();
                    if let Some(said) = self
                        .edit(|db| crate::try_push::monitor(db, &stack, &c.change, &c.id, &link))
                    {
                        self.status = said;
                        self.follow_pushes();
                    }
                }
            }
            #[cfg(not(feature = "try-push"))]
            Action::Monitor(_) => {}
            Action::AskStop(id) => match self.push_stop_menu(&id).or_else(|| self.lint_stop_menu(&id)) {
                Some(m) => self.mode = Mode::Menu(m),
                None => {
                    let yes = Item::new("Stop it", Action::Stop(id));
                    self.mode = Mode::Menu(Menu::ask("stop the agent? the ask lands as failed", yes, "Let it run", true));
                }
            },
            // A try push's: following it, or the push.
            #[cfg(feature = "try-push")]
            Action::Stop(id) if self.push_stop_said(&id).is_some() => self.stop_try_push(id),
            // A lint job's: the linter, or the job waiting its turn.
            Action::Stop(id) if self.lint_stop_said(&id).is_some() => self.stop_lint(id),
            Action::Stop(id) => {
                self.status = "stopping the agent: its ask lands as failed".into();
                self.stop(id, true);
            }
            // git's lock changed away from the screen, under the launch lock
            // and the database's.
            Action::KeepWorkspace(run) => {
                self.status = "keeping its workspace for you…".into();
                self.bg.doing.push(LOCKING);
                let path = self.path.clone();
                self.spawn(move || {
                    let said = ask::keep(&path, &run).unwrap_or_else(|e| format!("the workspace is not kept: {}", e.0));
                    Done::Workspace(run, said)
                });
            }
            Action::UnlockWorkspace(run) => {
                self.status = "unlocking the workspace…".into();
                self.bg.doing.push(LOCKING);
                let path = self.path.clone();
                self.spawn(move || {
                    let said = ask::unlock(&path, &run).unwrap_or_else(|e| format!("the workspace is not unlocked: {}", e.0));
                    Done::Workspace(run, said)
                });
            }
            Action::ShowKept(run) => match self.db.git_worktree_locked_cache_of(&run).map(str::to_string) {
                Some(w) => {
                    let items = self.kept_items(&run).into_iter().skip(1).chain([Item::new("Keep it locked", Action::Cancel)]).collect();
                    let note = format!(
                        "The workspace is kept for you in {w}, as the agent left it. No ask takes it, and stacked neither moves nor removes it. Its comments stay locked until you unlock it."
                    );
                    let mut m = Menu::new("the workspace kept for you", items, None);
                    m.note = Some(note);
                    self.mode = Mode::Menu(m);
                }
                None => self.status = "its workspace is not kept for you any more".into(),
            },
            Action::AskKill(id) => match self.kill_menu(&id, None) {
                Some(m) => self.mode = Mode::Menu(m),
                None => self.status = "claude has exited already: its ask lands with the answer it gave".into(),
            },
            Action::Kill(id, pid, command) => {
                self.status = match ask::kill_in_tree(&self.db, &id, pid, &command) {
                    Ok(()) => format!("process {pid} was sent SIGTERM"),
                    Err(e) => e.0,
                };
                self.kill_again(&id, Some(pid));
            }
            Action::GoToOpened => {
                if let Some(c) = self.picked()
                    && let Some(o) = self.db.opened_from(&name, &c.change, &c.id).first().map(|o| (o.change.clone(), o.id.clone()))
                {
                    self.go_to(&o.0, &o.1);
                }
            }
            Action::AskCloseOpened => {
                if let Some(c) = self.comment_here() {
                    let n = self.db.opened_from(&name, &c.change, &c.id).len();
                    let title = format!("close this comment and the {n} it opened? Filter comments…, closed, can reopen each");
                    let yes = Item::new("Close them", Action::CloseOpened(c.change, c.id));
                    self.mode = Mode::Menu(Menu::ask(title, yes, "Keep them open", true));
                }
            }
            Action::CloseOpened(change, id) => {
                if let Some(c) = self.db.note(&change, &id).cloned() {
                    self.edit(|db| {
                        let mut all: Vec<Note> = db.opened_from(&name, &c.change, &c.id).into_iter().cloned().collect();
                        all.push(c.clone());
                        for n in all {
                            db.set_note(Note { text: String::new(), ..n })?;
                        }
                        Ok(())
                    });
                }
            }
            Action::GoToOrigin => {
                if let Some(m) = self.picked().and_then(|c| c.moved) {
                    self.go_to_patch_line(&m.change, &m.line);
                }
            }
            Action::NoteHistory => {
                if let Some(c) = self.picked() {
                    self.open_text(format!("history of a comment · {}", short(&c.preview, 40)), self.note_history_lines(&c.change, &c.id));
                }
            }
            Action::AskCloseComment => {
                if let Some(c) = self.comment_here() {
                    self.mode = Mode::Menu(Menu::ask(
                        "close this comment? Filter comments…, closed, can reopen it",
                        Item::new("Close it", Action::CloseComment(c.change, c.id)),
                        "Keep it open",
                        true,
                    ));
                }
            }
            Action::AskCloseAll => {
                let (free, kept) = self.closable();
                let n = free.len();
                let close = match (n, kept) {
                    (1, 0) => "close the stack's open comment?".to_string(),
                    (n, 0) => format!("close all {n} open comments of the stack?"),
                    (n, k) => format!("close {n} of the stack's {} open comments?", n + k),
                };
                let stay = match kept {
                    0 => String::new(),
                    1 => " 1 stays open: with the agent, or a reply waiting for your review.".into(),
                    k => format!(" {k} stay open: with the agent, or a reply waiting for your review."),
                };
                let (it, yes, no) = if n == 1 { ("it", "Close it", "Keep it open") } else { ("each", "Close them", "Keep them open") };
                let title = format!("{close}{stay} Filter comments…, closed, can reopen {it}");
                self.mode = Mode::Menu(Menu::ask(title, Item::new(yes, Action::CloseAll), no, true));
            }
            Action::CloseAll => {
                let (free, kept) = self.closable();
                let n = free.len();
                let closed = self.edit(|db| {
                    for c in free {
                        db.set_note(Note { text: String::new(), ..c })?;
                    }
                    Ok(())
                });
                if closed.is_some() {
                    let left = match kept {
                        0 => String::new(),
                        k => format!("; {k} left open, with the agent or a reply waiting for your review"),
                    };
                    self.status = format!("closed {n} comment{}: Filter comments…, closed, lists them to reopen{left}", plural(n));
                }
            }
            Action::CloseComment(change, id) => {
                if let Some(c) = self.db.note(&change, &id).cloned()
                    && self.edit(|db| db.set_note(Note { text: String::new(), ..c })).is_some()
                {
                    self.status = "closed: Filter comments…, closed, lists it to reopen".into();
                }
            }
            Action::Reopen => {
                // Not asked again, as it may have been when closed.
                if let Some(c) = self.picked().filter(|c| self.is_closed(c))
                    && self.edit(|db| db.set_note(Note { queued: None, ..c })).is_some()
                {
                    self.status = "reopened, as it was".into();
                }
            }
            Action::ShowMenu => {
                let items = self
                    .show_counts()
                    .into_iter()
                    .map(|(s, n)| {
                        let mark = if s == self.show { "● " } else { "  " };
                        Item::new(format!("{mark}{} ({n})", s.name()), Action::SetShow(s))
                    })
                    .collect();
                // What its counts are of: what the middle shows.
                let mut m = Menu::new(format!("filter comments, counted on {}", self.counted_on()), items, None);
                m.sel = Show::ALL.iter().position(|s| *s == self.show).unwrap_or(0);
                self.mode = Mode::Menu(m);
            }
            Action::SetShow(s) => {
                self.show = s;
                self.built = None;
                let show = s.name();
                self.edit(|db| db.set_view(&name, show));
            }
            Action::View(l) => self.pick_view(l),
            Action::Undo => {
                self.edit(|db| {
                    ops::by_hand(db, &name)?;
                    db.undo(&name)
                });
            }
            Action::Redo => {
                self.edit(|db| {
                    ops::by_hand(db, &name)?;
                    db.redo(&name)
                });
            }
            Action::EditList => return Effect::EditTodo,
            Action::Tree => self.open_list(Screen::Tree),
            Action::EditFrom(rev) => {
                if self
                    .edit(|db| {
                        ops::by_hand(db, &name)?;
                        db.select(rev)
                    })
                    .is_some()
                {
                    self.status = format!("editing @{rev}");
                    self.screen = Screen::Main;
                }
            }
            Action::WhatChanged(rev) => {
                let _ = self.open_inter(Inter::Changed(rev));
            }
            Action::History => self.open_list(Screen::History),
            Action::Versions => {
                if let Some(id) = self.patch_id() {
                    self.versions = Some(self.db.patch(&id).change.clone());
                    self.whole = false;
                    self.open_list(Screen::Versions);
                    self.pick = self.versions_list().iter().position(|(p, _)| p.id == id).unwrap_or(0);
                }
            }
            Action::UseVersion(id) => {
                let change = self.db.patch(&id).change.clone();
                let done = self.edit(|db| {
                    ops::by_hand(db, &name)?;
                    let s = db.stack(&name)?.clone();
                    let Some(at) = s.patches.iter().position(|p| db.patch(p).change == change) else {
                        return err("its patch is no longer in the stack");
                    };
                    let mut patches = s.patches.clone();
                    patches[at] = id.clone();
                    db.set_stack(&name, patches, &format!("back to version {}", &id[..8]))
                });
                if done.is_some() {
                    self.status = "that version is back in the stack".into();
                }
            }
            Action::Whole(w) => self.whole = w,
            Action::MarkRead => self.mark_read(),
            Action::MarkUnread => self.mark_unread(),
            #[cfg(feature = "moz-phab")]
            Action::Pull => self.pull_from_phabricator(review::Asked::Stack),
            #[cfg(feature = "moz-phab")]
            Action::PullPatch(change, children) => self.pull_from_phabricator(review::Asked::Patch { change, children }),
            #[cfg(feature = "moz-phab")]
            Action::PullMenu(run) => {
                if let Some(m) = self.pull_menu(&run) {
                    self.mode = Mode::Menu(m);
                }
            }
            #[cfg(feature = "moz-phab")]
            Action::AskDropPull(run) => match self.drop_pull_ask(&run) {
                Some(m) => self.mode = Mode::Menu(m),
                None => self.status = "the pull from Phabricator no longer waits its turn".into(),
            },
            #[cfg(feature = "moz-phab")]
            Action::DropPull(run) => self.drop_pull(&run),
            #[cfg(feature = "moz-phab")]
            Action::Differs => self.open_differs(),
            #[cfg(feature = "moz-phab")]
            Action::PhabMenu(of) => self.mode = Mode::Menu(self.phab_menu(of)),
            #[cfg(feature = "moz-phab")]
            Action::Fetch => self.fetch_from_phabricator(),
            #[cfg(feature = "moz-phab")]
            Action::Submit => self.submit_patch(false),
            #[cfg(feature = "moz-phab")]
            Action::SubmitMeta => self.submit_patch(true),
            #[cfg(feature = "moz-phab")]
            Action::SendSubmit => self.submit_send(),
            #[cfg(feature = "moz-phab")]
            Action::CancelSubmit => self.submit_cancel(),
            #[cfg(feature = "moz-phab")]
            Action::SubmitViews => self.open_views(),
            #[cfg(feature = "moz-phab")]
            Action::OpenSubmit(name, change) => self.open_submit(&name, &change),
            #[cfg(feature = "moz-phab")]
            Action::DropSubmit(name, change) => self.drop_submit(&name, &change),
            Action::AskAbout(rev) => self.write(Target::About(rev), Focus::Diff, ""),
            Action::GoToAbout(rev) => {
                if let Some(n) = self.about(rev).first() {
                    let (change, id) = (n.change.clone(), n.id.clone());
                    self.go_to(&change, &id);
                }
            }
            Action::GoToComment(change, id) => {
                self.on_banner = false;
                self.go_to(&change, &id);
            }
            Action::GoToPatch(k) => self.go_to_patch(k),
            Action::GoToHistory(rev) => {
                // On it, or what changed the stack last before it.
                self.open_list(Screen::History);
                let all = self.history();
                self.pick = all.iter().position(|e| e.rev <= rev).unwrap_or(0);
                self.hist_rev = all.get(self.pick).map(|e| e.rev);
            }
            Action::AskTrim(rev) => {
                let to = self.trimmed_path(rev);
                let title = format!(
                    "write {}: the history from @{rev} on, what was before it its start? {} is not changed",
                    to.file_name().unwrap_or_default().to_string_lossy(),
                    self.path.file_name().unwrap_or_default().to_string_lossy()
                );
                self.mode = Mode::Menu(Menu::ask(title, Item::new("Write it", Action::Trim(rev)), "Cancel", false));
            }
            Action::Trim(rev) => {
                if self.bg.doing.contains(&"trimming") {
                    self.status = "already writing a new database".into();
                } else {
                    self.bg.doing.push("trimming");
                    let (from, to) = (self.path.clone(), self.trimmed_path(rev));
                    self.status = format!("writing {}…", to.display());
                    self.spawn(move || {
                        Done::Said(
                            "trimming",
                            match crate::trim::trim(&from, &to, Some(rev)) {
                                Ok(t) => t.said(&to),
                                Err(e) => e.0,
                            },
                        )
                    });
                }
            }
            Action::Runs => self.open_list(Screen::Runs),
            Action::Search => self.open_search(),
            Action::Stacks => self.open_list(Screen::Stacks),
            Action::AskDeleteStack => {
                let title = format!("delete stack {name}? undo brings it back");
                self.mode = Mode::Menu(Menu::ask(title, Item::new("Delete it", Action::DeleteStack), "Keep it", false));
            }
            Action::DeleteStack => {
                self.edit(|db| {
                    ops::by_hand(db, &name)?;
                    db.delete_stack(&name)
                });
            }
            Action::Transcript(id) => {
                self.scroll = self.transcript_was(&id);
                self.transcript = Some(id);
                self.screen = Screen::Transcript;
            }
            Action::Save => {
                if let Some(e) = self.pending.take() {
                    // Taken by the agent meanwhile: what you wrote stays in
                    // the editor.
                    if let Some(why) = self.locked_target(&e.target) {
                        self.status = why;
                        self.mode = Mode::Edit(Box::new(e));
                        return Effect::None;
                    }
                    let text = e.ed.text();
                    let was = self.mine_of(&e.target);
                    let saved = self.save_attached(&e.target, &text, &e.attached);
                    self.settle_edit(&e, saved.is_some() && was.as_deref() != Some(text.trim()));
                    self.say_detached();
                }
            }
            Action::ThrowAway | Action::ThrowChanges | Action::LeaveAsItIs => {
                self.status = match action {
                    Action::ThrowAway => "thrown away",
                    Action::ThrowChanges => "your changes are thrown away: the comment is as it was",
                    _ => "left as it is",
                }
                .into();
                if let Some(e) = self.pending.take() {
                    self.settle_edit(&e, false);
                }
            }
            Action::KeepWriting => {
                if let Some(e) = self.pending.take() {
                    self.mode = Mode::Edit(Box::new(e));
                }
            }
            Action::Configure => self.open_configure(),
            Action::SetSetting(key, column, value) => self.write_setting(&key, column, Some(vec![value])),
            Action::EditSetting(key, column) => self.type_setting(&key, column),
            Action::UnsetSetting(key, column) => self.write_setting(&key, column, None),
            Action::TestNotice => self.press_test(false),
            Action::TestBell => self.press_test(true),
            Action::Quit => return Effect::Quit,
        }
        Effect::None
    }

    /// What an edit by hand in $EDITOR came to, as `edited` takes it, `ok`
    /// the patches that should not change that accept was typed for before
    /// the editor opened: landed, they are kept with its review, whose close
    /// changes them with no one asked again (`held::confirm`); not taken, to
    /// edit again or resolve, they stay confirmed for that.
    fn hand_edited(
        &mut self,
        done: ops::Edited,
        file: Option<(String, usize)>,
        work: Option<String>,
        ok: Vec<String>,
    ) {
        match &done {
            ops::Edited::Landed { run, .. } if !ok.is_empty() => {
                let run = run.clone();
                self.edit(|db| crate::held::confirm(db, &run, &ok));
            }
            ops::Edited::Refused { .. } => self.hand_ok = ok,
            _ => {}
        }
        self.edited(done, file, work);
    }

    /// The menu of an edit by hand the stack did not take, `why` said:
    /// resolve the conflict a later patch has with it, if there is one;
    /// edit it again; or throw it away.
    /// What an edit by hand came to: landed, its review opens at once, to
    /// accept or reject it (of landed work `work`, in its place: the marks
    /// made of that work go with it); nothing changed, said; refused, the
    /// edit kept to take up again (`file`, the file and line of a code
    /// edit's).
    pub fn edited(
        &mut self,
        done: ops::Edited,
        file: Option<(String, usize)>,
        work: Option<String>,
    ) {
        let marks = work
            .as_deref()
            .map(|w| (self.carried_marks(w), self.carried_read(w)));
        self.reload();
        match done {
            ops::Edited::Landed { said, run } => {
                self.refused = None;
                self.refused_work = None;
                self.conflict = None;
                match marks {
                    Some((marks, read)) => {
                        if !marks.is_empty() {
                            self.edit(|db| crate::held::save(db, &run, &marks));
                        }
                        if !read.is_empty() {
                            self.edit(|db| crate::held::hold_read(db, &run, &read));
                        }
                        self.status = format!(
                            "{said}: it lands in place of the work you were reviewing, which is rejected"
                        );
                        // The review goes on: it was open already.
                        self.show_review(&run, Some(crate::held::Part::Stack));
                    }
                    None => {
                        self.status = format!("{said}: it waits for your review");
                        self.open_review(&run, None);
                    }
                }
            }
            ops::Edited::Unchanged(why) => self.status = why,
            ops::Edited::Refused {
                why,
                kept,
                conflict,
            } => {
                match file {
                    Some((file, line)) => self.refused = Some((file, line, kept)),
                    None => self.refused_work = None,
                }
                self.conflict = conflict;
                self.not_taken(why);
            }
        }
    }

    fn not_taken(&mut self, why: String) {
        let mut items = Vec::new();
        let mut note = why;
        if let Some(c) = &self.conflict {
            let n = c.at + 1;
            if !c.left {
                note.push_str(&format!(
                    "\nPatch {n}'s change to {} can be merged with your edit by hand: the file opens as patch {n} would leave it, with conflict markers where the two disagree.",
                    c.file
                ));
            }
            items.push(Item::new(
                format!("Resolve the conflict in patch {n} by hand"),
                Action::Resolve,
            ));
        }
        items.push(Item::new("Edit it again", Action::EditAgain));
        items.push(Item::new("Throw the edit away", Action::ThrowEdit));
        let mut m = Menu::new("your edit is not taken", items, None);
        m.note = Some(note);
        self.mode = Mode::Menu(m);
    }

    /// Whether references may be attached to what is written on `target`:
    /// a turn of yours, not your answer in a review, nor the agent's turn
    /// written again.
    fn attachable(&self, target: &Target) -> bool {
        match target {
            Target::Answer { .. } | Target::ToolAnswer { .. } => false,
            #[cfg(feature = "try-push")]
            Target::TaskAnswer { .. } => false,
            Target::Turn { change, id, turn } => self
                .db
                .note(change, id)
                .and_then(|n| all_turns(&n.text).into_iter().nth(*turn))
                .is_some_and(|t| t.role == Role::You),
            _ => true,
        }
    }

    /// The comment `target` writes on, if it is one already there: its
    /// change and id. A line's in a review that does not show it is not.
    fn comment_of(&self, target: &Target) -> Option<(String, String)> {
        match target {
            Target::Reply { change, id }
            | Target::Edit { change, id }
            | Target::Turn { change, id, .. }
            | Target::Rewind { change, id, .. } => Some((change.clone(), id.clone())),
            Target::Line { change, key, .. } => self
                .db
                .note(change, key)
                .filter(|n| self.screen != Screen::Review || self.review_shows(n))
                .map(|n| (n.change.clone(), n.id.clone())),
            _ => None,
        }
    }

    /// The references attached to the comment `target` writes on, as they
    /// are.
    fn attached_of(&self, target: &Target) -> Vec<crate::refs::Attached> {
        self.comment_of(target)
            .and_then(|(c, i)| self.db.note(&c, &i).map(|n| n.attached.clone()))
            .unwrap_or_default()
    }

    /// The number the next reference attached to the comment `e` writes
    /// takes: one past every number it has or had, those of references
    /// detached and of turns gone too, saved or not.
    fn next_number(&self, e: &Edit) -> usize {
        let mut used: Vec<usize> = self.editing_refs(e).into_iter().map(|(k, ..)| k).collect();
        used.push(e.given);
        if let Some((c, i)) = self.comment_of(&e.target) {
            used.extend(self.db.note(&c, &i).map(crate::refs::highest));
            // Those of the agent's reply to it waiting for your review,
            // which goes in once it is accepted.
            if let Some(text) = crate::refs::waiting(&self.db, &c, &i) {
                used.extend(crate::refs::split(&text).1.into_iter().filter_map(|p| p.n));
            }
        }
        used.into_iter().max().map_or(1, |k| k + 1)
    }

    /// The references of the comment `e` writes, as they will be: those
    /// attached as `e` has them, and those its turns that stay attach (the
    /// agent's), not those of a turn deleted the first way; each by its
    /// number, with whether the agent attached it.
    fn editing_refs(&self, e: &Edit) -> Vec<(usize, crate::refs::Pointer, bool)> {
        let mut out: Vec<(usize, crate::refs::Pointer, bool)> = e
            .attached
            .iter()
            .filter_map(|a| Some((a.n, a.pointer()?, false)))
            .collect();
        if let Some(note) = self
            .comment_of(&e.target)
            .and_then(|(c, i)| self.db.note(&c, &i).cloned())
        {
            let upto = match &e.target {
                Target::Rewind { from, .. } => *from,
                _ => usize::MAX,
            };
            for t in all_turns(&note.text)
                .into_iter()
                .take(upto)
                .filter(|t| !t.deleted)
            {
                for p in crate::refs::split(&t.body).1 {
                    if let Some(k) = p.n {
                        out.push((k, p.to, t.role != Role::You));
                    }
                }
            }
        }
        out.sort_by_key(|(k, ..)| *k);
        out
    }

    /// What Enter on a line naming references does: go to the one it
    /// names; naming several, a menu of them, to pick one.
    fn named(&mut self) -> Option<Action> {
        let row = self.rows.get(self.target_row())?;
        let (names, patches) = (row.names.clone(), row.patches.clone());
        let patch = |(k, left): &crate::rows::PatchNamed| {
            let (k, said) = (*k, crate::patch_refs::Mention::said(*k, left.as_ref()));
            match left {
                Some(crate::patch_refs::Left::At(rev)) => Item::new(
                    format!(
                        "{said} · the stack's history at @{rev}, where the patch left the stack"
                    ),
                    Action::GoToHistory(*rev),
                ),
                Some(crate::patch_refs::Left::Work(run)) => Item::new(
                    format!(
                        "{said} · patch {k} of the stack the agent's work makes (run {run}), as it was"
                    ),
                    Action::ShowWork(Box::new(self.work_named(run, k))),
                ),
                None => Item::new(
                    format!("{said} · {}", self.named_patch_said(k)),
                    Action::GoToPatch(k),
                ),
            }
        };
        if names.is_empty() {
            if let [p] = patches.as_slice() {
                return Some(patch(p).action);
            }
            let items = patches.iter().map(patch).collect();
            self.mode = Mode::Menu(Menu::new("the patches it names", items, None));
            return None;
        }
        let n = self.picked()?;
        let go = |p: &crate::refs::Pointer| match p {
            crate::refs::Pointer::Lines(r) => Action::ShowRef(Box::new(r.clone())),
            crate::refs::Pointer::Comment { change, id } => {
                Action::GoToPointed(change.clone(), id.clone())
            }
            crate::refs::Pointer::Link(url) => Action::ShowLink(url.clone()),
            crate::refs::Pointer::Work(w) => Action::ShowWork(Box::new(w.clone())),
        };
        let named: Vec<(usize, crate::refs::Pointer)> = crate::refs::references(&n)
            .into_iter()
            .filter(|(k, ..)| names.contains(k))
            .map(|(k, p, _)| (k, p))
            .collect();
        if let ([(_, p)], []) = (named.as_slice(), patches.as_slice()) {
            return Some(go(p));
        }
        let mut items: Vec<Item> = named
            .iter()
            .map(|(k, p)| Item::new(self.pointer_said(*k, p), go(p)))
            .collect();
        items.extend(patches.iter().map(patch));
        let title = if patches.is_empty() {
            "the references it names"
        } else {
            "the references and the patches it names"
        };
        self.mode = Mode::Menu(Menu::new(title, items, None));
        None
    }

    /// Patch `k` (from 1) of the stack, as a line naming it says it: its
    /// title.
    fn named_patch_said(&self, k: usize) -> String {
        match self.current().and_then(|s| s.patches.get(k - 1)) {
            Some(id) => format!("patch {k}, \"{}\"", short(self.db.patch(id).title(), 60)),
            None => format!("patch {k}, which the stack does not have"),
        }
    }

    /// The work of run `run`, as a comment's `@p2@wRUN` names its patch `k`:
    /// its stack diff from the stack it was asked on.
    fn work_named(&self, run: &str, k: usize) -> crate::refs::Work {
        crate::refs::Work {
            run: run.to_string(),
            turn: None,
            what: format!("patch {k} of the stack it makes"),
            from: self.db.run(run).and_then(crate::ask::info).map(|i| i.from),
            pull: false,
        }
    }

    /// Goes to patch `k` (from 1) of the stack, at the top of its message.
    fn go_to_patch(&mut self, k: usize) {
        if !self
            .current()
            .is_some_and(|s| (1..=s.patches.len()).contains(&k))
        {
            self.status = format!("the stack has no patch {k}");
            return;
        }
        self.screen = Screen::Main;
        self.on_stack = false;
        self.head_row = false;
        self.sel = k - 1;
        self.built = None;
        self.want = Some(Want::Msg(0));
        self.focus = Focus::Diff;
    }

    /// The references of comment `n`, a line each as the editor says them:
    /// for $EDITOR, under what you write.
    fn references_said(&self, n: &Note) -> Vec<String> {
        crate::refs::references(n)
            .iter()
            .map(|(k, p, agent)| self.reference_said(*k, p, *agent))
            .collect()
    }

    /// Reference `r{k}` of a comment, pointing at `p`, as the editor says
    /// it: by whom, when the agent attached it.
    fn reference_said(&self, k: usize, p: &crate::refs::Pointer, agent: bool) -> String {
        match agent {
            true => format!("{} (the agent's)", self.pointer_said(k, p)),
            false => self.pointer_said(k, p),
        }
    }

    /// Reference `r{k}` of a comment, pointing at `p`, as its line says it.
    fn pointer_said(&self, k: usize, p: &crate::refs::Pointer) -> String {
        match p {
            crate::refs::Pointer::Comment { change, id } => {
                format!("r{k} ↗ {}", self.pointed_said(change, id))
            }
            crate::refs::Pointer::Lines(r) => format!("r{k} ⇢ {}", r.said()),
            crate::refs::Pointer::Link(url) => format!("r{k} ⇗ {url}"),
            crate::refs::Pointer::Work(w) => {
                format!("r{k} {} {}", crate::refs::WORK_MARK, w.said())
            }
        }
    }

    /// Comment (change, id), pointed at, as its line says it: where it is,
    /// how it starts, and whether it is closed.
    fn pointed_said(&self, change: &str, id: &str) -> String {
        match crate::refs::find_comment(&self.db, &self.stack, change, id) {
            Some((n, open)) => {
                let first = thread_turns(&n.text)
                    .first()
                    .map(|t| crate::markdown::first_line(&crate::refs::split(&t.body).0))
                    .unwrap_or_default();
                let closed = if open { "" } else { " · closed" };
                format!(
                    "{} · \"{}\"{closed}",
                    where_on(&self.db, &self.stack, &n),
                    short(&first, 60)
                )
            }
            None => "a comment that is gone".into(),
        }
    }

    /// The comments `notes` point at, each as its line under them says
    /// it.
    pub(super) fn pointed_of<'a>(
        &self,
        notes: impl IntoIterator<Item = &'a Note>,
    ) -> HashMap<(String, String), String> {
        let mut out = HashMap::new();
        for n in notes {
            for (change, id) in crate::refs::pointed(n) {
                if !out.contains_key(&(change.clone(), id.clone())) {
                    let said = self.pointed_said(&change, &id);
                    out.insert((change, id), said);
                }
            }
        }
        out
    }

    /// Reference `a`, attached, as its line says it.
    fn attached_said(&self, a: &crate::refs::Attached) -> String {
        match &a.to {
            crate::refs::To::Comment { change, id } => {
                format!("{} ↗ {}", a.name(), self.pointed_said(change, id))
            }
            crate::refs::To::Lines(l) => format!(
                "{} ⇢ {}",
                a.name(),
                a.lines().map_or(l.clone(), |r| r.said())
            ),
            crate::refs::To::Link(url) => format!("{} ⇗ {url}", a.name()),
            crate::refs::To::Work(w) => {
                format!("{} {} {}", a.name(), crate::refs::WORK_MARK, w.said())
            }
        }
    }

    /// The editor of `e` told of the references attached to its comment:
    /// their numbers, which mentions name, and their lines under the text.
    fn show_attached(&self, e: &mut Edit) {
        if self.attachable(&e.target) {
            let refs = self.editing_refs(e);
            // Written on a comment in the middle, they are its lines under
            // the editor.
            let lines = match self.refs_in_rows(e) {
                true => vec![],
                false => refs
                    .iter()
                    .map(|(k, p, agent)| self.reference_said(*k, p, *agent))
                    .collect(),
            };
            e.ed.set_attached(refs.iter().map(|(k, ..)| *k).collect(), lines);
        }
    }

    /// Whether the references of the comment `e` writes on show under the
    /// editor, as that comment's lines, rather than in it: written in the
    /// middle on a comment there, the editor goes between its turns and
    /// them, for the last reply and the references to be in sight both
    /// (the agent's stream between, while it works on the comment).
    fn refs_in_rows(&self, e: &Edit) -> bool {
        e.pane == Focus::Diff
            && matches!(
                e.target,
                Target::Reply { .. }
                    | Target::Edit { .. }
                    | Target::Turn { .. }
                    | Target::Rewind { .. }
            )
    }

    /// The menu of what may be attached to the comment being written: lines
    /// of a file, a web link, or a comment of the stack, open or closed, but
    /// itself and those attached already.
    fn attach_menu(&mut self) {
        let Some(e) = &self.pending else { return };
        let mut skip: Vec<(String, String)> = self.comment_of(&e.target).into_iter().collect();
        skip.extend(e.attached.iter().filter_map(|a| match &a.to {
            crate::refs::To::Comment { change, id } => Some((change.clone(), id.clone())),
            crate::refs::To::Lines(_) | crate::refs::To::Link(_) | crate::refs::To::Work(_) => None,
        }));
        let free = |n: &Note| !skip.iter().any(|(c, i)| *c == n.change && *i == n.id);
        let first = |n: &Note| {
            thread_turns(&n.text)
                .first()
                .map(|t| crate::markdown::first_line(&crate::refs::split(&t.body).0))
                .unwrap_or_default()
        };
        let mut comments: Vec<Item> = Vec::new();
        for n in self
            .db
            .stack_notes(&self.stack)
            .into_iter()
            .filter(|n| free(n))
        {
            let label = format!(
                "{} · \"{}\"",
                where_on(&self.db, &self.stack, n),
                short(&first(n), 60)
            );
            comments.push(Item::new(
                label,
                Action::AttachComment(n.change.clone(), n.id.clone()),
            ));
        }
        let changes: Vec<String> = std::iter::once(stack_change(&self.stack))
            .chain(
                self.current()
                    .into_iter()
                    .flat_map(|s| s.patches.iter().map(|id| self.db.patch(id).change.clone())),
            )
            .collect();
        for (_, n) in changes
            .iter()
            .flat_map(|c| self.db.deleted_notes(&self.stack, c))
            .filter(|(_, n)| free(n))
        {
            let label = format!(
                "{} · \"{}\" · closed",
                where_on(&self.db, &self.stack, &n),
                short(&first(&n), 60)
            );
            comments.push(Item::new(
                label,
                Action::AttachComment(n.change.clone(), n.id.clone()),
            ));
        }
        let mut items = vec![
            Item::new("Lines of a file…", Action::AttachLines),
            Item::new("A web link…", Action::AttachLink),
        ];
        if !comments.is_empty() {
            items.push(Item::line());
            items.extend(comments);
        }
        self.mode = Mode::Menu(Menu::new("a reference to attach", items, None));
    }

    /// The menu of the references attached to the comment being written,
    /// to pick one to detach.
    fn detach_menu(&mut self) {
        let Some(e) = &self.pending else { return };
        let items = e
            .attached
            .iter()
            .map(|a| Item::new(self.attached_said(a), Action::Detach(a.n)))
            .collect();
        self.mode = Mode::Menu(Menu::new("a reference to detach", items, None));
    }

    /// Whether a turn of the comment `target` writes on, but the one being
    /// written and those deleted the first way, names reference `r{n}`, or
    /// a turn that stands, the one written too, names it in its heading as
    /// the work it sent back: then it stays attached.
    fn named_elsewhere(&self, target: &Target, n: usize) -> bool {
        let Some(note) = self
            .comment_of(target)
            .and_then(|(c, i)| self.db.note(&c, &i).cloned())
        else {
            return false;
        };
        let turns = all_turns(&note.text);
        let last = last_mine_at(&note.text);
        let kept = |k: usize| match target {
            Target::Edit { .. } => Some(k) != last,
            Target::Turn { turn, .. } => k != *turn,
            Target::Rewind { from, .. } => k < *from,
            _ => true,
        };
        // The heading of a turn of yours that sent work back names it as long
        // as the turn stands: written again, it keeps its heading.
        let stands = |k: usize| match target {
            Target::Rewind { from, .. } => k < *from,
            _ => true,
        };
        turns
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.deleted && t.role == Role::You)
            .any(|(k, t)| {
                (stands(k) && t.sent.is_some_and(|s| s.n == n))
                    || (kept(k)
                        && crate::refs::mentions(&t.body).iter().any(
                            |m| matches!(&m.names, crate::refs::Names::Some(ns) if ns.contains(&n)),
                        ))
            })
    }

    /// What the lines to attach start as, and where the cursor goes in
    /// them: for a comment on a line, its file, as its patch leaves it.
    fn lines_prefill(&self, target: &Target) -> (String, usize) {
        if let Target::Line { change, file, .. } = target
            && let Some(k) = self.current().and_then(|s| {
                s.patches
                    .iter()
                    .position(|p| self.db.patch(p).change == *change)
            })
            && file != MSG_PATH
        {
            return (format!("{file}: @{}", k + 1), file.chars().count() + 1);
        }
        (String::new(), 0)
    }

    /// The lines `text` names, as a `refs` line says them, if the file has
    /// them as that version leaves it; else why not.
    fn lines_to_attach(&self, text: &str) -> std::result::Result<crate::refs::Ref, String> {
        if crate::refs::addressed(text) {
            return Err("that is a link, not lines of a file: attach it with A web link…".into());
        }
        let how = "write the file, its lines and which version: a.txt:120-140,200-210 @2 (no lines, the whole file; @0 the base; no @, the whole stack)";
        let r = crate::refs::Ref::parse(text).ok_or_else(|| how.to_string())?;
        let s = self
            .current()
            .cloned()
            .ok_or_else(|| "there is no stack to read the file of".to_string())?;
        match self.ref_file(&s, &r) {
            Ok(Some(f)) => {
                let n = f.lines().count();
                match r.ranges.last() {
                    Some(&(_, last)) if last > n => {
                        Err(format!("{} has {n} lines {}", r.file, r.at_said()))
                    }
                    _ => Ok(r),
                }
            }
            Ok(None) => Err(format!("{} is not there {}", r.file, r.at_said())),
            Err(e) => Err(e.0),
        }
    }

    /// A key while lines of a file, or a web link, are named: Enter
    /// attaches them to the comment, if the file has them, or if it is a
    /// web link; Esc goes back to the comment.
    fn lines_key(&mut self, mut l: Lines, k: KeyEvent) -> Effect {
        match k.code {
            KeyCode::Esc => self.mode = Mode::Edit(Box::new(l.back)),
            KeyCode::Enter => {
                let to = match l.link {
                    true => crate::refs::link(&l.ed.text()).map(crate::refs::To::Link),
                    false => self
                        .lines_to_attach(&l.ed.text())
                        .map(|r| crate::refs::To::Lines(r.line())),
                };
                match to {
                    Ok(to) => {
                        let mut e = l.back;
                        let n = self.next_number(&e);
                        e.attached.push(crate::refs::Attached { n, to });
                        e.given = n;
                        self.status = format!("attached as r{n}: write @r{n} where you mean it");
                        self.show_attached(&mut e);
                        self.mode = Mode::Edit(Box::new(e));
                    }
                    Err(why) => {
                        self.status = why;
                        self.mode = Mode::Lines(Box::new(l));
                    }
                }
            }
            _ => {
                l.ed.key(k);
                self.mode = Mode::Lines(Box::new(l));
            }
        }
        Effect::None
    }

    /// The ways to make a new stack: by the agent, from the checkout's
    /// commits, from Phabricator's revisions.
    fn new_stack_items(&self, items: &mut Vec<Item>) {
        // The comment on it written first, which the menu Esc opens there
        // asks about, through the ask dialog.
        items.push(Item::new(
            "Ask the agent to make a stack…",
            Action::AgentStack,
        ));
        items.push(Item::new(
            "Import from the workspace…",
            Action::FromWorkspace,
        ));
        #[cfg(feature = "moz-phab")]
        if self.cfg.reviews.source != crate::config::Source::None {
            items.push(Item::new("Pull from Phabricator…", Action::FromPhabricator));
        }
    }

    /// Stack `name` made, empty, on HEAD of the checkout stacked runs in,
    /// for the agent to make: shown, and a comment on it opened, to say
    /// what it should hold and ask the agent.
    fn agent_stack(&mut self, name: &str) {
        let at = self
            .db
            .repo
            .clone()
            .unwrap_or_else(|| self.checkout.clone());
        let Ok(base) = crate::git::rev_parse(&at, "HEAD") else {
            self.status = "not in a git repository: the agent's stack goes on HEAD of the checkout stacked runs in".into();
            return;
        };
        if self.edit(|db| db.new_stack(name, &base)).is_none() {
            return;
        }
        self.switch_stack(name);
        self.write(Target::Stack, Focus::List, "");
        self.status = format!(
            "the stack {name} is made, empty, on HEAD {}: say what the agent should make of it, then press Esc and choose Ask agent…",
            &base[..12.min(base.len())]
        );
    }

    /// What can be imported from the checkout stacked runs in, as a menu:
    /// its branch on what it is on, another branch, a range given by hand;
    /// and its staged and unstaged changes, if there are, each checked to go
    /// on top or not. None out of a git repository.
    fn workspace_menu(&self) -> Option<Menu> {
        let at = &self.checkout;
        crate::git::toplevel(at).ok()?;
        let (staged, unstaged) = crate::import::uncommitted(at);
        let with = (staged && self.import_with.0) || (unstaged && self.import_with.1);
        let here = crate::import::current_branch(at).unwrap_or_else(|| "HEAD".into());
        let mut items = Vec::new();
        match crate::import::upstream(at, None) {
            Some(up) => {
                let n = crate::import::count(at, &format!("{up}..HEAD")).unwrap_or(0);
                let label = format!("{here} on {up}: {n} commit{}", plural(n));
                items.push(
                    Item::new(label, Action::ImportRange(format!("{up}..HEAD")))
                        .when(n > 0 || with),
                );
            }
            None => items.push(
                Item::new(
                    format!("{here}, on no upstream, no origin/HEAD, no main"),
                    Action::Said,
                )
                .when(false),
            ),
        }
        items.push(Item::new("Another branch…", Action::ImportBranches));
        items.push(Item::new("A range…", Action::ImportByHand));
        items.push(Item::line());
        if staged {
            items.push(
                Item::new(
                    "With the staged changes on top, a patch of their own",
                    Action::ImportWith(true),
                )
                .checked(self.import_with.0),
            );
        }
        if unstaged {
            items.push(
                Item::new(
                    "With the unstaged changes on top, a patch of their own",
                    Action::ImportWith(false),
                )
                .checked(self.import_with.1),
            );
        }
        Some(Menu::new("import from the workspace", items, None))
    }

    /// The checkout's other branches, as a menu: each on what it is on, to
    /// import.
    fn branches_menu(&self) -> Menu {
        let at = &self.checkout;
        let here = crate::import::current_branch(at);
        let mut items: Vec<Item> = crate::import::branches(at)
            .into_iter()
            .filter(|b| Some(b) != here.as_ref())
            .map(|b| match crate::import::upstream(at, Some(&b)) {
                Some(up) => {
                    let n = crate::import::count(at, &format!("{up}..{b}")).unwrap_or(0);
                    Item::new(
                        format!("{b} on {up}: {n} commit{}", plural(n)),
                        Action::ImportRange(format!("{up}..{b}")),
                    )
                    .when(n > 0)
                }
                None => Item::new(format!("{b}, on nothing"), Action::Said).when(false),
            })
            .collect();
        if items.is_empty() {
            items.push(Item::new("no other branch", Action::Said).when(false));
        }
        Menu::new("another branch of the workspace", items, None)
    }

    /// Range `spec` of the checkout read, to see before it is imported: its
    /// commits, and the changes checked to go on top when it ends at the
    /// checkout's HEAD; the stack it makes named after the branch it ends
    /// at, as no stack is.
    fn plan_range(&mut self, spec: &str) {
        let at = self
            .db
            .repo
            .clone()
            .unwrap_or_else(|| self.checkout.clone());
        let (_, tip) = crate::import::ends(spec);
        let head = crate::git::rev_parse(&at, "HEAD").ok();
        let at_head = head.is_some() && crate::git::rev_parse(&at, &tip).ok() == head;
        let (staged, unstaged) = if at_head {
            self.import_with
        } else {
            (false, false)
        };
        let read = crate::import::read_range(&at, spec, staged, unstaged);
        let read = match read {
            Ok(r) => r,
            Err(e) => {
                self.status = e.0;
                return;
            }
        };
        if read.drafts.is_empty() {
            self.status = format!("nothing to import in {}", spec.trim());
            return;
        }
        let want = if tip == "HEAD" {
            crate::import::current_branch(&at)
        } else {
            crate::import::branches(&at).into_iter().find(|b| *b == tip)
        };
        self.planned = Some(Planned {
            from: spec.trim().to_string(),
            name: crate::import::free_name(&self.db, want.as_deref().unwrap_or("stack")),
            drafts: read.drafts,
            base: read.base,
        });
        self.mode = Mode::Menu(self.preview_menu());
    }

    /// The import read, as a menu: the patches it makes, bottom first, on
    /// what; to make it, or to name its stack otherwise.
    fn preview_menu(&self) -> Menu {
        let Some(p) = &self.planned else {
            return Menu::new("nothing to import", vec![], None);
        };
        let mut items: Vec<Item> = p
            .drafts
            .iter()
            .enumerate()
            .map(|(k, d)| Item::new(format!("{} {}", k + 1, d.title()), Action::Said).when(false))
            .collect();
        items.push(Item::line());
        items.push(Item::new(
            format!("Import it as {}", p.name),
            Action::ImportIt,
        ));
        items.push(Item::new("Name it otherwise…", Action::NameImport));
        let n = p.drafts.len();
        let title = format!(
            "{n} patch{} from {}, on {}",
            if n == 1 { "" } else { "es" },
            p.from,
            &p.base[..12.min(p.base.len())]
        );
        Menu::new(title, items, None)
    }

    /// The import seen, made: its stack shown. Into a new stack only: a
    /// stack named so meanwhile is not imported into, as that would edit it
    /// by hand unasked.
    fn import_planned(&mut self) {
        let Some(p) = self.planned.clone() else {
            return;
        };
        let (name, from, n) = (p.name.clone(), p.from.clone(), p.drafts.len());
        let made = self.edit(|db| {
            if let Some(why) = crate::import::name_wrong(db, &p.name) {
                return crate::db::err(why);
            }
            crate::ops::import(db, &p.name, p.drafts, false, Some(p.base))
        });
        if made.is_some() {
            self.planned = None;
            self.switch_stack(&name);
            self.status = format!(
                "imported {n} patch{} from {from} as {name}",
                if n == 1 { "" } else { "es" }
            );
        }
    }

    /// A line to type, for what `asking` asks, `text` typed already: what it
    /// gives said.
    fn prompt(&mut self, asking: Asking, text: &str) {
        let (said, ok) = self.prompt_said(asking, text);
        self.mode = Mode::Prompt(Box::new(Prompt {
            ed: Editor::new(text).single(),
            asking,
            said,
            ok,
        }));
    }

    /// What `text`, typed for what `asking` asks, gives, said; and whether
    /// Enter takes it.
    fn prompt_said(&self, asking: Asking, text: &str) -> (String, bool) {
        match asking {
            Asking::Range => crate::import::check_range(&self.checkout, text),
            Asking::Workspace => match ask::workspace_name_ok(text.trim()) {
                true => (format!("the workspace {}", text.trim()), true),
                false => (
                    "a name of letters, digits, . _ and -, not starting with . or -".into(),
                    false,
                ),
            },
            Asking::ImportName | Asking::AgentName => {
                match crate::import::name_wrong(&self.db, text) {
                    Some(why) => (why, false),
                    None => (format!("the stack {}", text.trim()), true),
                }
            }
            // A revision a stack holds already: pulled there.
            #[cfg(feature = "moz-phab")]
            Asking::Revision => match crate::phab::revision_named(text) {
                Some((rev, link)) => match review::held_by(&self.db, &rev, link.as_deref()) {
                    Some(why) => (why, false),
                    None => (
                        format!("{rev}, with the revisions it stacks on and those stacked on it"),
                        true,
                    ),
                },
                None => ("give a revision: D123, or its link".into(), false),
            },
            Asking::Setting => self.setting_said(text),
        }
    }

    /// A key while a line is typed: Enter takes it, once it can be taken;
    /// Esc goes back; any other edits it, what it gives said again.
    fn prompt_key(&mut self, mut p: Prompt, k: KeyEvent) -> Effect {
        match k.code {
            KeyCode::Esc => match p.asking {
                Asking::Range => self.mode = self.workspace_menu().map_or(Mode::Normal, Mode::Menu),
                Asking::ImportName => self.mode = Mode::Menu(self.preview_menu()),
                Asking::AgentName => self.mode = Mode::Normal,
                Asking::Workspace => self.mode = Mode::Normal,
                #[cfg(feature = "moz-phab")]
                Asking::Revision => self.mode = Mode::Normal,
                Asking::Setting => self.setting_untyped(),
            },
            // A setting's value, as it is typed: written in its file.
            KeyCode::Enter if p.ok && p.asking == Asking::Setting => {
                self.setting_typed(&p.ed.text())
            }
            KeyCode::Enter if p.ok => {
                let text = p.ed.text().trim().to_string();
                match p.asking {
                    Asking::Setting => {}
                    Asking::Range => return self.perform(Action::ImportRange(text)),
                    Asking::ImportName => {
                        if let Some(planned) = &mut self.planned {
                            planned.name = text;
                        }
                        self.mode = Mode::Menu(self.preview_menu());
                    }
                    Asking::AgentName => self.agent_stack(&text),
                    Asking::Workspace => self.ask_in(text),
                    #[cfg(feature = "moz-phab")]
                    Asking::Revision => {
                        self.mode = Mode::Normal;
                        self.pull_new_stack(&text);
                    }
                }
            }
            KeyCode::Enter => {
                self.status = p.said.clone();
                self.mode = Mode::Prompt(Box::new(p));
            }
            _ => {
                p.ed.key(k);
                (p.said, p.ok) = self.prompt_said(p.asking, &p.ed.text());
                self.mode = Mode::Prompt(Box::new(p));
            }
        }
        Effect::None
    }

    /// The line being typed, in a box over the screen, what it gives said
    /// at its foot; where the cursor goes.
    fn draw_prompt(&self, buf: &mut Buffer, area: Rect) -> Option<(u16, u16)> {
        let Mode::Prompt(p) = &self.mode else {
            return None;
        };
        let (w, h) = (area.width as usize, area.height as usize);
        let bw = (w * 9 / 10).clamp(30.min(w), 100.min(w));
        let (x, y) = (w.saturating_sub(bw) / 2, h.saturating_sub(3) / 2);
        spot_in(&self.spots, area, (x, y, bw, 3), Spot::Box);
        let foot = match p.ok {
            true => format!("{} · enter: {} · esc: back", p.said, p.asking.does()),
            false => format!("{} · esc: back", p.said),
        };
        let title = match p.asking {
            Asking::Setting => self.setting_title(),
            a => a.title().to_string(),
        };
        let cursor = p.ed.draw(buf, area, x, y, bw, 3, &title, &foot);
        // A secret's: each character typed drawn as a dot, never as it is.
        if p.asking == Asking::Setting && self.typing_secret() {
            for col in x + 1..(x + bw).saturating_sub(1) {
                let (cx, cy) = (area.x + col as u16, area.y + y as u16 + 1);
                if buf.area.contains(ratatui::layout::Position::new(cx, cy))
                    && buf[(cx, cy)].symbol() != " "
                {
                    buf[(cx, cy)].set_symbol("•");
                }
            }
        }
        Some(cursor)
    }

    /// The lines, or the web link, being named, in a box over the screen;
    /// where the cursor goes.
    fn draw_lines(&self, buf: &mut Buffer, area: Rect) -> Option<(u16, u16)> {
        let Mode::Lines(l) = &self.mode else {
            return None;
        };
        let (w, h) = (area.width as usize, area.height as usize);
        let bw = (w * 9 / 10).clamp(30.min(w), 100.min(w));
        let (x, y) = (w.saturating_sub(bw) / 2, h.saturating_sub(3) / 2);
        spot_in(&self.spots, area, (x, y, bw, 3), Spot::Box);
        let title = match l.link {
            true => "a web link, to attach: https://example.com/a/b",
            false => "lines of a file, to attach: a.txt:120-140,200-210 @2",
        };
        Some(l.ed.draw(buf, area, x, y, bw, 3, title, "enter: attach · esc: back"))
    }

    /// Opens the editor for `target`, in `pane`.
    fn write(&mut self, target: Target, pane: Focus, text: &str) {
        let mut held = None;
        if let Target::Reply { change, id }
        | Target::Edit { change, id }
        | Target::Turn { change, id, .. }
        | Target::Rewind { change, id, .. } = &target
        {
            let (change, id) = (change.clone(), id.clone());
            if let Some(why) = self.locked(&change, &id) {
                self.status = why;
                return;
            }
            // A comment collapsed is expanded to be written on: what it says
            // is in sight.
            if self.db.collapsed(&change, &id) {
                self.edit(|db| db.set_collapsed(&change, &id, false));
            }
            // Off the agent's queue meanwhile, so that the agent does not
            // take it as it was.
            held = self
                .db
                .note(&change, &id)
                .and_then(|c| c.queued.clone())
                .filter(|q| !q.batched());
            if held.is_some() {
                if let Err(e) = ask::unsend(&self.path, &[(change, id)]) {
                    self.status = e.0;
                    return;
                }
                self.reload();
            }
        }
        let mut ed = Editor::new(text);
        // Nothing open on the line, and nothing written yet: the comment
        // last closed there shows, dimmed, until you write.
        if text.is_empty()
            && let Some(n) = self.closed_here(&target)
        {
            ed = ed.with_ghost(crate::thread::said_lines(&n.text));
        }
        let attached = self.attached_of(&target);
        let mut e = Edit {
            ed,
            target,
            pane,
            held,
            attached,
            given: 0,
        };
        self.show_attached(&mut e);
        self.mode = Mode::Edit(Box::new(e));
    }

    /// The comment last closed on the line a new comment goes on (a line,
    /// or a patch's title), as it was, when none is open there.
    fn closed_here(&self, target: &Target) -> Option<Note> {
        let (change, line) = match target {
            Target::Line { change, key, .. } => (change.clone(), key.clone()),
            Target::Patch(change) => {
                let p = self
                    .current()?
                    .patches
                    .iter()
                    .map(|id| self.db.patch(id))
                    .find(|p| p.change == *change)?;
                (change.clone(), title_key(p))
            }
            _ => return None,
        };
        // No comment was ever on the line: none was closed there.
        if !self.db.ever_on(&change, &line) || self.db.notes(&change).iter().any(|n| n.line == line)
        {
            return None;
        }
        self.db
            .deleted_notes(&self.stack, &change)
            .into_iter()
            .filter(|(_, n)| n.line == line)
            .max_by_key(|(rev, _)| *rev)
            .map(|(_, n)| n)
    }

    /// Why comment (change, id) cannot be written on now, if it cannot:
    /// the agent is working on it, and its reply is to what it was asked.
    fn locked(&self, change: &str, id: &str) -> Option<String> {
        let key = (change.to_string(), id.to_string());
        if let Some((_, run)) = self.busy().get(&key) {
            if let Some(w) = self.db.git_worktree_locked_cache_of(run) {
                return Some(format!(
                    "this comment's workspace is kept for you in {w}: unlock the workspace first, from the comment's menu, to write on it"
                ));
            }
            if let Some(stop) = self.push_stop_said(run) {
                return Some(format!(
                    "this comment's try push is under way: {stop} first, from the comment's menu, to write on it"
                ));
            }
            return Some("the agent is working on this comment: wait for its reply to land".into());
        }
        self.held_replies().contains_key(&key).then(|| {
            "the agent's reply to this comment waits for your review: review it first".to_string()
        })
    }

    /// Why what is written for `t` cannot be saved now, if it cannot.
    fn locked_target(&self, t: &Target) -> Option<String> {
        match t {
            Target::Reply { change, id }
            | Target::Edit { change, id }
            | Target::Turn { change, id, .. }
            | Target::Rewind { change, id, .. } => self.locked(change, id),
            _ => None,
        }
    }

    /// Saves `text` where `target` says: a new comment, or your turn of the
    /// thread. The comment, (change, id).
    pub fn save(&mut self, target: &Target, text: &str) -> Option<(String, String)> {
        self.save_with(target, text, None)
    }

    /// As `save`, the comment's references attached as `attached` says.
    pub fn save_attached(
        &mut self,
        target: &Target,
        text: &str,
        attached: &[crate::refs::Attached],
    ) -> Option<(String, String)> {
        self.save_with(target, text, self.attachable(target).then_some(attached))
    }

    /// As `save`, with the references `attached` to the comment, if it
    /// says: else those it has.
    fn save_with(
        &mut self,
        target: &Target,
        text: &str,
        attached: Option<&[crate::refs::Attached]>,
    ) -> Option<(String, String)> {
        if text.trim().is_empty() {
            return None;
        }
        let name = self.stack.clone();
        let text = text.trim().to_string();
        let stamp = crate::db::unique();
        // Written in the review of landed work: it goes back to the agent
        // with that work.
        let review = (self.screen == Screen::Review)
            .then(|| self.reviewing.as_ref().map(|rv| rv.run.clone()))
            .flatten();
        // There, a comment of yours on the line that is not of the work is
        // not written on: what you write is a comment of its own.
        let apart = match target {
            Target::Line { change, key, .. } if review.is_some() => self
                .db
                .note(change, key)
                .is_some_and(|n| !self.review_shows(n)),
            _ => false,
        };
        let mut detached = vec![];
        let saved = self.edit(|db| {
            let note = match target {
                Target::Stack => Note {
                    change: stack_change(&name),
                    id: format!("s{stamp}"),
                    text: crate::thread::yours(&text),
                    ..Default::default()
                },
                Target::Patch(change) => {
                    let p = db
                        .stack(&name)?
                        .patches
                        .iter()
                        .map(|id| db.patch(id))
                        .find(|p| p.change == *change)
                        .cloned()
                        .ok_or_else(|| {
                            crate::db::Error("its patch is no longer in the stack".into())
                        })?;
                    Note {
                        change: change.clone(),
                        id: format!("p{stamp}"),
                        line: title_key(&p),
                        text: crate::thread::yours(&text),
                        file: MSG_PATH.into(),
                        preview: p.title().chars().take(80).collect(),
                        ..Default::default()
                    }
                }
                Target::Line {
                    change,
                    key,
                    file,
                    preview,
                } => match db.note(change, key).cloned().filter(|_| !apart) {
                    Some(n) => Note {
                        text: append_turn(&n.text, Role::You, &text, None),
                        failed: None,
                        ..n
                    },
                    None => Note {
                        change: change.clone(),
                        id: if apart {
                            format!("l{stamp}")
                        } else {
                            key.clone()
                        },
                        line: key.clone(),
                        text: crate::thread::yours(&text),
                        file: file.clone(),
                        preview: preview.clone(),
                        ..Default::default()
                    },
                },
                Target::Reply { change, id } => {
                    // In a review, one the work opened: in the stack's
                    // comments from now on, your reply its next turn.
                    let opened = || {
                        let h = db.run(review.as_deref()?)?.held.as_ref()?;
                        h.opened
                            .iter()
                            .find(|n| n.change == *change && n.id == *id)
                            .cloned()
                    };
                    let n = db
                        .note(change, id)
                        .cloned()
                        .or_else(opened)
                        .ok_or_else(|| crate::db::Error("the comment is gone".into()))?;
                    Note {
                        text: append_turn(&n.text, Role::You, &text, None),
                        failed: None,
                        ..n
                    }
                }
                Target::Edit { change, id } => {
                    let n = db
                        .note(change, id)
                        .cloned()
                        .ok_or_else(|| crate::db::Error("the comment is gone".into()))?;
                    // Answered meanwhile, it is a reply. Written again, it
                    // keeps the references it attaches.
                    let body = crate::refs::kept(&last_mine(&n.text).unwrap_or_default(), &text);
                    let text = replace_last_turn(&n.text, &body)
                        .unwrap_or_else(|| append_turn(&n.text, Role::You, &text, None));
                    if text == n.text && attached.is_none_or(|a| a == n.attached) {
                        return Ok((change.clone(), id.clone()));
                    }
                    Note {
                        text,
                        failed: None,
                        ..n
                    }
                }
                Target::Rewind { change, id, from } => {
                    let n = db
                        .note(change, id)
                        .cloned()
                        .ok_or_else(|| crate::db::Error("the comment is gone".into()))?;
                    let body = without_written(&text, &rewind_written(&n.text, *from));
                    let text = crate::thread::rewind(&n.text, *from, &body).ok_or_else(|| {
                        crate::db::Error(
                            "nothing was written: the conversation is as it was".into(),
                        )
                    })?;
                    Note {
                        text,
                        failed: None,
                        ..n
                    }
                }
                Target::Turn { change, id, turn } => {
                    let n = db
                        .note(change, id)
                        .cloned()
                        .ok_or_else(|| crate::db::Error("the comment is gone".into()))?;
                    let was = all_turns(&n.text)
                        .into_iter()
                        .nth(*turn)
                        .map(|t| t.body)
                        .unwrap_or_default();
                    let text = edit_turn(&n.text, *turn, &crate::refs::kept(&was, &text))
                        .ok_or_else(|| {
                            crate::db::Error("the turn you edited was deleted meanwhile".into())
                        })?;
                    if text == n.text && attached.is_none_or(|a| a == n.attached) {
                        return Ok((change.clone(), id.clone()));
                    }
                    Note {
                        text,
                        failed: None,
                        ..n
                    }
                }
                Target::About(rev) => Note {
                    change: stack_change(&name),
                    id: format!("h{stamp}"),
                    text: crate::thread::yours(&text),
                    preview: crate::history::entries(db, &name)
                        .into_iter()
                        .find(|e| e.rev == *rev)
                        .map_or(format!("@{rev}"), |e| e.text.chars().take(80).collect()),
                    about: Some(*rev),
                    ..Default::default()
                },
                // Your answer to a reply, in its review: held with the reply.
                Target::Answer { run, k } => {
                    crate::held::answer(db, run, *k, &text)?;
                    let rp = db
                        .run(run)
                        .and_then(|r| r.held.as_ref()?.replies.get(*k).cloned());
                    return rp
                        .map(|rp| (rp.change, rp.id))
                        .ok_or_else(|| crate::db::Error("the reply is gone".into()));
                }
                // Your answer to why a task was selected, in its review: held
                // with the task. The comment it goes back with, the first that
                // asked.
                #[cfg(feature = "try-push")]
                Target::TaskAnswer { run, k } => {
                    crate::held::answer_task(db, run, *k, &text)?;
                    let asked = db
                        .run(run)
                        .and_then(|r| crate::held::asking_of(r).into_iter().next());
                    return Ok(asked.unwrap_or_else(|| (stack_change(&name), format!("task {k}"))));
                }
                // Your answer to what the agent said of a tool it could not
                // use, in its review: held with the tool, as a task's is.
                Target::ToolAnswer { run, k } => {
                    crate::held::answer_tool(db, run, *k, &text)?;
                    let asked = db
                        .run(run)
                        .and_then(|r| crate::held::asking_of(r).into_iter().next());
                    return Ok(asked.unwrap_or_else(|| (stack_change(&name), format!("tool {k}"))));
                }
            };
            let mut note = Note {
                review: review.clone().or(note.review),
                attached: attached.map_or(note.attached, <[_]>::to_vec),
                ..note
            };
            // What the comment no longer names, rewound or edited, is
            // detached.
            if let Some(was) = db.note(&note.change, &note.id) {
                let waiting = crate::refs::waiting(db, &note.change, &note.id);
                detached = crate::refs::settle(was, &mut note, waiting.as_deref());
            }
            let at = (note.change.clone(), note.id.clone());
            db.set_note(note)?;
            Ok(at)
        });
        if saved.is_some() && review.is_some() {
            self.status = "saved in the review, marked save: it stays open once the review closes; Enter on its line under \"what you wrote\" marks it send back".into();
        }
        self.detached = if saved.is_some() { detached } else { vec![] };
        saved
    }

    /// The status line told of the references the last save detached, as
    /// nothing named them any more: after what it says of the save.
    fn say_detached(&mut self) {
        let ns = std::mem::take(&mut self.detached);
        if ns.is_empty() {
            return;
        }
        let said = crate::refs::detached_said(&ns);
        self.status = match self.status.is_empty() {
            true => said,
            false => format!("{}; {said}", self.status),
        };
    }

    /// Puts `notes` in the stack's batch, to the whole stack if `whole`,
    /// with `model` if one is given and at `effort`: they wait there until
    /// the banner sends the batch.
    fn batch(
        &mut self,
        notes: Vec<(String, String)>,
        way: Way,
        whole: bool,
        model: Option<Model>,
        effort: Effort,
        workspace: Option<String>,
    ) {
        let done = ask::batch(
            &self.path,
            &self.stack,
            &notes,
            way,
            whole,
            model,
            effort,
            workspace.as_deref(),
        );
        self.reload();
        if let Err(e) = done {
            self.status = e.0;
            return;
        }
        let said = if whole { crate::db::WHOLE } else { way.said() };
        let n = self.batched_count();
        self.status = format!(
            "batched ({said}): {n} ask{} in the batch, which the banner sends",
            plural(n)
        );
    }

    /// Sends the batch of what is asked in `way`: together, or with `fan`
    /// each on its own; with `model`, else each with the model it was
    /// batched with; at `effort`, else each at the effort it was batched
    /// at. They are started away from the screen.
    fn send_batch(&mut self, way: Way, fan: bool, model: Option<Model>, effort: Option<Effort>) {
        let sent = ask::batched(&self.db, &self.stack, way);
        let done = ask::release_batch(&self.path, &self.stack, way, fan, model, effort);
        self.reload();
        let (n, refused) = match done {
            Ok(done) => done,
            Err(e) => {
                self.status = e.0;
                return;
            }
        };
        // Those it refused, said: each stays a comment, its ask failed.
        let not_sent = refused.first().map(|(_, why)| {
            format!(
                "{} comment{} not sent: {why}",
                refused.len(),
                plural(refused.len())
            )
        });
        if n == 0
            && let Some(said) = &not_sent
        {
            self.status = said.clone();
            return;
        }
        // As they went: the whole stack, if any of them did.
        let whole = sent.iter().any(|((c, i), _)| {
            self.db
                .note(c, i)
                .and_then(|n| n.queued.as_ref())
                .is_some_and(|q| q.stack)
        });
        let said = if whole && way == Way::Change {
            crate::db::WHOLE
        } else {
            way.said()
        };
        let how = match (way, fan) {
            (Way::Test, _) => format!(
                "{n} build{} and test{}, each on its own",
                plural(n),
                plural(n)
            ),
            #[cfg(feature = "try-push")]
            (Way::Try, _) => format!(
                "{n} try push{}, each on its own",
                if n == 1 { "" } else { "es" }
            ),
            #[cfg(feature = "moz-phab")]
            (Way::Bug, _) => format!("{n} bug{} to draft, each on its own", plural(n)),
            (_, true) => format!("{n} question{}, an agent each", plural(n)),
            _ => format!("{n} comment{} to a single agent", plural(n)),
        };
        self.status = match ask::waits_on(&self.db, &self.stack, way) {
            None => format!("sent the batch ({said}): {how}"),
            Some(w) => format!("sent the batch ({said}): {how}, ready, it goes {w}"),
        };
        if let Some(said) = not_sent {
            self.status = format!("{}; {said}", self.status);
        }
        self.launch();
    }

    /// From the banner's menu: comment (change, id) put in the batch, as it
    /// was last asked (`way_for`), with the model and at the effort it was
    /// last asked with, else those the ask dialog opens with
    /// (`agent.ask_model`, `agent.ask_effort`) and, for the effort, high;
    /// or taken out. The menu open again on it.
    fn toggle_batched(&mut self, change: &str, id: &str) {
        let Some(n) = self.db.note(change, id).cloned() else {
            return;
        };
        let at = [(change.to_string(), id.to_string())];
        let done = match &n.queued {
            Some(q) if q.batched() => ask::unsend(&self.path, &at),
            _ => {
                let (way, whole) = self.way_for(&n);
                let last = self.db.last_queued(change, id);
                let effort = last
                    .and_then(|q| q.effort)
                    .or(self.cfg.agent.ask_effort)
                    .unwrap_or_default();
                let model = last
                    .and_then(|q| q.model.as_deref().and_then(Model::parse))
                    .or(self.cfg.agent.ask_model);
                let workspace = last.and_then(|q| q.workspace.clone());
                ask::batch(
                    &self.path,
                    &self.stack,
                    &at,
                    way,
                    whole,
                    model,
                    effort,
                    workspace.as_deref(),
                )
            }
        };
        self.reload();
        if let Err(e) = done {
            self.status = e.0;
        }
        let mut m = self.main_menu();
        if let Some(k) = m
            .items
            .iter()
            .position(|i| i.action == Action::Toggle(change.to_string(), id.to_string()))
        {
            m.sel = k;
        }
        self.mode = Mode::Menu(m);
    }

    /// How comment `n` is asked once checked in the banner's menu: as it was
    /// last batched or asked, if it was and that fits it (the whole stack,
    /// for a patch's; build and test, and a try push, for the stack's or a
    /// patch's as a whole); else to change the code; on the history, to
    /// answer only. One on a line last batched as a try push, as an older
    /// stacked let it be, is asked so again: the batch refuses it, saying
    /// why.
    fn way_for(&self, n: &Note) -> (Way, bool) {
        if n.about.is_some() {
            return (Way::Answer, false);
        }
        let fits =
            |way: Way, whole: bool| ask::fits_way(&self.db, n, way) && !(whole && n.on_stack());
        let last = self.db.last_queued(&n.change, &n.id).cloned();
        if let Some(q) = &last
            && fits(q.way, q.stack)
        {
            return (q.way, q.stack);
        }
        #[cfg(feature = "try-push")]
        if last.is_some_and(|q| q.way == Way::Try) {
            return (Way::Try, false);
        }
        (Way::Change, false)
    }

    /// Puts `notes` on the agent's queue, to the whole stack if `whole`,
    /// with `model` if one is given and at `effort`; they are started away
    /// from the screen, the first ask as any other, with no setup before
    /// it.
    fn send(
        &mut self,
        notes: Vec<(String, String)>,
        way: Way,
        whole: bool,
        model: Option<Model>,
        effort: Effort,
        workspace: Option<String>,
    ) {
        let n = notes.len();
        let queued = ask::queue(
            &self.path,
            &self.stack,
            &notes,
            way,
            whole,
            model,
            effort,
            workspace.as_deref(),
        );
        if let Err(e) = queued {
            self.status = e.0;
            self.reload();
            return;
        }
        self.reload();
        let said = if whole { crate::db::WHOLE } else { way.said() };
        self.status = match ask::waits_on(&self.db, &self.stack, way) {
            None => format!(
                "asked the agent about {n} comment{} ({said}): it is on it",
                plural(n)
            ),
            Some(w) => format!(
                "asked the agent about {n} comment{} ({said}): ready, it goes {w}",
                plural(n)
            ),
        };
        self.launch();
    }

    /// Goes to comment `id` on `change`: its patch, or the stack, and its
    /// first row.
    fn go_to(&mut self, change: &str, id: &str) {
        self.screen = Screen::Main;
        // On HEAD's commit: HEAD's interdiff, where it is under its line.
        let head = self.head_here().map(|h| h.commit.clone());
        if change == stack_change(&self.stack)
            && head.is_some()
            && self.db.note(change, id).and_then(Note::on_commit) == head.as_deref()
        {
            self.pick_head_row();
        } else if change == stack_change(&self.stack) {
            self.on_stack = true;
        } else if let Some(at) = self.current().and_then(|s| {
            s.patches
                .iter()
                .position(|p| self.db.patch(p).change == change)
        }) {
            self.on_stack = false;
            self.head_row = false;
            self.sel = at;
        } else {
            self.status = "that comment's patch is no longer in the stack".into();
            return;
        }
        self.built = None;
        self.want = Some(Want::Note(id.into()));
        self.focus = Focus::Diff;
    }

    /// Goes to the line `key` of the patch of `change`.
    fn go_to_patch_line(&mut self, change: &str, key: &str) {
        self.go_to_patch_want(change, Want::Line(key.into()));
    }

    /// Goes to the patch of `change`, the cursor where `want` says.
    fn go_to_patch_want(&mut self, change: &str, want: Want) {
        let Some(at) = self.current().and_then(|s| {
            s.patches
                .iter()
                .position(|p| self.db.patch(p).change == change)
        }) else {
            self.status = "its patch is no longer in the stack".into();
            return;
        };
        self.screen = Screen::Main;
        self.on_stack = false;
        self.head_row = false;
        self.sel = at;
        self.built = None;
        self.want = Some(want);
        self.focus = Focus::Diff;
    }

    /// Stack `name` the current one: its patches pane where it was, else on
    /// its first patch.
    fn switch_stack(&mut self, name: &str) {
        self.keep_list_of_patches();
        self.stack = name.to_string();
        self.patches_top = None;
        self.back_to_list_of_patches();
        self.built = None;
        self.show = self
            .db
            .view(&self.stack)
            .and_then(Show::parse)
            .unwrap_or(Show::All);
        self.judge();
        self.precreate();
    }

    /// Where a database trimmed from `rev` on is written: by this one, a
    /// name not taken.
    fn trimmed_path(&self, rev: usize) -> PathBuf {
        let dir = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let stem = self
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let ext = self
            .path
            .extension()
            .map_or("jsonl".into(), |e| e.to_string_lossy().into_owned());
        (1..)
            .map(|n| {
                let n = if n == 1 {
                    String::new()
                } else {
                    format!("-{n}")
                };
                dir.join(format!("{stem}-from-{rev}{n}.{ext}"))
            })
            .find(|p| !p.exists())
            .unwrap()
    }

    fn open_list(&mut self, screen: Screen) {
        self.screen = screen;
        self.pick = 0;
        self.pick_top = 0;
        self.hist_rev = None;
        self.hist_focus = HistFocus::List;
        self.hist_cursor = 0;
        self.hist_top = 0;
        if screen == Screen::Tree {
            let head = self.db.head(&self.stack).map(|(r, _)| r);
            self.pick = tree::graph(&self.db, &self.stack)
                .iter()
                .position(|l| Some(l.rev) == head)
                .unwrap_or(0);
        }
        if screen == Screen::Stacks {
            self.pick = self
                .db
                .stacks()
                .iter()
                .position(|s| s.name == self.stack)
                .unwrap_or(0);
        }
        self.back_to_list();
    }

    /// Web link `url`, shown whole in the preview's box, with what Enter
    /// does there: open it in the browser.
    fn show_link(&mut self, url: String) {
        self.mode = Mode::Preview(Box::new(Preview {
            title: "a web link".into(),
            lines: vec![
                vec![(url.clone(), Style::new().add_modifier(Modifier::UNDERLINED))],
                vec![],
                vec![(
                    "Enter opens it in your browser · Esc back".into(),
                    color::dim(),
                )],
            ],
            top: 0,
            jump: Jump::Link(url),
        }));
    }

    /// Web link `url` opened in the browser, away from the screen, by the
    /// program that opens links (`refs::opener`), else as the system opens
    /// one (`refs::open_url`): the status line says it was, or why it could
    /// not be.
    fn open_link(&mut self, url: String) {
        if self.bg.doing.contains(&OPENING) {
            self.status = "a link is being opened already: wait for it".into();
            return;
        }
        self.bg.doing.push(OPENING);
        self.status = format!("opening {url}…");
        self.spawn(move || Done::Said(OPENING, crate::refs::open_link(&url)));
    }

    /// The lines of a commit message the cursor is on, each as it is written,
    /// wherever a screen puts its cursor on one: in the middle, a line of the
    /// patch's message, commenting or reading; in the review of landed work,
    /// one of a patch looked at closer, or of the message part of an
    /// interdiff in the stack diff, both versions' when the interdiffs are
    /// side by side; in the history's stack diff, the same; in what a submit
    /// sends, one of the title and summary, both sides' when they are side
    /// by side. None elsewhere: the versions of a patch have their cursor on
    /// a version.
    fn message_lines_here(&self) -> Vec<String> {
        match self.screen {
            Screen::Main => self.middle_message_line().into_iter().collect(),
            Screen::Review => self.review_message_lines(),
            Screen::History => self.history_message_lines(),
            #[cfg(feature = "moz-phab")]
            Screen::Submit => self.submit_message_lines(),
            _ => Vec::new(),
        }
    }

    /// The line of the patch's message the middle's cursor is on, as it is
    /// written.
    fn middle_message_line(&self) -> Option<String> {
        if self.on_banner || self.no_patch() || self.focus != Focus::Diff {
            return None;
        }
        let row = self
            .rows
            .get(self.cursor)
            .filter(|r| r.kind == Kind::Msg && r.note.is_none())?;
        let id = self.patch_id().filter(|id| self.middle_on(id))?;
        self.db
            .patch(&id)
            .message
            .split('\n')
            .nth(row.msg_at?)
            .map(String::from)
    }

    /// The lines of a message the cursor is on in the history's stack diff,
    /// each as it is written (`message_line_of`): one, or, side by side, one
    /// of each version's, each once.
    fn history_message_lines(&self) -> Vec<String> {
        let Some((_, Some(to), ..)) = self
            .hist_built
            .filter(|_| self.hist_focus == HistFocus::Diff)
        else {
            return Vec::new();
        };
        let Ok(after) = self.db.node(to) else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for &k in self
            .hist_of
            .get(self.hist_cursor)
            .into_iter()
            .flat_map(|s| &s.shows)
        {
            if let Some(line) =
                message_line_of(&self.db, &self.hist_diff, after, k).filter(|l| !out.contains(l))
            {
                out.push(line);
            }
        }
        out
    }

    /// The links of the lines of a commit message the cursor is on, each
    /// once, as the settings say where bugs and revisions are
    /// (`links::of_line`).
    pub fn links_here(&self) -> Vec<crate::links::Link> {
        let mut out: Vec<crate::links::Link> = Vec::new();
        for line in self.message_lines_here() {
            for l in crate::links::of_line(&line, &self.cfg.reviews) {
                if !out.iter().any(|o| o.url == l.url) {
                    out.push(l);
                }
            }
        }
        out
    }

    /// The menu's item for link `l`: `Open bug 1234567 in your browser`,
    /// `Open D123 in your browser`, the web link, or a markdown link's text
    /// in quotes (`Open "the docs" in your browser`), either shortened to
    /// fit the screen.
    fn link_item(&self, l: &crate::links::Link) -> Item {
        let room = self.body_w.saturating_sub(28).clamp(16, 60);
        let shown = match l.what {
            crate::links::What::Web => short(&l.url, room),
            crate::links::What::Named => format!("\"{}\"", short(&l.said, room)),
            _ => l.said.clone(),
        };
        Item::new(
            format!("Open {shown} in your browser"),
            Action::OpenLink(l.url.clone()),
        )
    }

    /// The menu's items for the links of the line of a commit message the
    /// cursor is on: one for each, which opens it in your browser.
    fn link_items(&self) -> Vec<Item> {
        self.links_here()
            .iter()
            .map(|l| self.link_item(l))
            .collect()
    }

    /// The line of comment `c`'s text the cursor is on, as it is written,
    /// when it is prose, not a line of a code block: in the middle, the line
    /// a row of the comment draws, every piece of a line folded the same, or
    /// the first line a comment collapsed says; in the comments pane
    /// expanded, the first line of what was said last, which the pane shows
    /// under the comment. None elsewhere: in the comments pane compact, no
    /// line of the comment is under the cursor.
    fn comment_line_here(&self, c: &Note) -> Option<String> {
        match self.focus {
            Focus::Diff => self
                .rows
                .get(self.cursor)
                .filter(|r| r.note.as_deref() == Some(c.id.as_str()))?
                .prose
                .clone(),
            Focus::Notes if self.comments == Pane::Expanded => {
                let last = thread_turns(&c.text).pop()?;
                crate::markdown::first_prose(&last.body).map(String::from)
            }
            _ => None,
        }
    }

    /// The menu's items for the links of the line of comment `c`'s text the
    /// cursor is on (`comment_line_here`): one for each, as a line of a
    /// commit message has, which opens it in your browser.
    fn comment_link_items(&self, c: &Note) -> Vec<Item> {
        let Some(line) = self.comment_line_here(c) else {
            return Vec::new();
        };
        crate::links::of_line(&line, &self.cfg.reviews)
            .iter()
            .map(|l| self.link_item(l))
            .collect()
    }

    /// The key that opens links (`o`): on a line of a commit message, its
    /// link opened in your browser, as its item does; of several, the menu
    /// of them; of none, said. Elsewhere, nothing.
    fn open_here(&mut self) -> Effect {
        if self.message_lines_here().is_empty() {
            return Effect::None;
        }
        let items = self.link_items();
        match items.as_slice() {
            [] => {
                self.status = match cfg!(feature = "moz-phab") {
                    true => "this line of the message names no bug, no revision and no web link to open in your browser".into(),
                    false => "this line of the message has no web link to open in your browser".into(),
                };
            }
            [one] => return self.perform(one.action.clone()),
            _ => self.mode = Mode::Menu(Menu::new("the links of this line", items, None)),
        }
        Effect::None
    }

    /// What the bottom bar says of the key that opens links, on a line of a
    /// commit message that has some: `o: open bug 1234567 · `.
    fn open_hint(&self) -> String {
        let o = self.cfg.keys.label(crate::keys::Key::OpenLink);
        match self.links_here().as_slice() {
            [] => String::new(),
            [l] if matches!(l.what, crate::links::What::Web | crate::links::What::Named) => {
                format!("{o}: open the link · ")
            }
            [l] => format!("{o}: open {} · ", l.said),
            _ => format!("{o}: open a link · "),
        }
    }

    /// What `?` says of the key that opens links, on a line of a commit
    /// message that has some.
    fn open_help(&self) -> Option<String> {
        let o = self.cfg.keys.label(crate::keys::Key::OpenLink);
        let links = self.links_here();
        match links
            .iter()
            .map(crate::links::Link::name)
            .collect::<Vec<_>>()
            .as_slice()
        {
            [] => None,
            [one] => Some(format!("Press {o} to open {one} in your browser.")),
            [rest @ .., last] => Some(format!(
                "Press {o} to pick a link of this line to open in your browser: {} or {last}.",
                rest.join(", ")
            )),
        }
    }

    /// Reference `r`, previewed: its lines numbered, the numbers marked,
    /// `⋯` between its ranges; the whole file, every line, the numbers
    /// plain, as it points at them all. Enter there goes to them.
    fn show_ref(&mut self, r: &crate::refs::Ref) {
        let Some(s) = self.current().cloned() else {
            return;
        };
        let text = match self.ref_file(&s, r) {
            Ok(Some(text)) => text,
            Ok(None) => {
                self.status = format!("{} is not there, or is not text, {}", r.file, r.at_said());
                return;
            }
            Err(e) => {
                self.status = e.0;
                return;
            }
        };
        let all: Vec<&str> = text.lines().collect();
        let spans = if r.whole() {
            vec![(1, all.len())]
        } else {
            r.ranges.clone()
        };
        let mut lines = Vec::new();
        for (a, b) in spans {
            if !lines.is_empty() {
                lines.push(vec![("      ⋯".to_string(), color::dim())]);
            }
            for n in a..=b.min(all.len()) {
                lines.push(numbered(n, all[n - 1], !r.whole()));
            }
        }
        if lines.is_empty() {
            self.status = match r.whole() {
                true => format!("{} is empty, {}", r.file, r.at_said()),
                false => format!(
                    "{} has {} lines, {}: none of those",
                    r.file,
                    all.len(),
                    r.at_said()
                ),
            };
            return;
        }
        let jump = self.ref_jump(&s, r, &all);
        self.mode = Mode::Preview(Box::new(Preview {
            title: r.said(),
            lines,
            top: 0,
            jump,
        }));
    }

    /// The file reference `r` is of, as it says: as a patch of stack `s`
    /// leaves it, as the stack's base has it, or as the whole stack leaves it.
    fn ref_file(
        &self,
        s: &crate::db::Stack,
        r: &crate::refs::Ref,
    ) -> crate::db::Result<Option<String>> {
        use crate::refs::At;
        match r.at {
            At::Patch(n) if (1..=s.patches.len()).contains(&n) => {
                ops::file_at(&self.db, s, n - 1, &r.file)
            }
            At::Patch(n) => crate::db::err(format!("{} has no patch {n}", s.name)),
            At::Top if !s.patches.is_empty() => {
                ops::file_at(&self.db, s, s.patches.len() - 1, &r.file)
            }
            _ => {
                let (repo, base) = ops::base_of(&self.db, s)?;
                Ok(crate::git::git(&repo, &["show", &format!("{base}:{}", r.file)]).ok())
            }
        }
    }

    /// Where Enter in reference `r`'s preview goes: its first line (the
    /// whole file's, its first) in the patch whose diff has it, as that
    /// patch leaves the file (for the whole stack, the last patch that
    /// touches it); else the file whole, `all`, the numbers of the lines it
    /// points at marked.
    fn ref_jump(&self, s: &crate::db::Stack, r: &crate::refs::Ref, all: &[&str]) -> Jump {
        use crate::refs::At;
        let first = r.ranges.first().map_or(1, |&(a, _)| a);
        let touches = |id: &String| crate::diff::paths(&self.db.patch(id).diff).contains(&r.file);
        let at = match r.at {
            At::Patch(n) => n.checked_sub(1),
            At::Top => s.patches.iter().rposition(touches),
            At::Base => None,
        };
        if let Some(p) = at
            .and_then(|k| s.patches.get(k))
            .map(|id| self.db.patch(id))
        {
            let row = patch_rows(p, &[], 80, &Deco::default())
                .into_iter()
                .find(|row| {
                    row.path.as_deref() == Some(r.file.as_str())
                        && row.new_no == Some(first)
                        && matches!(row.kind, Kind::Add | Kind::Ctx)
                });
            if let Some(key) = row.and_then(|row| row.key) {
                return Jump::Line {
                    change: p.change.clone(),
                    key,
                };
            }
        }
        // The whole file pointed at: every number plain, none stands out.
        let pointed = |n: usize| r.ranges.iter().any(|&(a, b)| (a..=b).contains(&n));
        let lines = all
            .iter()
            .enumerate()
            .map(|(i, l)| numbered(i + 1, l, pointed(i + 1)))
            .collect();
        Jump::File {
            title: format!("{}, {}", r.file, r.at_said()),
            lines,
            at: first,
        }
    }

    /// A key in a reference's preview: Enter goes there (a web link's, to
    /// the browser), ↑↓ scroll, Esc goes back.
    fn preview_key(&mut self, mut p: Preview, k: KeyEvent) -> Effect {
        let page = (self.body_h / 2).max(1);
        let last = p.lines.len().saturating_sub(1);
        match k.code {
            KeyCode::Esc => return Effect::None,
            KeyCode::Enter => {
                match p.jump {
                    Jump::Line { change, key } => self.go_to_patch_line(&change, &key),
                    Jump::File { title, lines, at } => {
                        self.open_parts(title, lines);
                        if let Some(t) = &mut self.text {
                            t.scroll = at.saturating_sub(4);
                        }
                    }
                    Jump::Link(url) => self.open_link(url),
                }
                return Effect::None;
            }
            KeyCode::Down => p.top = (p.top + 1).min(last),
            KeyCode::Up => p.top = p.top.saturating_sub(1),
            KeyCode::PageDown => p.top = (p.top + page).min(last),
            KeyCode::PageUp => p.top = p.top.saturating_sub(page),
            _ => {}
        }
        self.mode = Mode::Preview(Box::new(p));
        Effect::None
    }

    /// A reference's preview, in a box over the screen: its lines from the
    /// one shown first, as many as it holds. A web link's folded to the
    /// box, to read whole; lines of code cut at its edge.
    fn draw_ref_preview(&self, buf: &mut Buffer, area: Rect) {
        let Mode::Preview(p) = &self.mode else { return };
        let (w, h) = (area.width as usize, area.height as usize);
        let bw = (w * 9 / 10).clamp(30.min(w), 120.min(w));
        let folded: Vec<Parts>;
        let lines = match p.jump {
            Jump::Link(_) => {
                folded = p
                    .lines
                    .iter()
                    .flat_map(|l| fold_parts(l, bw.saturating_sub(4), 0))
                    .collect();
                &folded
            }
            _ => &p.lines,
        };
        let bh = (lines.len() + 2).min((h * 2 / 3).max(5)).min(h);
        let (x, y) = (w.saturating_sub(bw) / 2, h.saturating_sub(bh) / 2);
        window(buf, area, x, y, bw, bh, &p.title, color::meta());
        spot_in(&self.spots, area, (x, y, bw, bh), Spot::Box);
        self.scrolls_on(area, (x, y, bw, bh), Wheeled::Preview);
        let room = bh.saturating_sub(2);
        self.box_bar(
            Wheeled::Preview,
            area,
            (x, y, bw),
            room,
            Shown {
                top: p.top,
                rows: room,
                all: lines.len(),
            },
            color::meta(),
        );
        for (k, parts) in lines.iter().skip(p.top).take(room).enumerate() {
            put_parts(buf, area, x + 2, y + 1 + k, bw.saturating_sub(4), parts);
        }
    }

    fn open_text(&mut self, title: String, lines: Vec<(String, Style)>) {
        self.open_parts(title, lines.into_iter().map(|l| vec![l]).collect());
    }

    /// The text screen, on `lines` drawn in parts.
    fn open_parts(&mut self, title: String, lines: Vec<Parts>) {
        self.text = Some(TextView {
            title,
            lines,
            scroll: 0,
            back: self.screen,
            inter: None,
        });
        self.screen = Screen::Text;
    }

    /// The text screen of interdiffs `of`, as wide as the screen, in the
    /// view a pane so wide draws them (`inter_text`); or why there is
    /// nothing to show, for the status line.
    fn open_inter(&mut self, of: Inter) -> std::result::Result<(), String> {
        let w = self.body_w;
        let (title, lines, at) = self.inter_text(of.clone(), w)?;
        self.open_parts(title, lines);
        let built = self.text_built(w);
        if let Some(t) = &mut self.text {
            t.inter = Some(InterText {
                of,
                at,
                built,
                kept: None,
            });
        }
        Ok(())
    }

    /// What text screen of interdiffs `of` shows, `w` wide, in the view a
    /// pane so wide draws them: its title, its lines, and the lines of what
    /// it shows each shows (`InterText`). What an edit changed: what it is,
    /// then its stack diff, the two versions of each patch named as the
    /// stack it was edited from and the one it made (`@10`, `@12`). Or why
    /// there is nothing to show.
    fn inter_text(&self, of: Inter, w: usize) -> std::result::Result<InterDrawn, String> {
        let v = self.inter_in(w);
        match of {
            #[cfg(feature = "moz-phab")]
            Inter::Differs => self.differs_view(w, v),
            Inter::Changed(rev) => {
                let s = self.db.node(rev).map_err(|e| e.0)?;
                let mut lines: Vec<Parts> = vec![vec![(
                    format!("@{rev} · {} · {}", local_time(s.time), s.op),
                    color::file(),
                )]];
                // What the edit is, line 0; line k of its stack diff, k + 1.
                let mut at = vec![interdiffs::Seen {
                    shows: vec![0],
                    rows: vec![],
                }];
                let before = s.parent.map_or(String::new(), |p| format!("@{p}"));
                let after = format!("@{rev}");
                let diff = crate::history::what_changed(&self.db, rev);
                let parent = s.parent.and_then(|p| self.db.node(p).ok());
                let changes = self.stack_changes(&diff, (parent, Some(s)), [&before, &after], v);
                for stop in interdiffs::stack_stops(
                    &diff,
                    v,
                    (&before, &after),
                    w.saturating_sub(1),
                    &changes,
                    (self.change_whole, self.only_changed()),
                ) {
                    let seen = interdiffs::Seen {
                        shows: stop.shows.iter().map(|k| k + 1).collect(),
                        rows: stop.rows.clone(),
                    };
                    at.extend(std::iter::repeat_n(seen, stop.lines.len()));
                    lines.extend(stop.lines);
                }
                Ok((format!("what the edit that made @{rev} changed"), lines, at))
            }
            Inter::Work(work) => {
                let (before, after) = self
                    .work_stacks(&work)
                    .ok_or_else(|| format!("run {} is no longer in the database", work.run))?;
                let mut lines: Vec<Parts> = vec![vec![(work.said(), color::file())]];
                let mut at = vec![interdiffs::Seen {
                    shows: vec![0],
                    rows: vec![],
                }];
                let names = reviewing::AS_IT_IS;
                let diff = self.stacks_diff(&before, &after, true);
                let changes =
                    self.stack_changes(&diff, (Some(&before), Some(&after)), [names.0, names.1], v);
                for stop in interdiffs::stack_stops(
                    &diff,
                    v,
                    names,
                    w.saturating_sub(1),
                    &changes,
                    (self.change_whole, self.only_changed()),
                ) {
                    let seen = interdiffs::Seen {
                        shows: stop.shows.iter().map(|k| k + 1).collect(),
                        rows: stop.rows.clone(),
                    };
                    at.extend(std::iter::repeat_n(seen, stop.lines.len()));
                    lines.extend(stop.lines);
                }
                Ok((
                    format!(
                        "what {} changed of the stack, as it was sent back: to read",
                        work.whose()
                    ),
                    lines,
                    at,
                ))
            }
        }
    }

    /// The stacks work sent back, `w`, is drawn between: the state the
    /// stack was on as it was sent back (the stack as it is, for want of
    /// it), and the stack the work made on it. None once its run, or its
    /// change of the stack, is gone.
    pub(super) fn work_stacks(&self, w: &crate::refs::Work) -> Option<(Stack, Stack)> {
        let r = self.db.run(&w.run)?;
        let c = r.held.as_ref()?.stack.as_ref()?;
        let before = match w.from.and_then(|rev| self.db.node(rev).ok()) {
            Some(s) => s.clone(),
            None => self.db.stack(&r.stack).ok()?.clone(),
        };
        let after = Stack {
            patches: c.patches.clone(),
            base: c.base.clone().or(before.base.clone()),
            ..before.clone()
        };
        Some((before, after))
    }

    /// Work sent back, `w`, opened as it was then, to read, Esc coming
    /// back: what it changed of the stack, its stack diff with each
    /// changed patch's interdiff, in the view `1` sets, as the review's
    /// right pane draws it; work that changed nothing of the stack, its
    /// replies and the comments it opened, as they were.
    fn show_work(&mut self, w: crate::refs::Work) {
        let Some(h) = self.db.run(&w.run).and_then(|r| r.held.clone()) else {
            self.status = format!(
                "run {} is no longer in the database: there is nothing to show",
                w.run
            );
            return;
        };
        if h.stack.is_some() {
            if let Err(why) = self.open_inter(Inter::Work(Box::new(w))) {
                self.status = why;
            }
            return;
        }
        let mut lines: Vec<(String, Style)> = vec![(w.said(), color::file())];
        let said = |lines: &mut Vec<(String, Style)>, head: String, text: &str| {
            lines.push((String::new(), Style::new()));
            lines.push((head, Style::new().add_modifier(Modifier::BOLD)));
            lines.extend(text.lines().map(|l| (format!("  {l}"), Style::new())));
        };
        for rp in &h.replies {
            let on = match crate::refs::find_comment(&self.db, &self.stack, &rp.change, &rp.id) {
                Some((n, _)) => where_on(&self.db, &self.stack, &n),
                None => "a comment that is gone".into(),
            };
            said(
                &mut lines,
                format!("its reply on {on}:"),
                &crate::refs::split(&rp.text_said()).0,
            );
        }
        for n in &h.opened {
            let first = thread_turns(&n.text)
                .first()
                .map(|t| crate::refs::split(&t.body).0)
                .unwrap_or_default();
            said(
                &mut lines,
                format!(
                    "the comment it opened on {}:",
                    where_on(&self.db, &self.stack, n)
                ),
                &first,
            );
        }
        if lines.len() == 1 {
            lines.push((crate::held::NOTHING_BACK.into(), Style::new()));
        }
        self.open_text(
            format!(
                "what {} brought back, as it was sent back: to read",
                w.whose()
            ),
            lines,
        );
    }

    /// What a text screen of interdiffs drawn `w` wide is drawn from
    /// (`InterText::built`).
    fn text_built(&self, w: usize) -> (usize, InterLayout, bool, InterLines, u64) {
        (
            w,
            self.inter_in(w),
            self.change_whole,
            self.inter_lines,
            self.changes.ended(),
        )
    }

    /// The text screen of interdiffs drawn again `w` wide, when it is one
    /// and was drawn otherwise: in another view of them, at another width,
    /// each file of the change whole or not, a change read since. Its top
    /// line on the place of what it shows that the top line was on
    /// (`interdiffs::locate`), else on the next one there.
    fn text_again(&mut self, w: usize) {
        let Some(t) = &self.text else { return };
        let Some(i) = t.inter.as_ref().filter(|i| i.built != self.text_built(w)) else {
            return;
        };
        let of = i.of.clone();
        let top = interdiffs::locate(&i.at, t.scroll, i.kept);
        let Ok((title, lines, at)) = self.inter_text(of.clone(), w) else {
            return;
        };
        let scroll = top.map_or(0, |place| interdiffs::find(&at, place));
        let built = self.text_built(w);
        if let Some(t) = &mut self.text {
            (t.title, t.lines, t.scroll) = (title, lines, scroll);
            t.inter = Some(InterText {
                of,
                at,
                built,
                kept: top.map(|place| (scroll, place)),
            });
        }
    }

    fn runs_newest(&self) -> Vec<&crate::db::Run> {
        let mut runs = self.db.runs();
        runs.reverse();
        runs
    }

    fn picks(&self) -> usize {
        match self.screen {
            Screen::Tree => tree::graph(&self.db, &self.stack).len(),
            Screen::Stacks => self.db.stacks().len(),
            Screen::Runs => self.db.runs().len(),
            Screen::Versions => self.versions_list().len(),
            Screen::History => self.history().len(),
            _ => 0,
        }
    }

    /// Enter on a list: what there is to do with the line, or, when there
    /// is more than one thing, a menu of them.
    fn choose(&mut self) {
        match self.screen {
            Screen::Tree => {
                if let Some(l) = tree::graph(&self.db, &self.stack).get(self.pick) {
                    self.perform(Action::EditFrom(l.rev));
                }
            }
            Screen::Stacks => {
                if let Some(name) = self.db.stacks().get(self.pick).map(|s| s.name.clone()) {
                    self.switch_stack(&name);
                }
                self.screen = Screen::Main;
            }
            Screen::Runs => {
                let Some(r) = self.runs_newest().get(self.pick).map(|r| (*r).clone()) else {
                    return;
                };
                // A reconcile with HEAD waiting its turn: what it waits for,
                // and its drop; and a pull from Phabricator, which, as it
                // reads Phabricator or is made, says so.
                if let Some(m) = self.reconcile_menu(&r.id) {
                    self.mode = Mode::Menu(m);
                    return;
                }
                #[cfg(feature = "moz-phab")]
                if let Some(m) = self.pull_menu(&r.id) {
                    self.mode = Mode::Menu(m);
                    return;
                }
                #[cfg(feature = "moz-phab")]
                if let Some(said) = self.pull_said(&r.id) {
                    self.status = said;
                    return;
                }
                // A lint job under way: what the linter wrote, or the linter
                // stopped (the job dropped, waiting its turn).
                if let Some(stop) = self.lint_stop_item(&r.id) {
                    let items = vec![
                        Item::new(
                            "Show what the linter wrote",
                            Action::Transcript(r.id.clone()),
                        ),
                        stop,
                    ];
                    self.mode =
                        Mode::Menu(Menu::new(format!("{} {}", r.what, r.stack), items, None));
                } else if ask::running(&r) && !crate::held::linted(&r) {
                    let (show, stop) = match self.push_stop_said(&r.id) {
                        Some(_) => (
                            "Show what mach wrote for the try push",
                            "Stop the try push…",
                        ),
                        None => ("Show what the agent wrote", "Stop the agent…"),
                    };
                    let mut items = vec![
                        Item::new(show, Action::Transcript(r.id.clone())),
                        Item::new(stop, Action::AskStop(r.id.clone())),
                    ];
                    if ask::answered(&self.db, &r.id) {
                        items.push(Item::new("Kill…", Action::AskKill(r.id.clone())));
                    }
                    self.mode = Mode::Menu(Menu::new(
                        format!("{} {}", ask::what_said(&r), r.stack),
                        items,
                        None,
                    ));
                } else {
                    self.perform(Action::Transcript(r.id));
                }
            }
            Screen::Versions => self.mode = Mode::Menu(self.main_menu()),
            Screen::History => {
                // The stack it made, or, deleted, the one it was.
                let Some(rev) = self.hist_entry().and_then(|e| e.to.or(e.from)) else {
                    return;
                };
                self.open_list(Screen::Tree);
                self.pick = tree::graph(&self.db, &self.stack)
                    .iter()
                    .position(|l| l.rev == rev)
                    .unwrap_or(0);
            }
            _ => {}
        }
    }

    /// Runs what needs $EDITOR; the terminal is the editor's meanwhile.
    pub fn effect(&mut self, e: Effect) -> Result<()> {
        let name = self.stack.clone();
        // An edit by hand: the patches that should not change confirmed for
        // it before the editor opened go with it (`hand_edited`).
        let hand = matches!(
            e,
            Effect::EditPatch { .. }
                | Effect::EditCode { .. }
                | Effect::EditWork { .. }
                | Effect::Resolve
                | Effect::EditTodo
        );
        let ok = if hand {
            std::mem::take(&mut self.hand_ok)
        } else {
            Vec::new()
        };
        match e {
            Effect::EditPatch { line } if self.patch_id().is_some() => {
                let done =
                    ops::edit_patch(&self.path, &name, self.sel, line, None, &self.checkout)?;
                self.hand_edited(done, None, None, ok);
                return Ok(());
            }
            Effect::EditCode { file, line, again } if self.patch_id().is_some() => {
                let place = self.edit_place();
                let done = ops::edit_code(
                    &self.path,
                    &name,
                    self.sel,
                    &file,
                    line,
                    &place,
                    again,
                    None,
                    &self.checkout,
                )?;
                self.refused_work = None;
                self.hand_edited(done, Some((file, line)), None, ok);
                return Ok(());
            }
            Effect::EditWork { run, edit } => {
                let place = self.edit_place();
                let (done, file) = match edit {
                    WorkEdit::List => (
                        ops::edit_stack(&self.path, &name, Some(&run), &self.checkout)?,
                        None,
                    ),
                    WorkEdit::Mail { at, line } => (
                        ops::edit_patch(&self.path, &name, at, line, Some(&run), &self.checkout)?,
                        None,
                    ),
                    WorkEdit::Code {
                        at,
                        file,
                        line,
                        again,
                    } => {
                        let done = ops::edit_code(
                            &self.path,
                            &name,
                            at,
                            &file,
                            line,
                            &place,
                            again,
                            Some(&run),
                            &self.checkout,
                        )?;
                        self.refused_work = Some((run.clone(), at));
                        (done, Some((file, line)))
                    }
                };
                self.hand_edited(done, file, Some(run), ok);
                return Ok(());
            }
            Effect::Resolve => {
                let (Some(c), Some((_, _, kept))) = (self.conflict.take(), self.refused.clone())
                else {
                    return Ok(());
                };
                match ops::resolve(&self.path, &name, &c, kept, &self.checkout) {
                    Ok(done) => self.hand_edited(done, None, c.work.clone(), ok),
                    // Not resolved (the editor failed, say): the conflict is
                    // as it was, to resolve again, and so is what the edit was
                    // confirmed for.
                    Err(e) => {
                        self.reload();
                        self.conflict = Some(c);
                        self.hand_ok = ok;
                        self.not_taken(e.0);
                    }
                }
                return Ok(());
            }
            Effect::EditTodo => {
                let done = ops::edit_stack(&self.path, &name, None, &self.checkout)?;
                self.hand_edited(done, None, None, ok);
                return Ok(());
            }
            Effect::EditComment(target @ (Target::Edit { .. } | Target::Turn { .. })) => {
                let (Target::Edit { change, id } | Target::Turn { change, id, .. }) = &target
                else {
                    return Ok(());
                };
                if let Some(why) = self.locked(change, id) {
                    self.status = why;
                    return Ok(());
                }
                let Some(n) = self.db.note(change, id).cloned() else {
                    return Ok(());
                };
                let Some(mine) = self.mine_of(&target) else {
                    return Ok(());
                };
                // In its place in the conversation, as a reply opens, the
                // comment's references under it.
                let at = match &target {
                    Target::Turn { turn, .. } => Some(*turn),
                    _ => last_mine_at(&n.text),
                };
                let refs = self.references_said(&n);
                let Some((file, wrote, line)) = at.and_then(|at| rewrite_file(&n.text, at, &refs))
                else {
                    return Ok(());
                };
                // Off the agent's queue meanwhile; only the lines stacked
                // wrote are dropped from what you wrote, a line starting
                // with # kept as any.
                if n.queued.as_ref().is_some_and(|q| !q.batched()) {
                    ask::unsend(&self.path, &[(change.clone(), id.clone())])?;
                }
                let e = Edit {
                    ed: Editor::new(""),
                    target,
                    pane: self.focus,
                    held: n.queued.clone().filter(|q| !q.batched()),
                    attached: vec![],
                    given: 0,
                };
                let text = match ops::edit_file(&file, "edit.txt", Some(line), &self.checkout) {
                    Ok(t) => without_written(&t, &wrote),
                    Err(err) => {
                        self.settle_edit(&e, false);
                        return Err(err);
                    }
                };
                let changed = !text.is_empty() && text != mine;
                if changed {
                    self.save(&e.target, &text);
                }
                self.settle_edit(&e, changed);
                self.say_detached();
            }
            Effect::EditComment(Target::Rewind { change, id, from }) => {
                if let Some(why) = self.locked(&change, &id) {
                    self.status = why;
                    return Ok(());
                }
                let Some(n) = self.db.note(&change, &id).cloned() else {
                    return Ok(());
                };
                if n.queued.as_ref().is_some_and(|q| !q.batched()) {
                    ask::unsend(&self.path, &[(change.clone(), id.clone())])?;
                }
                let e = Edit {
                    ed: Editor::new(""),
                    target: Target::Rewind { change, id, from },
                    pane: self.focus,
                    held: n.queued.clone().filter(|q| !q.batched()),
                    attached: vec![],
                    given: 0,
                };
                let wrote = rewind_written(&n.text, from);
                let text = match ops::edit_file(
                    &format!("\n{}\n", wrote.join("\n")),
                    "rewind.txt",
                    Some(1),
                    &self.checkout,
                ) {
                    Ok(t) => t,
                    Err(err) => {
                        self.settle_edit(&e, false);
                        return Err(err);
                    }
                };
                let changed = !without_written(&text, &wrote).is_empty();
                if changed {
                    self.save(&e.target, &text);
                } else {
                    self.status = "nothing was written: the conversation is as it was".into();
                }
                self.settle_edit(&e, changed);
                self.say_detached();
            }
            Effect::EditComment(target) => {
                // A reply: not while the agent works on the comment, which
                // is off its queue meanwhile.
                let mut held = None;
                if let Target::Reply { change, id } = &target {
                    if let Some(why) = self.locked(change, id) {
                        self.status = why;
                        return Ok(());
                    }
                    held = self
                        .db
                        .note(change, id)
                        .and_then(|n| n.queued.clone())
                        .filter(|q| !q.batched());
                    if held.is_some() {
                        ask::unsend(&self.path, &[(change.clone(), id.clone())])?;
                    }
                }
                // Written on a comment there already, it opens under the
                // conversation, at the line after it, the comment's
                // references under it.
                let on = self
                    .comment_of(&target)
                    .and_then(|(c, i)| self.db.note(&c, &i).cloned());
                let e = Edit {
                    ed: Editor::new(""),
                    target,
                    pane: self.focus,
                    held,
                    attached: vec![],
                    given: 0,
                };
                let opened = match &on {
                    Some(n) => {
                        let (file, at) = reply_file(&n.text, &self.references_said(n));
                        ops::edit_file(&file, "reply.txt", Some(at), &self.checkout)
                    }
                    None => edit_text(
                        "\n# Your comment. Lines starting with # are dropped.\n",
                        ".txt",
                        &self.checkout,
                    ),
                };
                let text = match opened {
                    Ok(t) => strip_comments(&t),
                    Err(err) => {
                        self.settle_edit(&e, false);
                        return Err(err);
                    }
                };
                let saved = self.save(&e.target, &text);
                self.settle_edit(&e, saved.is_some());
                self.say_detached();
            }
            _ => {}
        }
        self.reload();
        Ok(())
    }

    // -- history ------------------------------------------------------------ //

    /// The versions of the patch whose versions are listed, oldest first,
    /// each with the first stack to hold it.
    fn versions_list(&self) -> Vec<(Patch, Option<(usize, Stack)>)> {
        let Some(change) = &self.versions else {
            return vec![];
        };
        self.db
            .versions(change)
            .into_iter()
            .map(|p| {
                (
                    p.clone(),
                    self.db.first_use(&p.id).map(|(r, s)| (r, s.clone())),
                )
            })
            .collect()
    }

    /// Every record of a comment, oldest first, and what each was.
    fn note_history_lines(&self, change: &str, id: &str) -> Vec<(String, Style)> {
        let mut out = Vec::new();
        let mut before: Option<&Note> = None;
        for (rev, n) in self.db.note_history(change, id) {
            out.push((
                format!(
                    "@{rev} · {} · {}",
                    local_time(n.time),
                    note_change(before, n)
                ),
                color::file(),
            ));
            for l in n.text.lines() {
                out.push((format!("    {l}"), Style::new()));
            }
            before = Some(n);
        }
        if out.is_empty() {
            out.push(("no record of it".into(), color::dim()));
        }
        out
    }

    /// What changed the stack, newest first: its edits, and the moves of
    /// its head. Made again only when the database has more than an agent's
    /// stream.
    pub fn history(&self) -> std::rc::Rc<Vec<Entry>> {
        let key = (self.stack.clone(), self.db.changes());
        if let Some((k, all)) = &*self.hist_memo.borrow()
            && *k == key
        {
            return all.clone();
        }
        let all = std::rc::Rc::new(crate::history::entries(&self.db, &self.stack));
        *self.hist_memo.borrow_mut() = Some((key, all.clone()));
        all
    }

    /// The comments on the history's record `rev`, oldest first.
    fn about(&self, rev: usize) -> Vec<Note> {
        let mut out: Vec<Note> = self
            .db
            .notes(&stack_change(&self.stack))
            .into_iter()
            .filter(|n| n.about == Some(rev))
            .cloned()
            .collect();
        out.sort_by_key(|n| self.db.note_first(&n.change, &n.id).unwrap_or(0));
        out
    }

    // -- drawing ------------------------------------------------------------ //

    /// Draws the whole screen into `buf`; where the terminal's cursor goes,
    /// when a comment is being written.
    pub fn draw(&mut self, buf: &mut Buffer) -> Option<(u16, u16)> {
        let area = buf.area;
        let (w, h) = (area.width as usize, area.height as usize);
        if w < 20 || h < 4 {
            return None;
        }
        self.edit_box.set(None);
        self.spots.borrow_mut().clear();
        self.areas.borrow_mut().clear();
        self.scrolls.borrow_mut().clear();
        self.bar.set(None);
        // What the wheel scrolled on another screen stays where it left it
        // no longer: a screen opened again, or another list screen, keeps
        // its pick in sight.
        let screen = self.screen;
        self.wheeled.retain(|(on, _)| *on == screen);
        // Nor is the line the mouse marked on another screen marked here,
        // where another line is under the mouse, marked once it moves.
        if self.hovered_on != screen {
            self.hovered = None;
        }
        // Where the cursor is in a list of its own screen, kept as it goes.
        self.keep_list();
        self.keep_progress();
        // The agent's work on the stack, under the top bar, on the main
        // screen: open while the cursor is on it, a line for each, in as
        // much as half the screen; the panes under it.
        let banner = (self.screen == Screen::Main && h > 4)
            .then(|| self.banner())
            .flatten();
        if banner.is_none() {
            self.on_banner = false;
        }
        let lines = if self.on_banner {
            self.banner_lines()
        } else {
            Vec::new()
        };
        let room = self
            .banner_rows(&lines)
            .len()
            .min((h.saturating_sub(4) / 2).max(1));
        let top = 1 + banner.is_some() as usize + room;
        self.body_h = h - top - 1;
        self.body_w = w;
        let body = Rect::new(
            area.x,
            area.y + top as u16,
            area.width,
            (h - top - 1) as u16,
        );
        // The screen's one pane, unless it is drawn in several.
        self.areas.borrow_mut().push(body);
        if let Some(text) = &banner {
            self.draw_banner(buf, area, text, &lines, room);
        }
        let mut cursor = None;
        match self.screen {
            Screen::Runs => self.draw_runs(buf, body),
            Screen::Transcript => self.draw_transcript(buf, body),
            Screen::History => {
                let w = body.width as usize;
                // The stack diff's width, drawn or not: too narrow for both
                // panes, the screen's.
                self.inter_w.set(if w < 60 {
                    w
                } else {
                    w - (w * 2 / 5).max(30) - 1
                });
                // Too narrow for both: the one the cursor is in.
                if w < 60 && self.hist_focus == HistFocus::Diff {
                    self.draw_history_diff(buf, body);
                } else if w < 60 {
                    cursor = self.draw_history(buf, body);
                } else {
                    let list_w = (w * 2 / 5).max(30);
                    for y in 0..body.height {
                        buf.set_string(body.x + list_w as u16, body.y + y, "│", color::meta());
                    }
                    let list = Rect::new(body.x, body.y, list_w as u16, body.height);
                    let diff = Rect::new(
                        body.x + (list_w + 1) as u16,
                        body.y,
                        (w - list_w - 1) as u16,
                        body.height,
                    );
                    self.areas.borrow_mut().extend([list, diff]);
                    cursor = self.draw_history(buf, list);
                    self.draw_history_diff(buf, diff);
                }
            }
            Screen::Text => self.draw_text(buf, body),
            Screen::Review => cursor = self.draw_review(buf, body),
            Screen::Search => cursor = self.draw_search(buf, body),
            #[cfg(feature = "moz-phab")]
            Screen::Submit => self.draw_submit(buf, body),
            Screen::HeadWhy => self.draw_head_why(buf, body),
            Screen::Configure => self.draw_configure(buf, body),
            Screen::Tree | Screen::Stacks | Screen::Versions => {
                let (left, (right, _)) =
                    self.columns(buf, body, (body.width as usize / 4).clamp(20, 40), 0);
                let left = left.unwrap();
                match self.screen {
                    Screen::Tree => self.draw_tree(buf, left),
                    Screen::Stacks => self.draw_stacks(buf, left),
                    _ => self.draw_versions(buf, left),
                }
                match self.screen {
                    Screen::Versions => self.draw_version(buf, right),
                    _ => self.draw_node(buf, right),
                }
            }
            Screen::Main => {
                let right = if self.notes_shown() {
                    self.comments
                } else {
                    Pane::Hidden
                };
                let wide = self.writing().map(|e| e.pane);
                let (left_w, right_w) =
                    self.side_widths(body.width as usize, self.list, right, wide);
                let (left, (middle, right)) = self.columns(buf, body, left_w, right_w);
                // The middle first: the comments pane lists its rows.
                cursor = self.draw_middle(buf, middle).or(cursor);
                if let Some(left) = left {
                    cursor = self.draw_list(buf, left).or(cursor);
                }
                if let Some(right) = right {
                    cursor = self.draw_notes(buf, right).or(cursor);
                }
            }
        }
        // The line the mouse marks, underlined, under the boxes over it.
        self.underline_hovered(buf);
        self.draw_bar(buf, area);
        self.draw_menu(buf, body);
        self.draw_ask(buf, body);
        self.draw_views(buf, body);
        let cursor = self.draw_protected(buf, body).or(cursor);
        let cursor = self.draw_bug(buf, body).or(cursor);
        self.draw_help(buf, body);
        self.draw_ref_preview(buf, body);
        let cursor = self.draw_lines(buf, body).or(cursor);
        let cursor = self.draw_prompt(buf, body).or(cursor);
        // The scroll bar of the place the cursor is in, over what is drawn.
        self.draw_scrollbar(buf);
        self.draw_status(buf, area);
        (self.drawn, self.undrawn) = (Some(area), false);
        // The search of the middle, over the bottom bar.
        self.draw_find(buf, area).or(cursor)
    }

    /// How wide the side panes are, of `w`, as `left` and `right` show
    /// them: expanded, a quarter of the width (what does not fit in it
    /// folds: the patches' titles whole), the patches' wider by the column
    /// of their revisions' statuses and marks, half the width at most; the
    /// patches listing files, as wide as their paths need, from as wide as
    /// expanded without that column to a third of the width; the comments
    /// compact, what they show needs, a fifth at most; hidden, not at all.
    /// The pane a comment is written in, `wide`, takes half the width.
    fn side_widths(
        &self,
        w: usize,
        left: PatchesPane,
        right: Pane,
        wide: Option<Focus>,
    ) -> (usize, usize) {
        let expanded = (w / 4).clamp(20, 40);
        let mut left_w = match left {
            PatchesPane::Hidden => 0,
            PatchesPane::Files => self.files_wants().clamp(expanded, (w / 3).max(expanded)),
            // Wider by the column of the revisions' statuses, half the width
            // at most, so that the titles keep the room they had.
            PatchesPane::Expanded => (expanded + self.status_room()).min((w / 2).max(expanded)),
        };
        let mut right_w = match right {
            Pane::Hidden => 0,
            Pane::Compact => self.notes_wants().clamp(12, (w / 5).max(12)),
            Pane::Expanded => (w / 4).clamp(24, 44),
        };
        match wide {
            Some(Focus::List) if left.shown() => left_w = left_w.max(w / 2),
            Some(Focus::Notes) if right.shown() => right_w = right_w.max(w / 2),
            _ => {}
        }
        (left_w, right_w)
    }

    /// The body cut into a pane `left_w` wide on the left and one `right_w`
    /// wide on the right (none, 0 wide), the middle between, with lines
    /// between them.
    fn columns(
        &self,
        buf: &mut Buffer,
        body: Rect,
        left_w: usize,
        right_w: usize,
    ) -> (Option<Rect>, (Rect, Option<Rect>)) {
        let w = body.width as usize;
        let (left, right) = (left_w > 0, right_w > 0);
        let line = |buf: &mut Buffer, x: usize| {
            for y in 0..body.height {
                buf.set_string(body.x + x as u16, body.y + y, "│", color::meta());
            }
        };
        let mut x = 0;
        let l = left.then(|| {
            line(buf, left_w);
            x = left_w + 1;
            Rect::new(body.x, body.y, left_w as u16, body.height)
        });
        let mid_w = w.saturating_sub(x + if right { right_w + 1 } else { 0 });
        let mid = Rect::new(body.x + x as u16, body.y, mid_w as u16, body.height);
        let r = right.then(|| {
            line(buf, x + mid_w);
            Rect::new(
                body.x + (x + mid_w + 1) as u16,
                body.y,
                right_w as u16,
                body.height,
            )
        });
        self.areas
            .borrow_mut()
            .extend(l.into_iter().chain([mid]).chain(r));
        (l, (mid, r))
    }

    /// Where text was drawn as one, when the screen was last drawn: each of
    /// its panes, then each box drawn over them, inside its border. Text
    /// selected in StackED keeps to the last one it starts in.
    pub fn regions(&self) -> Vec<Rect> {
        let boxes: Vec<Rect> = self
            .spots
            .borrow()
            .iter()
            .filter(|(_, s)| matches!(s, Spot::Box | Spot::Editor))
            .map(|(r, _)| r.inner(ratatui::layout::Margin::new(1, 1)))
            .collect();
        self.areas.borrow().iter().copied().chain(boxes).collect()
    }

    /// The patches pane's header: the stack's own place.
    fn list_header(&self) -> String {
        let own = self.db.notes(&stack_change(&self.stack)).len();
        match self.current() {
            Some(s) => {
                let mut t = format!(
                    " ≡ {} · {} patch{}",
                    self.stack,
                    s.patches.len(),
                    if s.patches.len() == 1 { "" } else { "es" }
                );
                if own > 0 {
                    t += &format!(" · {own} comment{}", plural(own));
                }
                t
            }
            None => format!(
                " ≡ {}",
                if self.stack.is_empty() {
                    "no stack"
                } else {
                    &self.stack
                }
            ),
        }
    }

    /// What the patches pane says of patch `id`: its title; how many of
    /// its comments the agent has not answered last; and reading, how many
    /// of its lines are read, of how many (`read_of`).
    fn patch_said(&mut self, id: &str) -> (String, usize, Option<(usize, usize)>) {
        let read = self.reading.then(|| self.read_of(id));
        let p = self.db.patch(id);
        let open = self
            .db
            .notes(&p.change)
            .iter()
            .filter(|n| last_role(&n.text) != Some(Role::Agent))
            .count();
        (p.title().to_string(), open, read)
    }

    /// What the patches pane says of each of the stack's patches
    /// (`patch_said`), in the stack's order: its title, and its tags at the
    /// end of its first line. Not reading, its comments the agent has not
    /// answered last, ` [2]`, none on a patch with none. Reading, two
    /// columns, the same on every patch's line, each right-aligned: its
    /// comments, `[2]`, as wide as the widest, blank on a patch with none;
    /// then, two cells further, what is read of it, `✓` once all is, else
    /// `3/10`, against the pane's right edge, blank on a patch with no line
    /// to read. That column is as wide as it gets, so that it stays as
    /// lines are read: the widest `n/m` any patch can show, its `n` as many
    /// digits as `m - 1` (all of it read, a patch shows `✓`). A column no
    /// patch has a tag in is not there, nor its room; a space goes before
    /// the first there is.
    fn patches_said(&mut self) -> Vec<(String, String)> {
        let ids = self.current().map_or(Vec::new(), |s| s.patches.clone());
        let said: Vec<_> = ids.iter().map(|id| self.patch_said(id)).collect();
        let comments = |open: usize| {
            if open > 0 {
                format!("[{open}]")
            } else {
                String::new()
            }
        };
        if !self.reading {
            let tag = |open: usize| {
                if open > 0 {
                    format!(" {}", comments(open))
                } else {
                    String::new()
                }
            };
            return said
                .into_iter()
                .map(|(title, open, _)| (title, tag(open)))
                .collect();
        }
        let digits = |n: usize| n.to_string().len();
        let widest = |read: Option<(usize, usize)>| match read {
            Some((_, m)) if m > 0 => digits(m - 1) + 1 + digits(m),
            _ => 0,
        };
        let comments_w = said
            .iter()
            .map(|(_, open, _)| comments(*open).len())
            .max()
            .unwrap_or(0);
        let read_w = said
            .iter()
            .map(|(_, _, read)| widest(*read))
            .max()
            .unwrap_or(0);
        said.into_iter()
            .map(|(title, open, read)| {
                let read = match read {
                    Some((n, m)) if m > 0 && n == m => "✓".to_string(),
                    Some((n, m)) if m > 0 => format!("{n}/{m}"),
                    _ => String::new(),
                };
                let cells = [(comments(open), comments_w), (read, read_w)];
                let columns: Vec<String> = cells
                    .into_iter()
                    .filter(|(_, w)| *w > 0)
                    .map(|(t, w)| format!("{t:>w$}"))
                    .collect();
                let tag = if columns.is_empty() {
                    String::new()
                } else {
                    format!(" {}", columns.join("  "))
                };
                (title, tag)
            })
            .collect()
    }

    /// What the patches pane shows after patch `id`'s number, listing files
    /// or expanded: the status on Phabricator of the revision it names, a
    /// letter in brackets (`[W]`), which the Phabricator line over the
    /// patch's message says in full; and right after it, whether
    /// Phabricator has this exact version of the patch, `✓`, or anything
    /// differs, `✗`, as that line says it, or, a submit having changed the
    /// revision since it was last read, `↻` (`sync_mark`). The letter none
    /// when the patch names no revision, or its status is not known yet, as
    /// for a new revision, which shows `↻` until it is fetched; the mark
    /// none, a blank, while what differs is not known, or the revision is
    /// not found, and when the patch names no revision. Both none, built
    /// without the `moz-phab` feature.
    fn status_said(&self, id: &str) -> (Option<&'static str>, Option<&'static str>) {
        #[cfg(feature = "moz-phab")]
        return (
            self.revision_status(id).map(|s| s.letter()),
            self.sync_mark(id),
        );
        #[cfg(not(feature = "moz-phab"))]
        {
            let _ = id;
            (None, None)
        }
    }

    /// What the patches pane shows after the number of each of the stack's
    /// patches (`status_said`), in the stack's order.
    fn statuses_said(&self) -> Vec<(Option<&'static str>, Option<&'static str>)> {
        self.current().map_or(Vec::new(), |s| {
            s.patches.iter().map(|id| self.status_said(id)).collect()
        })
    }

    /// How wide the column of the statuses is in the patches pane, of what
    /// it shows of each patch, `said` (`statuses_said`): its letters as
    /// wide as the widest, so that the titles start together, 0 while none
    /// is known; then its marks, a cell where any patch shows one, else
    /// none. Both 0, no column: a mark with no letter known, as a new
    /// revision's `↻`, has the column all the same, its letters none.
    fn status_col(said: &[(Option<&str>, Option<&str>)]) -> (usize, usize) {
        let w = |t: &Option<&str>| t.map_or(0, |t| t.chars().count());
        said.iter()
            .fold((0, 0), |(letters, marks), (letter, mark)| {
                (letters.max(w(letter)), marks.max(w(mark)))
            })
    }

    /// The room the column of the statuses takes on a patch's line: its
    /// letters, its marks and a space after them, or none.
    fn status_room(&self) -> usize {
        match Self::status_col(&self.statuses_said()) {
            (0, 0) => 0,
            (letters, marks) => letters + marks + 1,
        }
    }

    /// How wide the patches pane is to be, listing files: its widest file
    /// line whole, of every patch of the stack, so that it keeps its width
    /// as the cursor goes from patch to patch. Reading, each file's tag is
    /// counted as wide as it gets, so that the width stays as lines are
    /// read too; in the middle split in two, reading in either half, so
    /// that it stays as the cursor goes from one half to the other.
    fn files_wants(&self) -> usize {
        let Some(s) = self.current() else { return 0 };
        let reading = self.reading || self.other_half().is_some_and(|h| h.reading);
        let whitespace = reading.then_some(self.cfg.view.whitespace_needs_review);
        let widest = s
            .patches
            .iter()
            .filter_map(|id| {
                self.files_of(id)
                    .iter()
                    .map(|f| file_said_w(f, whitespace))
                    .max()
            })
            .max();
        widest.map_or(0, |n| FILE_INDENT + n + 1)
    }

    /// How comment `n` is marked where it is listed: with the agent (●),
    /// batched (◇), waiting its turn (◌), its reply waiting for review (◆),
    /// failed (✗), moved (↑), answered (✓), else not.
    pub(super) fn note_mark(&self, n: &Note, busy: &Busy, held: &Held) -> &'static str {
        let key = (n.change.clone(), n.id.clone());
        if busy
            .get(&key)
            .is_some_and(|(_, run)| self.db.git_worktree_locked_cache_of(run).is_some())
        {
            "■"
        } else if busy.contains_key(&key) {
            "●"
        } else if n.queued.as_ref().is_some_and(|q| q.batched()) {
            "◇"
        } else if n.queued.is_some() {
            "◌"
        } else if held.contains_key(&key) {
            "◆"
        } else if n.failed.is_some() {
            "✗"
        } else if n.moved.is_some() {
            "↑"
        } else if last_role(&n.text) == Some(Role::Agent) {
            "✓"
        } else {
            " "
        }
    }

    /// What the comments pane says of comment `n`: its mark (with the agent,
    /// waiting its turn, its reply waiting for review, failed, moved,
    /// answered), who opened it and where it is; then the first line of
    /// what was said last. The agent, its run asked with a model and at an
    /// effort, is said with them, `agent(claude-opus-5-5, max)`: as the one
    /// who opened it, and before what it said last.
    fn note_said(&self, n: &Note, busy: &Busy, held: &Held) -> (String, String) {
        let mark = self.note_mark(n, busy, held);
        let opened = crate::thread::opened_at(&n.text);
        let who = match by_of(n) {
            By::Agent if !opened.is_empty() => crate::thread::agent_at(&opened),
            _ => n.by.clone().unwrap_or_else(|| "you".into()),
        };
        let at = match n.about {
            Some(rev) => format!("history @{rev}"),
            None if n.on_commit().is_some() => n
                .commit_said(self.head_here().map(|h| h.commit.as_str()))
                .unwrap_or_default(),
            None if n.on_stack() => "the stack".to_string(),
            None => n.where_said(),
        };
        let last = thread_turns(&n.text).pop().map_or(String::new(), |t| {
            let first = crate::markdown::first_line(&t.body);
            match t.agent_asked() {
                at if at.is_empty() => first,
                at => format!("{}: {first}", crate::thread::agent_at(&at)),
            }
        });
        (format!("{mark} {who} · {at}"), format!("   {last}"))
    }

    /// How wide the comments pane is to be, compact: its widest line, of
    /// the comments on what the middle shows.
    fn notes_wants(&self) -> usize {
        let (busy, held) = (self.busy(), self.held_replies());
        let lines = self
            .subject_notes()
            .into_iter()
            .map(|n| self.note_said(&n, &busy, &held).0.chars().count());
        lines.max().unwrap_or(0) + 1
    }

    fn draw_bar(&self, buf: &mut Buffer, area: Rect) {
        let w = area.width as usize;
        let file = self.path.file_name().unwrap_or_default().to_string_lossy();
        let mut text = format!(" {} · {file}", configure::STACKED);
        match self.db.head(&self.stack) {
            Some((rev, s)) => {
                let n = s.patches.len();
                text += &format!(
                    " · {} @{rev} · {n} patch{}",
                    self.stack,
                    if n == 1 { "" } else { "es" }
                );
                if let Some(b) = &s.base {
                    text += &format!(" on {}", &b[..12.min(b.len())]);
                }
                // With the patches out of sight, which one this is; with the
                // comments, how many there are.
                if !self.list.shown()
                    && self.screen == Screen::Main
                    && !s.patches.is_empty()
                    && !self.no_patch()
                {
                    text += &format!(" · patch {} of {}", self.sel + 1, s.patches.len());
                }
                let notes = self.subject_notes().len();
                if !self.comments.shown() && self.screen == Screen::Main && notes > 0 {
                    text += &format!(" · {notes} comment{}", plural(notes));
                }
                if self.screen == Screen::Main {
                    if self.reading {
                        text += " · reading";
                        // Of the changed lines that need reading, a line
                        // folded once.
                        let changed = self
                            .rows
                            .iter()
                            .filter(|r| {
                                matches!(r.kind, Kind::Add | Kind::Del | Kind::Msg)
                                    && !r.free
                                    && !r.cont
                            })
                            .count();
                        if !self.no_patch() && changed > 0 {
                            let read = self
                                .rows
                                .iter()
                                .filter(|r| r.read && !r.free && !r.cont)
                                .count();
                            text += &format!(" {read}/{changed}");
                        }
                    }
                    if self.layout != Layout::Unified && !self.no_patch() {
                        text += &format!(" · {}", self.layout.label());
                        if self.compact_drawn() {
                            text += &format!(" {}", self.compact.scroll.mark());
                        }
                        // The middle too narrow for it: unified meanwhile.
                        if !self.sides_fit() {
                            text += ": too narrow";
                        }
                    }
                    if self.whole_files && !self.no_patch() {
                        text += if self.whole_reading() {
                            " · whole files: reading…"
                        } else {
                            " · whole files"
                        };
                    }
                }
                // On a screen of interdiffs, their view when it is not the
                // first, as the code's says its own; side by side on a pane
                // too narrow for it, so.
                text += &self.inter_bar();
            }
            None => text += " · no stack",
        }
        let running = self.running();
        if running > 0 {
            text += &format!(" · agent ●{running}");
        }
        let batched = self.batched_count();
        if batched > 0 {
            text += &format!(" · batch:{batched}");
        }
        let ready = self.ready();
        if ready > 0 {
            text += &format!(" · ready:{ready}");
        }
        // Each once, though it is done twice.
        for (k, d) in self.bg.doing.iter().enumerate() {
            if !self.bg.doing[..k].contains(d) {
                text += &format!(" · {d}…");
            }
        }
        if self
            .bg
            .judging
            .as_ref()
            .is_some_and(|(n, _)| *n == self.stack)
        {
            text += " · checking…";
        }
        let mut st = color::bar();
        if let Some(why) = self
            .judged
            .as_ref()
            .filter(|j| j.name == self.stack)
            .and_then(|j| j.why.as_ref())
        {
            text += &format!(" · {why}");
            st = color::warn();
        }
        put(buf, area, 0, 0, w, &fit(&text, w), st);
        // The button `< stacked >`, a click on it its menu: underlined while
        // the mouse is over it, as a line the mouse marks is.
        let button = configure::STACKED.chars().count();
        if self.hovered == Some(Spot::Stacked) {
            put(
                buf,
                area,
                1,
                0,
                button,
                configure::STACKED,
                st.add_modifier(Modifier::UNDERLINED),
            );
        }
        spot_in(&self.spots, area, (1, 0, button, 1), Spot::Stacked);
        // On the right, how far the review of the stack is: as much of it
        // as the rest leaves room for.
        let used = text.chars().count();
        let right = match (&self.progress, self.db.head(&self.stack)) {
            (Some(((name, _), p)), Some(_)) if *name == self.stack => p
                .said()
                .into_iter()
                .find(|said| used + 3 + said.chars().count() < w),
            _ => None,
        };
        if let Some(said) = right {
            let n = said.chars().count();
            put(buf, area, w - n - 1, 0, n, &said, st);
        }
    }

    /// The keys there are, where the keys go now.
    pub fn hint(&self) -> String {
        match &self.mode {
            Mode::Menu(m) => match m.chosen() {
                Some(i) if i.check.is_some() => "↑↓ choose · enter: check or uncheck it · esc: close · ?: what it does".into(),
                // With more than one dropdown, where Tab goes too.
                Some(i) if !i.choices.is_empty() => {
                    let on = m.choice.min(i.choices.len() - 1);
                    let tab = match i.choices.len() {
                        1 => String::new(),
                        n => format!(" · tab: {}", i.choices[(on + 1) % n].what),
                    };
                    format!("↑↓ choose · ←→: {}{tab} · enter: do it · esc: close · ?: what it does", i.choices[on].what)
                }
                _ => "↑↓ choose · enter: do it · esc: close · ?: what it does".into(),
            },
            Mode::Ask(d) => App::ask_hint(d),
            Mode::Views(d) => App::views_hint(d),
            Mode::Protected(d) => App::protected_hint(d),
            Mode::Bug(d) => App::bug_hint(d),
            Mode::Moving { .. } => "↑↓ to place it · enter: put it there · esc: leave it where it was".into(),
            Mode::MovingHead { .. } => "↑↓ to place HEAD · enter: move your checkout there · esc: leave it where it was".into(),
            // What was closed here, taller than its box: ↑↓ scroll it. Whole
            // in the box, there is nothing to scroll.
            Mode::Edit(e) if e.ed.ghost_scrolls() => format!("↑↓: read the last comment closed here · enter: a new line · {}", self.esc_does(e)),
            Mode::Edit(e) => format!("enter: a new line · {}", self.esc_does(e)),
            Mode::Help { .. } => "any key: back, and that key".into(),
            Mode::Preview(p) if matches!(p.jump, Jump::Link(_)) => "enter: open it in your browser · esc: back".into(),
            Mode::Preview(_) => "↑↓: scroll · enter: go there · esc: back".into(),
            Mode::Lines(l) if l.link => "enter: attach this link · esc: back to the comment".into(),
            Mode::Lines(_) => "enter: attach these lines · esc: back to the comment".into(),
            Mode::Prompt(p) if p.ok => format!("enter: {} · esc: back", p.asking.does()),
            Mode::Prompt(_) => "esc: back".into(),
            Mode::Find(f) => self.find_hint(f),
            Mode::Stream { .. } => "↑↓: scroll · esc: fold it".into(),
            Mode::Normal if self.screen == Screen::Main && self.on_banner => {
                let enter = match self.banner_lines().get(self.banner_sel) {
                    Some(BannerLine::Landed(_)) => "review it",
                    Some(BannerLine::Batch) => "pick what to send",
                    Some(BannerLine::Lint(_)) => "read what the linter writes",
                    Some(BannerLine::Reconcile(_)) => "say what it waits for, or drop it",
                    #[cfg(feature = "moz-phab")]
                    Some(BannerLine::Pull(run)) if self.phase_of(run) != Some(review::Phase::Waiting) => "say where the pull is",
                    #[cfg(feature = "moz-phab")]
                    Some(BannerLine::Pull(_)) => "say what it waits for, or drop it",
                    #[cfg(feature = "moz-phab")]
                    Some(BannerLine::Submit(..)) => "see what it sends",
                    _ => "go to it",
                };
                let delete = self.delete_hint().map_or(String::new(), |d| format!("{d} · "));
                format!("↑↓ choose · enter: {enter} · {delete}space: pick one · esc: back where you were · ?: what can I do here")
            }
            Mode::Normal if self.screen == Screen::Search => {
                "type what to look for · ←→: where · tab: the search before · ↑↓: pick · enter: go there · esc: back".into()
            }
            Mode::Normal if self.screen == Screen::Review => {
                self.review_hint()
            }
            #[cfg(feature = "moz-phab")]
            Mode::Normal if self.screen == Screen::Submit => self.submit_hint(),
            Mode::Normal if self.screen == Screen::HeadWhy => self.head_why_hint(),
            Mode::Normal if self.screen == Screen::Configure => self.configure_hint(),
            // On the Phabricator line, Space shows what differs, on a screen
            // of its own, reading or not; Enter opens the menu, as Space
            // does not.
            #[cfg(feature = "moz-phab")]
            Mode::Normal if self.on_line() => self.line_hint(),
            // Reading, Space marks read and Delete unread; Enter does what it
            // does commenting, and opens the menu where that is nothing, as
            // Space no longer does.
            Mode::Normal if self.reading_here() => {
                let whole = if self.whole_files { "3: hunks" } else { "3: whole" };
                let enter = match self.enter() {
                    Some(_) => self.enter_hint(),
                    None => "enter: menu · ".into(),
                };
                let open = self.open_hint();
                let marks = match self.outside_here() {
                    Some(_) => "space: on to the next line not read · ".into(),
                    None => marks_hint(self.reading_at()),
                };
                format!("{marks}{enter}{open}1: view · 2: {} · {whole} · ?: what can I do here", self.read_key_does())
            }
            Mode::Normal => {
                let enter = self.enter_hint();
                let open = self.open_hint();
                let delete = self.delete_hint().map_or(String::new(), |d| format!("{d} · "));
                let whole = if self.whole_files { "hunks" } else { "whole" };
                let keys = match self.screen {
                    // HEAD's interdiff: the view of its interdiffs.
                    Screen::Main if self.head_shown().is_some() => self.inter_keys(),
                    Screen::Main => format!("1: view · 2: {} · 3: {whole} · ", self.read_key_does()),
                    // The screens of interdiffs: the view of them.
                    _ => self.inter_keys(),
                };
                let ask = match self.marks_pointer() {
                    Some(p) => p,
                    None if self.helps() => "?: what can I do here".into(),
                    None => String::new(),
                };
                format!("{enter}space: menu · {open}{delete}{keys}{ask}").trim_end_matches(" · ").to_string()
            }
        }
    }

    /// What Enter does where the cursor is, as the bottom bar says it, from
    /// the screens' own panes: `enter: reply · `; `enter or ` before what
    /// Space opens, where Enter opens it too.
    fn enter_hint(&self) -> String {
        let action = self.enter();
        // On a comment whose reply waits: the reply accepted at once, or
        // reviewed with the rest of its work.
        if let Some(Action::TakeReply(run, k)) = &action {
            return format!("enter: accept {} · ", self.reply_said(run, *k));
        }
        if let Some(Action::Review(run, Some(crate::held::Part::Reply(k)))) = &action {
            return format!("enter: review {} · ", self.reply_said(run, *k));
        }
        match (self.screen, action) {
            (Screen::Main, Some(Action::Open | Action::ReadHead)) => "enter: read it · ",
            (Screen::Main, Some(Action::GoToNote)) => "enter: go to it · ",
            (Screen::Main, Some(Action::Reply)) => "enter: reply · ",
            (Screen::Main, Some(Action::EditMine)) => "enter: edit it · ",
            (Screen::Main, Some(Action::OpenStream))
                if self
                    .picked()
                    .is_some_and(|c| self.pushing(&c.change, &c.id)) =>
            {
                "enter: what mach writes · "
            }
            (Screen::Main, Some(Action::OpenStream)) => "enter: what the agent writes · ",
            (Screen::Main, Some(Action::Expand)) => "enter: expand it · ",
            (Screen::Main, Some(_)) => "enter: comment · ",
            (Screen::Main, None) => "enter or ",
            (Screen::Transcript | Screen::Text, _) => "↑↓: scroll · ",
            (Screen::History, _) => match self.hist_focus {
                HistFocus::List => "enter: go to it · →: its stack diff · ",
                HistFocus::Diff => "↑↓: scroll · ←: the history · ",
            },
            _ => "enter: pick · ",
        }
        .into()
    }

    fn draw_status(&self, buf: &mut Buffer, area: Rect) {
        let w = area.width as usize;
        let y = area.height as usize - 1;
        let text = if self.status.is_empty() {
            // Where what is typed is read, the keys are as they are, not as
            // the settings map them, and so are those said.
            let typed = matches!(self.mode, Mode::Edit(_) | Mode::Lines(_) | Mode::Prompt(_))
                || (self.screen == Screen::Search && matches!(self.mode, Mode::Normal));
            format!(
                " {}",
                if typed {
                    self.hint()
                } else {
                    self.say_keys(self.hint())
                }
            )
        } else if matches!(self.mode, Mode::Moving { .. }) {
            // Refused, and still moving: why, cut short if it must be, and
            // the keys that go on from here, never cut.
            let on = self.say_keys(" · ↑↓: elsewhere · esc: leave it where it was".into());
            let room = w.saturating_sub(1 + on.chars().count());
            let why = if self.status.chars().count() > room {
                format!(
                    "{}…",
                    self.status
                        .chars()
                        .take(room.saturating_sub(1))
                        .collect::<String>()
                )
            } else {
                self.status.clone()
            };
            format!(" {why}{on}")
        } else {
            format!(" {}", self.status)
        };
        put(buf, area, 0, y, w, &fit(&text, w), color::status());
    }

    fn draw_menu(&mut self, buf: &mut Buffer, body: Rect) {
        let turned = self.turned(Wheeled::Menu);
        let Mode::Menu(m) = &mut self.mode else {
            return;
        };
        // Opened by a click, it may be drawn anywhere between the top bar and
        // the status line, over the banner too, to be next to the click.
        // Else it is drawn over the panes.
        let screen = buf.area;
        let area = match m.at {
            Some(_) => Rect::new(
                screen.x,
                screen.y + 1,
                screen.width,
                screen.height.saturating_sub(2),
            ),
            None => body,
        };
        let (w, h) = (area.width as usize, area.height as usize);
        // The first dropdowns in one column, past the longest label that has
        // one.
        let pad = m
            .items
            .iter()
            .filter(|i| !i.choices.is_empty())
            .map(|i| i.label.chars().count())
            .max()
            .unwrap_or(0);
        let widest = m
            .items
            .iter()
            .map(|i| i.row(pad).0.chars().count())
            .max()
            .unwrap_or(0);
        // A note of short lines, as a review's summary, each line in full.
        let note_w = m.note.as_deref().map_or(0, |n| {
            n.lines()
                .map(|l| l.chars().count())
                .max()
                .unwrap_or(0)
                .min(60)
        });
        let bw = (widest.max(note_w).max(m.title.chars().count() + 2).max(24) + 4)
            .min(w.saturating_sub(2));
        // A line of its own for each line of the note, in the note's colour,
        // or in its parts' own styles, folded at the same places.
        let fold = bw.saturating_sub(4);
        let note: Vec<Parts> = m.note.as_deref().map_or(vec![], |n| {
            n.lines()
                .enumerate()
                .flat_map(|(k, l)| match m.painted.iter().find(|(at, _)| *at == k) {
                    Some((_, parts)) => wrap_parts(parts, fold),
                    None => wrap(l, fold)
                        .into_iter()
                        .map(|l| vec![(l, color::note())])
                        .collect(),
                })
                .collect()
        });
        let below = if note.is_empty() { 0 } else { note.len() + 1 };
        let rows = m.items.len().min(h.saturating_sub(2 + below).max(1));
        // Longer than its box: the item selected in sight; scrolled by the
        // wheel, moved by the lines it turned, as far as the last item on
        // the bottom line, and since, until a key, where the wheel left it.
        if let Some(n) = turned {
            m.top = moved(m.top, n, m.items.len().saturating_sub(rows));
        }
        if !m.wheeled {
            if m.sel < m.top {
                m.top = m.sel;
            } else if m.sel >= m.top + rows {
                m.top = m.sel + 1 - rows;
            }
        }
        let bh = rows + 2 + below;
        let at = m.at;
        let (x, y) = self.boxed_at(area, bw, bh, at);
        let Mode::Menu(m) = &self.mode else { return };
        window(buf, area, x, y, bw, bh, &m.title, color::meta());
        spot_in(&self.spots, area, (x, y, bw, bh), Spot::Box);
        self.scrolls_on(area, (x, y, bw, bh), Wheeled::Menu);
        // Longer than its box, its scroll bar beside its items, in the box's
        // right border.
        self.box_bar(
            Wheeled::Menu,
            area,
            (x, y, bw),
            rows,
            Shown {
                top: m.top,
                rows,
                all: m.items.len(),
            },
            color::meta(),
        );
        for (r, (i, item)) in m
            .items
            .iter()
            .enumerate()
            .skip(m.top)
            .take(rows)
            .enumerate()
        {
            if item.action == Action::Line {
                put(
                    buf,
                    area,
                    x + 1,
                    y + 1 + r,
                    bw - 2,
                    &"─".repeat(bw - 2),
                    color::meta(),
                );
                continue;
            }
            spot_in(
                &self.spots,
                area,
                (x + 1, y + 1 + r, bw - 2, 1),
                Spot::Item(i),
            );
            let mut st = if item.enabled {
                Style::new()
            } else {
                color::dim()
            };
            if i == m.sel {
                st = on_cursor(st);
            }
            let (text, choices) = item.row(pad);
            put(
                buf,
                area,
                x + 1,
                y + 1 + r,
                bw - 2,
                &fit(&format!(" {text}"), bw - 2),
                st,
            );
            // Of more than one dropdown, the one ← → pick in underlined.
            if i == m.sel && item.choices.len() > 1 {
                let on = m.choice.min(item.choices.len() - 1);
                let span: Vec<(usize, usize)> = choices
                    .iter()
                    .filter(|c| c.0 == on)
                    .map(|&(_, _, start, width)| (start, start + width))
                    .collect();
                if let (Some(&(from, _)), Some(&(_, to))) = (span.first(), span.last())
                    && 1 + from < bw - 2
                {
                    let part: String = text.chars().skip(from).take(to - from).collect();
                    put(
                        buf,
                        area,
                        x + 2 + from,
                        y + 1 + r,
                        (to - from).min(bw - 3 - from),
                        &part,
                        st.add_modifier(Modifier::UNDERLINED),
                    );
                }
            }
            // Each choice a spot of its own, over the item's: a click picks it.
            // One grayed, dim, but under the cursor, which looks the same on
            // every line.
            for (d, k, start, width) in choices {
                if 1 + start < bw - 2 {
                    spot_in(
                        &self.spots,
                        area,
                        (x + 2 + start, y + 1 + r, width.min(bw - 3 - start), 1),
                        Spot::Choice(i, d, k),
                    );
                    if i != m.sel && item.choices[d].list.get(k).is_some_and(|ch| !ch.enabled) {
                        let part: String = text.chars().skip(start).take(width).collect();
                        put(
                            buf,
                            area,
                            x + 2 + start,
                            y + 1 + r,
                            width.min(bw - 3 - start),
                            &part,
                            color::dim(),
                        );
                    }
                }
            }
        }
        for (k, line) in note.iter().enumerate() {
            let mut at = 0;
            for (text, st) in line {
                put(
                    buf,
                    area,
                    x + 2 + at,
                    y + 2 + rows + k,
                    fold.saturating_sub(at),
                    text,
                    *st,
                );
                at += text.chars().count();
            }
        }
    }

    /// Where a box `bw` by `bh`, a menu or the ask dialog, is drawn in
    /// `area`: opened by a click on the cell `at`, next to that cell, over
    /// the comment being written too, as a click out of the box goes back
    /// to that comment. Else beside the comment being written, not over
    /// it: under it where there is room, else above it; else in the middle.
    fn boxed_at(&self, area: Rect, bw: usize, bh: usize, at: Option<(u16, u16)>) -> (usize, usize) {
        let (w, h) = (area.width as usize, area.height as usize);
        if let Some((cx, cy)) = at {
            return (next_to(cx, area.x, bw, w), next_to(cy, area.y, bh, h));
        }
        let centered = h.saturating_sub(bh) / 2;
        let y = match (self.pending.is_some(), self.edit_box.get()) {
            (true, Some(b)) => {
                let top = (b.y as usize).saturating_sub(area.y as usize);
                let bottom = top + b.height as usize;
                if bottom + bh <= h {
                    bottom
                } else if top >= bh {
                    top - bh
                } else {
                    centered
                }
            }
            _ => centered,
        };
        (w.saturating_sub(bw) / 2, y)
    }

    fn draw_help(&mut self, buf: &mut Buffer, area: Rect) {
        let turned = self.turned(Wheeled::Help);
        let Mode::Help { lines, top, .. } = &mut self.mode else {
            return;
        };
        let (w, h) = (area.width as usize, area.height as usize);
        let bw = (w * 2 / 3).clamp(30.min(w), 72.min(w));
        let mut text: Vec<(String, Style)> = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            // What enter does is what is asked about: it comes first.
            let st = if i == 0 {
                Style::new().add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            text.extend(wrap(l, bw.saturating_sub(4)).into_iter().map(|l| (l, st)));
        }
        let bh = (text.len() + 2).min(h);
        // Taller than its box: from the line the wheel scrolled it to, as
        // far as its last line on the box's bottom one.
        let room = bh.saturating_sub(2);
        if let Some(n) = turned {
            *top = moved(*top, n, text.len().saturating_sub(room));
        }
        let first = (*top).min(text.len().saturating_sub(room));
        let (x, y) = (w.saturating_sub(bw) / 2, h.saturating_sub(bh) / 2);
        window(buf, area, x, y, bw, bh, "what can I do here", color::meta());
        spot_in(&self.spots, area, (x, y, bw, bh), Spot::Box);
        self.scrolls_on(area, (x, y, bw, bh), Wheeled::Help);
        self.box_bar(
            Wheeled::Help,
            area,
            (x, y, bw),
            room,
            Shown {
                top: first,
                rows: room,
                all: text.len(),
            },
            color::meta(),
        );
        for (k, (l, st)) in text.iter().skip(first).take(room).enumerate() {
            put(buf, area, x + 2, y + 1 + k, bw - 4, l, *st);
        }
    }

    /// The comment being written: in the editor, or waiting on what the
    /// menu Esc opened says to do with it, still where it is, to be read
    /// again before choosing.
    fn writing(&self) -> Option<&Edit> {
        match &self.mode {
            Mode::Edit(e) => Some(e),
            Mode::Menu(_) | Mode::Ask(_) => self.pending.as_ref(),
            Mode::Lines(l) => Some(&l.back),
            _ => None,
        }
    }

    /// How many lines the editor box takes in `area`, if a comment is
    /// being written in `pane`.
    fn editor_height(&self, area: Rect, pane: Focus) -> usize {
        match self.writing() {
            Some(e) if e.pane == pane => {
                let (w, h) = (area.width as usize, area.height as usize);
                (e.ed.height(w.saturating_sub(2)) + 2).clamp(4, (h / 2).max(4))
            }
            _ => 0,
        }
    }

    /// The editor box for the comment being written in `pane`, if one is,
    /// at `y` of `area`: drawn, and where the terminal's cursor goes, but
    /// while a menu says what to do with it.
    fn draw_editor(
        &self,
        buf: &mut Buffer,
        area: Rect,
        y: usize,
        pane: Focus,
    ) -> Option<(u16, u16)> {
        let e = self.writing()?;
        if e.pane != pane {
            return None;
        }
        let (w, h) = (area.width as usize, area.height as usize);
        let bh = self.editor_height(area, pane);
        let y = y.min(h.saturating_sub(bh));
        let title = match &e.target {
            Target::Stack => "a comment on the stack".to_string(),
            Target::Patch(_) => "a comment on the patch".to_string(),
            Target::Line { preview, .. } => format!("a comment on: {}", short(preview, 30)),
            Target::Reply { .. } => "a reply".to_string(),
            Target::Edit { change, id } => {
                let reply = self
                    .db
                    .note(change, id)
                    .is_some_and(|n| thread_turns(&n.text).len() > 1);
                format!(
                    "your {}: edit it, or add to it",
                    if reply { "reply" } else { "comment" }
                )
            }
            Target::Turn { change, id, turn } => {
                let t = self
                    .db
                    .note(change, id)
                    .and_then(|n| all_turns(&n.text).into_iter().nth(*turn));
                format!(
                    "{}: edit it",
                    t.map_or("the turn".into(), |t| t.name(*turn))
                )
            }
            Target::Rewind { change, id, from } => {
                let t = self
                    .db
                    .note(change, id)
                    .and_then(|n| all_turns(&n.text).into_iter().nth(*from));
                format!(
                    "rewind from {}: write what replaces it",
                    t.map_or("your turn".into(), |t| t.name(*from))
                )
            }
            Target::About(rev) => format!("a question on @{rev}, for the agent to answer"),
            Target::Answer { .. } => "your answer to the agent's reply".to_string(),
            #[cfg(feature = "try-push")]
            Target::TaskAnswer { .. } => {
                "your answer to why the agent selected this task".to_string()
            }
            Target::ToolAnswer { .. } => {
                "your answer to what the agent said of this tool".to_string()
            }
        };
        spot_in(&self.spots, area, (0, y, w, bh), Spot::Editor);
        self.scrolls_on(area, (0, y, w, bh), Wheeled::Editor);
        self.edit_box.set(Some(Rect::new(
            area.x,
            area.y + y as u16,
            w as u16,
            bh as u16,
        )));
        let cursor = e.ed.draw(buf, area, 0, y, w, bh, &title, self.esc_does(e));
        // Taller than its box, its scroll bar beside the text, in the box's
        // right border, in the colour of its frame.
        let (top, rows, all) = e.ed.showed();
        self.box_bar(
            Wheeled::Editor,
            area,
            (0, y, w),
            rows,
            Shown { top, rows, all },
            color::note(),
        );
        matches!(self.mode, Mode::Edit(_)).then_some(cursor)
    }

    fn draw_list(&mut self, buf: &mut Buffer, area: Rect) -> Option<(u16, u16)> {
        let w = area.width as usize;
        self.scrolls_in(area, Wheeled::Patches);
        // The header: the stack's own place.
        let header = self.list_header();
        let mut st = color::header();
        if self.on_stack {
            st = if self.focus == Focus::List && !self.on_banner {
                on_cursor(st)
            } else {
                // As a patch picked is, on what the cursor's pane is not:
                // underlined is the mouse over it.
                st.patch(color::picked())
            };
        }
        put(buf, area, 0, 0, w, &fit(&header, w), st);
        self.spot(area, (0, 0, w), Spot::Patch(None));
        let Some(s) = self.current().cloned() else {
            let say = if self.db.names().contains(&self.stack.as_str()) {
                format!(
                    "{} is deleted: Undo, in the menu, brings it back",
                    self.stack
                )
            } else {
                "no stack yet: Space for the ways to make one".to_string()
            };
            for (y, line) in wrap(&say, w.saturating_sub(2)).iter().enumerate() {
                put(buf, area, 1, y + 1, w, line, color::dim());
            }
            return None;
        };
        let editing = self
            .writing()
            .filter(|e| e.pane == Focus::List)
            .map(|e| e.target.clone());
        // A comment being written goes under what it is on, the patches
        // below it further down.
        let edit_h = self.editor_height(area, Focus::List);
        let mut cursor = None;
        let mut y = 1;
        if editing == Some(Target::Stack) {
            cursor = self.draw_editor(buf, area, y, Focus::List);
            y += edit_h;
        }
        if s.patches.is_empty() {
            put(buf, area, 1, y, w, "an empty stack", color::dim());
            y += 1;
        }
        // Being moved, the patch shows where it would go.
        let mut order: Vec<usize> = (0..s.patches.len()).collect();
        let (on, moving) = match self.mode {
            Mode::Moving { from, to } => {
                let p = order.remove(from);
                order.insert(to, p);
                (to, true)
            }
            _ => (self.sel, false),
        };
        // HEAD, as it is drawn among the patches (`head_graph`).
        let graph = self.head_graph(s.patches.len());
        let lead = |at: usize| {
            graph
                .as_ref()
                .and_then(|g| g.leads.get(at))
                .cloned()
                .unwrap_or_else(|| (" ".into(), " ".into()))
        };
        // Each patch's lines: its lead (the mark of its commit in your
        // checkout, or where HEAD forks, the graph), its number, the status
        // of its revision on Phabricator and right after it whether
        // Phabricator has this exact version, or was submitted since it was
        // last read, in a column as wide as the widest (blank where none is
        // known; no column while no status nor mark is, no letters while no
        // status is, and no cell for the marks while none is shown), its
        // title whole,
        // folded under itself where the pane is narrower, and its tags at
        // the end of its first (`patches_said`), reading in columns as
        // wide on every line, which the title leaves room for.
        let statuses = self.statuses_said();
        let (letters, marks) = Self::status_col(&statuses);
        let patches = self.patches_said();
        let lines: Vec<Vec<String>> = order
            .iter()
            .enumerate()
            .map(|(at, &i)| {
                let (said, tag) = &patches[i];
                let mark = if moving && at == on {
                    " ↕".to_string()
                } else {
                    format!("{:>2}", at + 1)
                };
                let status = match (letters, marks, statuses.get(i).copied().unwrap_or_default()) {
                    (0, 0, _) => String::new(),
                    (_, _, (letter, synced)) => format!(
                        "{}{} ",
                        fit(letter.unwrap_or_default(), letters),
                        fit(synced.unwrap_or_default(), marks)
                    ),
                };
                let (first, next) = lead(at);
                let head = format!("{first}{mark} {status}");
                let (head_w, tag_w) = (head.chars().count(), tag.chars().count());
                let mut folded = vec![said.clone()];
                if head_w + said.chars().count() + tag_w > w {
                    folded = wrap(said, w.saturating_sub(head_w + tag_w).max(1));
                }
                if folded.is_empty() {
                    folded.push(String::new());
                }
                folded
                    .iter()
                    .enumerate()
                    .map(|(k, part)| match k {
                        0 => format!(
                            "{}{tag}",
                            fit(&format!("{head}{part}"), w.saturating_sub(tag_w))
                        ),
                        _ => format!(
                            "{next}{}{part}",
                            " ".repeat(head_w.saturating_sub(next.chars().count()))
                        ),
                    })
                    .collect()
            })
            .collect();
        // Listing files: those of the patch picked, under it, a line each;
        // reading, each with its lines left to mark read, as marked now.
        let files = self.files_listed();
        let read = match self.patch_id() {
            Some(id) if self.reading && !files.is_empty() => {
                Some(self.db.read_keys(&self.db.patch(&id).change))
            }
            _ => None,
        };
        let whitespace = self.cfg.view.whitespace_needs_review;
        let left = |f: &FileStat| {
            read.as_ref()
                .map(|r| f.to_read(whitespace).filter(|k| !r.contains(*k)).count())
        };
        let mut entries: Vec<ListEntry> = Vec::new();
        for (at, (&i, its)) in order.iter().zip(lines).enumerate() {
            entries.push((Listed::Patch(at, i), its));
            if at == on {
                // Under a patch of a branch drawn first, the graph's line
                // goes on beside its files.
                let next = lead(at).1;
                entries.extend(files.iter().enumerate().map(|(k, f)| {
                    let line = file_line(f, left(f), w);
                    let line = match next.starts_with('│') {
                        true => format!("│{}", line.chars().skip(1).collect::<String>()),
                        false => line,
                    };
                    (Listed::File(k), vec![line])
                }));
            }
        }
        // HEAD of the checkout stacked runs in: after the patches it has as
        // commits, under the header at the base or elsewhere; forked from
        // the stack, after the commits it alone has, which are drawn only.
        let moving_head = matches!(self.mode, Mode::MovingHead { .. });
        let on_head = self.on_head();
        if let Some(g) = &graph {
            let at = entries
                .iter()
                .position(|(e, _)| matches!(e, Listed::Patch(at, _) if *at == g.slot))
                .unwrap_or(entries.len());
            let mut rows: Vec<ListEntry> = g
                .commits
                .iter()
                .enumerate()
                .map(|(k, c)| (Listed::Commit(k), vec![c.clone()]))
                .collect();
            rows.push((Listed::Head, g.head_lines(w)));
            entries.splice(at..at, rows);
        }
        // The pick, listing files: the file the cursor is on, in this pane;
        // from another, the file the middle's cursor is in. Else the patch.
        let file_pick = match self.focus {
            _ if files.is_empty() => None,
            Focus::List => self.file_on(),
            _ => self.file_at_cursor(),
        };
        // The entry kept in sight: the one the cursor is on; while a comment
        // on the patch is written, the patch, as its box goes under it.
        let box_under = matches!(editing, Some(Target::Patch(_)));
        let on_entry = entries
            .iter()
            .position(|(e, _)| match (moving_head || on_head, file_pick) {
                _ if box_under => matches!(e, Listed::Patch(at, _) if *at == on),
                (true, _) => *e == Listed::Head,
                (false, Some(k)) => *e == Listed::File(k),
                (false, None) => matches!(e, Listed::Patch(at, _) if *at == on),
            })
            .unwrap_or(0);
        let h = area.height as usize;
        let room = h.saturating_sub(1 + edit_h);
        let end = |top: usize, room: usize| list_end(&entries, top, room);
        // The first shown: the entry shown first when last drawn, found
        // again, which `list_scrolled` moves only as far as the cursor
        // needs. A patch by its place, else where it was among the entries;
        // a file among those of the same patch. A file gone with them, no
        // longer listed: the entry that came after them, when it was in
        // sight (under the lines of their patch pinned over them, if they
        // were), so that the pane stays as it was without them (as when ↑
        // went onto the last of them from the top line, and ↓ goes back);
        // else as from the top of the list. HEAD's rows by where they were,
        // so that the pane stays as HEAD moves along it.
        let listed_of = self.patch_id().filter(|_| !files.is_empty());
        let kept = self.patches_top.as_ref().map_or(0, |t| match t.entry {
            Listed::Patch(a, _) => entries
                .iter()
                .position(|(e, _)| matches!(e, Listed::Patch(b, _) if *b == a))
                .unwrap_or(t.at),
            Listed::File(k) if t.of == listed_of => entries
                .iter()
                .position(|(e, _)| *e == Listed::File(k))
                .unwrap_or(0),
            Listed::File(k) => {
                let Some(of) = t.of.as_deref() else { return 0 };
                let below = self.files_of(of).len().saturating_sub(k);
                let i = s.patches.iter().position(|p| p == of);
                match entries
                    .iter()
                    .position(|(e, _)| matches!(e, Listed::Patch(_, j) if Some(*j) == i))
                {
                    Some(at) if below + t.own_pinned < room => at + 1,
                    _ => 0,
                }
            }
            Listed::Head | Listed::Commit(_) => t.at,
        });
        // Scrolled by the wheel: as many entries further as the lines it
        // turned take; and since, until a key, where the wheel left it, as
        // far as the list's end, the pick in sight or not. HEAD's line shown
        // first, in its place, shows what the entry after it shown first
        // shows, HEAD's line pinned over it (drawn as HEAD in its place,
        // below): down from there, from that entry, else a line down would
        // show the same again, and the wheel would never go past HEAD a
        // line at a time.
        let head_first = matches!(entries.get(kept), Some((Listed::Head, its)) if its.len() == 1)
            && kept + 1 < entries.len();
        let kept = match self.turned(Wheeled::Patches) {
            Some(n) if n > 0 && head_first => list_moved(&entries, kept + 1, n),
            Some(n) => list_moved(&entries, kept, n),
            None => kept,
        };
        let free = self.free(Wheeled::Patches);
        let scrolled = |rows: usize| match free {
            true => kept.min(list_up_from(
                &entries,
                entries.len().saturating_sub(1),
                rows,
            )),
            false => list_scrolled(&entries, on_entry, kept, rows),
        };
        let mut top = scrolled(room);
        // HEAD's line out of sight, the stack too long for the pane: a line
        // is taken from the patches for it. Next to those shown, it is in
        // its place; else it is on the pane's edge it is beyond, `↓` (`↑`)
        // saying the patches go on between.
        let head_at = entries.iter().position(|(e, _)| *e == Listed::Head);
        let head_out =
            |top: usize, rows: usize| head_at.is_some_and(|k| k < top || k >= end(top, rows));
        // The lines left for the entries from `top`, the lines pinned aside.
        let mut rows = room;
        let mut head_line = head_out(top, room);
        if head_line {
            rows = room.saturating_sub(1);
            top = scrolled(rows);
        }
        // The cursor on a file listed (from another pane, the file the
        // middle's cursor is in), the lines of its patch scrolled past: they
        // are pinned on the pane's top, whole, as they are drawn in their
        // place, the files going on under them, and the pane scrolls only
        // once the cursor would leave the lines under them. In a pane too
        // small for all of them and a line for the file, the first of them,
        // as many as leave that line: none in a pane of a line. HEAD's line,
        // out of sight, keeps the line it takes. Not while the pane stays
        // where the wheel left it: the file may be out of sight too.
        let own_at = match entries.get(on_entry) {
            Some((Listed::File(_), _)) => entries
                .iter()
                .position(|(e, _)| matches!(e, Listed::Patch(at, _) if *at == on)),
            _ => None,
        };
        let mut own_pinned = 0;
        if let Some(p) = own_at.filter(|&p| p < top && !free) {
            own_pinned = entries[p].1.len().min(rows.saturating_sub(1));
            top = list_scrolled(&entries, on_entry, kept, rows - own_pinned);
            // HEAD's line in sight until then, and no longer: a line taken
            // for it too.
            if !head_line && head_out(top, rows - own_pinned) {
                head_line = true;
                rows = room.saturating_sub(1);
                own_pinned = own_pinned.min(rows.saturating_sub(1));
                top = list_scrolled(&entries, on_entry, kept, rows - own_pinned);
            }
        }
        let rows = rows - own_pinned;
        let mut pinned: Option<(bool, String)> = None;
        // Pinned, HEAD's row has no graph beside it, and says where HEAD
        // is alone.
        let plain = graph
            .as_ref()
            .map_or(String::new(), |g| format!(" ▶ {}", g.head_pinned));
        if let Some(k) = head_at.filter(|_| head_line) {
            // Just above, in its place, as long as it takes no more than the
            // line pinned would.
            if k + 1 == top && entries[k].1.len() == 1 {
                top = k;
            } else if k < top {
                pinned = Some((true, plain.replacen('▶', "↑", 1)));
            } else if k > end(top, rows) {
                pinned = Some((false, plain.replacen('▶', "↓", 1)));
            }
        }
        let top_entry = entries.get(top).map(|(e, _)| *e);
        self.patches_top = top_entry.map(|entry| ListTop {
            entry,
            of: listed_of.filter(|_| matches!(entry, Listed::File(_))),
            at: top,
            own_pinned,
        });
        if let Some((true, line)) = &pinned {
            put(buf, area, 0, y, w, &fit(line, w), color::meta());
            y += 1;
        }
        let bottom = if matches!(pinned, Some((false, _))) {
            h.saturating_sub(1)
        } else {
            h
        };
        // The cursor on the pick, in this pane, or on a patch being moved;
        // else the pick as it is in a pane the cursor is not in: on the
        // banner, it is in none.
        let here = (self.focus == Focus::List && !self.on_banner) || moving;
        let pick = |st: Style| {
            if here {
                on_cursor(st)
            } else {
                st.patch(color::picked())
            }
        };
        // A patch's lines: the patch picked, unless one of its files is the
        // pick, or HEAD's row.
        let patch_st = |at: usize| {
            let mut st = Style::new();
            if at == on && !self.on_stack && !moving_head && !on_head && file_pick.is_none() {
                st = pick(st);
            }
            st
        };
        // Pinned, the patch's lines are drawn as in their place, and a click
        // on them goes to the patch.
        if let Some(p) = own_at.filter(|_| own_pinned > 0)
            && let (Listed::Patch(at, _), its) = &entries[p]
        {
            for line in its.iter().take(own_pinned) {
                put(buf, area, 0, y, w, &fit(line, w), patch_st(*at));
                self.spot(area, (0, y, w), Spot::Patch(Some(*at)));
                y += 1;
            }
        }
        // Longer than the pane, its scroll bar beside the rows under its
        // header, in the line on its right: the lines of the entries before
        // the first shown, of the room left for them, of all of them.
        let lines = |es: &[ListEntry]| es.iter().map(|(_, its)| its.len()).sum::<usize>();
        let shown = Shown {
            top: lines(&entries[..top.min(entries.len())]),
            rows: bottom.saturating_sub(y),
            all: lines(&entries),
        };
        self.pane_bar(
            Wheeled::Patches,
            area,
            buf.area,
            (1, h.saturating_sub(1)),
            shown,
        );
        for (entry, its) in entries.iter().skip(top) {
            if y >= bottom {
                break;
            }
            let (at, i) = match *entry {
                Listed::Patch(at, i) => (at, i),
                Listed::File(k) => {
                    let st = if file_pick == Some(k) {
                        pick(Style::new())
                    } else {
                        Style::new()
                    };
                    put(buf, area, 0, y, w, &its[0], st);
                    self.spot(area, (0, y, w), Spot::File(k));
                    y += 1;
                    continue;
                }
                // HEAD's row: the cursor there, or the pick; the commits HEAD
                // alone has, drawn only.
                Listed::Head => {
                    let st = match (moving_head, on_head) {
                        (true, _) => on_cursor(color::meta()),
                        (false, true) => pick(color::meta()),
                        (false, false) => color::meta(),
                    };
                    for line in its {
                        if y >= bottom {
                            break;
                        }
                        put(buf, area, 0, y, w, &fit(line, w), st);
                        self.spot(area, (0, y, w), Spot::HeadRow);
                        y += 1;
                    }
                    continue;
                }
                Listed::Commit(_) => {
                    put(buf, area, 0, y, w, &fit(&its[0], w), color::meta());
                    y += 1;
                    continue;
                }
            };
            let st = patch_st(at);
            for line in its {
                if y >= bottom {
                    break;
                }
                put(buf, area, 0, y, w, &fit(line, w), st);
                self.spot(area, (0, y, w), Spot::Patch(Some(at)));
                y += 1;
            }
            let change = self.db.patch(&s.patches[i]).change.clone();
            if editing == Some(Target::Patch(change)) {
                cursor = self.draw_editor(buf, area, y, Focus::List);
                y += edit_h;
            }
        }
        if let Some((false, line)) = &pinned {
            put(buf, area, 0, bottom, w, &fit(line, w), color::meta());
        }
        cursor
    }

    /// How HEAD of the checkout stacked runs in is drawn among the stack's
    /// `n` patches, if it is a checkout of the stack's repository. On the
    /// stack, `▶ HEAD main` (its branch, else its commit) after the patches
    /// it has, each commit's mark before its patch's number: `≠`, its
    /// message other than the patch's; `!`, a revision named that the
    /// patch does not name. On another base, under the header, `off the
    /// stack`. Forked from the stack: the trunk the two share, each patch
    /// `●` or its mark; then the shorter of the two branches, then the
    /// longer, the first drawn `├`, its next rows `│`, the other `└`; the
    /// stack's patches `●`, all of them; the commits HEAD alone has `○`, by
    /// their subject, three rows at most, the last `… N more commits` when
    /// they do not fit; and HEAD's row after them. While there is a `!`,
    /// HEAD's row ends `· locked below patch N`. Moving HEAD, or a patch,
    /// the patches as they are and HEAD's row alone.
    fn head_graph(&self, n: usize) -> Option<Graph> {
        use crate::head::At;
        let h = self.head_here()?;
        let pinned = format!("HEAD {}", h.on());
        let plain = |slot: usize, sign: char, said: String| Graph {
            leads: vec![(" ".into(), " ".into()); n],
            slot: slot.min(n),
            commits: vec![],
            head_lead: " ",
            head_next: " ",
            head_sign: sign,
            head_said: said,
            head_pinned: pinned.clone(),
        };
        let on = match (&self.mode, &h.at) {
            (Mode::MovingHead { to }, _) => return Some(plain(*to, '↕', pinned.clone())),
            (_, At::Elsewhere) => return Some(plain(0, '▶', format!("{pinned}: off the stack"))),
            (Mode::Moving { .. }, At::Stack(on)) => {
                return Some(plain(on.commits.len(), '▶', pinned.clone()));
            }
            (_, At::Stack(on)) => on,
        };
        let said = match h.locked() {
            0 => pinned.clone(),
            l => format!("{pinned} · locked below patch {l}"),
        };
        let k = on.commits.len().min(n);
        let sign =
            |i: usize, none: &str| h.mark(i).map_or(none.to_string(), |m| m.sign().to_string());
        // On the stack: as the patches are, each commit's mark before its
        // patch's number.
        if on.above.is_empty() {
            let mut g = plain(k, '▶', said);
            for (i, l) in g.leads.iter_mut().enumerate().take(k) {
                l.0 = sign(i, " ");
            }
            return Some(g);
        }
        // Forked: the trunk, then the shorter branch, then the longer.
        let (stack_n, head_n) = (n - k, on.above.len());
        let head_first = head_n <= stack_n;
        let graph = |first_drawn: bool, first_row: bool| match (first_drawn, first_row) {
            (true, true) => "├",
            (true, false) => "│",
            (false, true) => "└",
            (false, false) => " ",
        };
        let leads = (0..n)
            .map(|i| match i < k {
                true => (sign(i, "●"), " ".to_string()),
                false => (
                    format!("{}●", graph(!head_first, i == k)),
                    format!("{} ", graph(!head_first, false)),
                ),
            })
            .collect();
        let shown = if head_n <= crate::head::SUBJECTS {
            head_n
        } else {
            crate::head::SUBJECTS - 1
        };
        let mut commits: Vec<String> = on
            .subjects
            .iter()
            .take(shown)
            .enumerate()
            .map(|(j, s)| format!("{}○ {s}", graph(head_first, j == 0)))
            .collect();
        if head_n > shown {
            let more = head_n - shown;
            commits.push(format!(
                "{}○ … {} more commit{}",
                graph(head_first, false),
                crate::paint::thousands(more),
                if more == 1 { "" } else { "s" }
            ));
        }
        Some(Graph {
            leads,
            slot: if head_first { k } else { n },
            commits,
            head_lead: graph(head_first, false),
            head_next: graph(head_first, false),
            head_sign: '▶',
            head_said: said,
            head_pinned: pinned,
        })
    }

    /// The middle at `area`: the patch, or the stack. In the unified view
    /// split in two, with the room it needs, the patch in each half, a line
    /// between them: the half the cursor is in first, as the comments pane
    /// lists its rows; then the other.
    fn draw_middle(&mut self, buf: &mut Buffer, area: Rect) -> Option<(u16, u16)> {
        self.middle_w = area.width as usize;
        if !self.halves_drawn() {
            self.scrolls_in(area, Wheeled::Middle);
            return self.draw_patch(buf, area);
        }
        // The cursor in a side pane: the half beside that pane is the
        // cursor's.
        self.half_beside(self.focus);
        let w = area.width as usize;
        let left_w = (w - 1) / 2;
        let left = Rect::new(area.x, area.y, left_w as u16, area.height);
        let right = Rect::new(
            area.x + left_w as u16 + 1,
            area.y,
            (w - 1 - left_w) as u16,
            area.height,
        );
        for y in 0..area.height {
            buf.set_string(area.x + left_w as u16, area.y + y, "│", color::meta());
        }
        // Each half a region of its own, for text selected in StackED.
        self.areas.borrow_mut().extend([left, right]);
        let (here, there) = if self.in_right() {
            (right, left)
        } else {
            (left, right)
        };
        self.scrolls_in(here, Wheeled::Middle);
        self.scrolls_in(there, Wheeled::Beside);
        let cursor = self.draw_patch(buf, here);
        self.draw_beside(buf, there);
        cursor
    }

    /// The half of the middle split in two that the cursor is not in, at
    /// `area`: its own rows, built and drawn as the middle's are, its
    /// cursor drawn as a pane's pick; its own in the middle's fields
    /// meanwhile.
    fn draw_beside(&mut self, buf: &mut Buffer, area: Rect) {
        let Some(h) = self.halves.as_mut() else {
            return;
        };
        let mut other = std::mem::take(&mut *h.other);
        self.swap_half(&mut other);
        self.drawing_beside = true;
        self.draw_patch(buf, area);
        self.drawing_beside = false;
        self.swap_half(&mut other);
        if let Some(h) = self.halves.as_mut() {
            *h.other = other;
        }
    }

    fn draw_patch(&mut self, buf: &mut Buffer, area: Rect) -> Option<(u16, u16)> {
        let (w, h) = (area.width as usize, area.height as usize);
        self.mid_w = w;
        self.mid_h = h;
        let layout = self.drawn_layout(w);
        let half = w.saturating_sub(3) / 2;
        let margin = if self.reading && !self.no_patch() {
            MARGIN_W
        } else {
            0
        };
        let fold = match layout {
            Layout::Unified => w,
            _ => half,
        };
        // The other half of the middle split in two, drawn: its cursor is
        // not the cursor, and neither the search of the middle nor the
        // comment being written is in it.
        let beside = self.drawing_beside;
        self.rebuild(fold.saturating_sub(margin + 1));
        // Built anew under the search of the middle: what it found, again.
        if !beside {
            self.find_again();
        }
        if self.rows.is_empty() {
            return None;
        }
        // Reading: what Space would mark read at the cursor, or else what
        // Delete would unmark, marked in the margin; nothing with the cursor
        // on a comment, where they mark nothing; in the other half, the
        // lines read alone.
        let ticks = (margin > 0).then(|| {
            let here = !(beside || self.on_comment_row() || self.on_line_row());
            self.reading_ticks(here)
        });
        let ticks = ticks.as_ref();
        // Where a comment being written here goes: under its line, or the
        // comment it answers, which then shows. Its box takes `gap` lines
        // there, and what it would hide comes after it.
        let anchor = if beside { None } else { self.editor_anchor() };
        let gap = if anchor.is_some() {
            self.editor_height(area, Focus::Diff)
        } else {
            0
        };
        let mut editor_y: Option<usize> = None;
        // Read on with Space: the row the cursor went on to, on the line it
        // was on, as long as the rows are those it was in.
        let keep = self
            .keep
            .take()
            .filter(|(built, ..)| anchor.is_none() && self.built.as_ref() == Some(built))
            .map(|(_, j, y)| (j, y));
        // Not while the cursor is on the banner: it comes back there. The
        // other half draws its pick wherever the cursor is.
        let lit = |i: usize, app: &App| {
            i == app.cursor && (app.drawing_beside || (app.focus != Focus::List && !app.on_banner))
        };
        // A patch's title, its message's first line: on the first line of
        // the middle once it is scrolled past, the rows under it.
        let title = if self.no_patch() {
            None
        } else {
            self.rows
                .iter()
                .position(|r| r.msg_at == Some(0) && r.note.is_none())
        };
        // Scrolled by the wheel: its view moved by the lines it turned, as
        // far as its last row on the bottom line, where the arrows stop it.
        // Until the next key, the view then stays where the wheel left it:
        // the cursor goes on the row under the mouse, and may be out of
        // sight where the mouse is over no row of its own.
        let turned = self.turned(if beside {
            Wheeled::Beside
        } else {
            Wheeled::Middle
        });
        let free = self.free(Wheeled::Middle);
        // Each row drawn: the line of the pane it is on, and where it starts.
        let mut drawn: Vec<(usize, usize, usize)> = Vec::new();
        // What the middle shows of its lines, for its scroll bar: the title
        // pinned, a line less of them.
        let shown: Shown;
        match layout {
            // A half of the middle split in two is unified too.
            Layout::Unified | Layout::Halves => {
                let pinned = |top: usize| h > 2 && title.is_some_and(|t| top > t);
                if let Some((j, y)) = keep {
                    self.top = top_for(j, y, pinned);
                }
                // As the review's pane scrolls (`wheel::scrolled`): the
                // title pinned at the end taking a row of the pane there.
                let end = self.rows.len().saturating_sub(h);
                self.top =
                    wheel::wheeled(h - pinned(end) as usize, self.rows.len(), self.top, turned);
                // The anchor, a third down, and the box under it, in sight;
                // else the cursor, unless free.
                let sight = match anchor {
                    Some(a) => Sight::Third(a..a + 1 + gap),
                    None if free => Sight::Nothing,
                    None => Sight::row(self.cursor),
                };
                self.top = wheel::in_sight(h, self.top, &sight);
                // Pinned, the title leaves the rows a line less: the cursor,
                // or the anchor and its box, in it.
                if pinned(self.top) {
                    let sight = match sight {
                        Sight::Third(s) => Sight::Span(s),
                        s => s,
                    };
                    self.top = wheel::in_sight(h - 1, self.top, &sight);
                }
                shown = Shown {
                    top: self.top,
                    rows: h - pinned(self.top) as usize,
                    all: self.rows.len(),
                };
                let mut y = 0;
                if pinned(self.top)
                    && let Some(t) = title
                {
                    self.draw_title(buf, area, w, t);
                    y = 1;
                }
                for i in self.top..self.rows.len() {
                    if y >= h {
                        break;
                    }
                    self.draw_row(buf, area, (0, y, w), i, lit(i, self), ticks);
                    drawn.push((i, y, 0));
                    y += 1;
                    if Some(i) == anchor {
                        editor_y = Some(y);
                        y += gap;
                    }
                }
            }
            Layout::Split => {
                let (lines, index) = split_lines(&self.rows);
                let cur = *index.get(&anchor.unwrap_or(self.cursor)).unwrap_or(&0);
                let at = anchor.and_then(|a| index.get(&a).copied());
                let pinned = |top: usize| {
                    h > 2 && title.and_then(|t| index.get(&t)).is_some_and(|&l| top > l)
                };
                let mut top = *index.get(&self.top).unwrap_or(&0);
                if let Some((j, y)) = keep
                    && let Some(&k) = index.get(&j)
                {
                    top = top_for(k, y, pinned);
                }
                let end = lines.len().saturating_sub(h);
                top = wheel::wheeled(h - pinned(end) as usize, lines.len(), top, turned);
                let sight = if anchor.is_some() || !free {
                    Sight::Span(cur..cur + 1 + gap)
                } else {
                    Sight::Nothing
                };
                top = wheel::in_sight(h, top, &sight);
                if pinned(top) {
                    top = wheel::in_sight(h - 1, top, &sight);
                }
                self.top = lines.get(top).map_or(0, split_row);
                shown = Shown {
                    top,
                    rows: h - pinned(top) as usize,
                    all: lines.len(),
                };
                let mut y = 0;
                if pinned(top)
                    && let Some(t) = title
                {
                    self.draw_title(buf, area, w, t);
                    y = 1;
                }
                for (k, line) in lines.iter().enumerate().skip(top) {
                    if y >= h {
                        break;
                    }
                    if let Some(i) = line.span {
                        self.draw_row(buf, area, (0, y, w), i, lit(i, self), ticks);
                        drawn.push((i, y, 0));
                    } else {
                        put(buf, area, half + 1, y, 1, "│", color::meta());
                        for (x, idx) in [(0, line.left), (half + 2, line.right)] {
                            match idx {
                                None => put(buf, area, x, y, half, &fit("~", half), color::dim()),
                                Some(i) => {
                                    self.draw_row(buf, area, (x, y, half), i, lit(i, self), ticks);
                                    drawn.push((i, y, x));
                                }
                            }
                        }
                    }
                    y += 1;
                    if Some(k) == at {
                        editor_y = Some(y);
                        y += gap;
                    }
                }
            }
            Layout::Compact => {
                let p = self.panes.clone();
                // The title above both panes: pinned, the panes under it.
                let above = |pos: &HashMap<usize, usize>, top: usize| {
                    title.and_then(|t| pos.get(&t)).is_some_and(|&k| k < top)
                };
                let pinned =
                    |c: &Compact| h > 2 && above(&p.lpos, c.top[0]) && above(&p.rpos, c.top[1]);
                // Read on with Space: the row on the line of the screen the
                // cursor was on, a line lower in the panes once they pin the
                // title over them. On a screen shorter than the cursor's
                // line, its row on the last line, kept in sight rather than
                // another row taken for it.
                let shorter =
                    anchor.is_none() && self.compact.y >= h - pinned(&self.compact) as usize;
                let keep = keep.or_else(|| shorter.then_some((self.cursor, h - 1)));
                if let Some((j, y)) = keep {
                    self.compact.keep(&p, j, y, h);
                    if pinned(&self.compact) {
                        self.compact.keep(&p, j, y.saturating_sub(1), h - 1);
                    }
                }
                // Scrolled by the wheel: the panes the arrows scroll, as far
                // as their ends, the cursor on its line of the screen.
                if let Some(n) = turned {
                    let panes_h = h - pinned(&self.compact) as usize;
                    self.compact.scroll_by(&p, n, panes_h);
                }
                let pin = pinned(&self.compact);
                let panes_h = h - pin as usize;
                // Moved by row (to a comment, to a comment being written):
                // the panes go there; with a box, in what it leaves of them.
                let lines_h = panes_h.saturating_sub(gap).max(1);
                if let Some(a) = anchor {
                    self.compact.resync(&p, a, lines_h);
                } else {
                    self.compact.resync(&p, self.cursor, panes_h);
                }
                if anchor.is_none()
                    && let Some(row) = self.compact.settle(&p, panes_h)
                {
                    self.cursor = row;
                }
                if pin && let Some(t) = title {
                    self.draw_title(buf, area, w, t);
                }
                let scroll = self.compact.scroll;
                // Its scroll bar's: the side the arrows scroll; scrolling
                // both, the longer, the one that goes on furthest.
                let side = match scroll {
                    Scroll::Left => 0,
                    Scroll::Right => 1,
                    Scroll::Both => usize::from(p.right.len() >= p.left.len()),
                };
                let lines = if side == 0 {
                    p.left.len()
                } else {
                    p.right.len()
                };
                shown = Shown {
                    top: self.compact.top[side],
                    rows: panes_h,
                    all: lines,
                };
                // The lines after the anchor's, under the box.
                let mut shift = pin as usize;
                for (k, (l, r)) in self.compact.lines(&p, lines_h).into_iter().enumerate() {
                    let y = k + shift;
                    if anchor.is_some() && editor_y.is_none() && (l == anchor || r == anchor) {
                        editor_y = Some(y + 1);
                        shift += gap;
                    }
                    if y >= h {
                        break;
                    }
                    let on = k == self.compact.y
                        && self.focus != Focus::List
                        && !self.on_banner
                        && anchor.is_none();
                    if l.is_none() && r.is_none() {
                        continue;
                    }
                    if l == r && l.is_some_and(|i| spans(self.rows[i].kind)) {
                        let i = l.unwrap();
                        self.draw_row(buf, area, (0, y, w), i, on, ticks);
                        drawn.push((i, y, 0));
                        continue;
                    }
                    put(buf, area, half + 1, y, 1, "│", color::meta());
                    // Both scrolling, the line is lit across; one alone, its
                    // side, or wherever the cursor's row is.
                    let (mut lit_l, mut lit_r) = (on, on);
                    if on && scroll != Scroll::Both {
                        let left = scroll == Scroll::Left;
                        if (if left { l } else { r }) == Some(self.cursor) {
                            (lit_l, lit_r) = (left, !left);
                        } else {
                            (lit_l, lit_r) = (l == Some(self.cursor), r == Some(self.cursor));
                        }
                    }
                    for (x, idx, sel) in [(0, l, lit_l), (half + 2, r, lit_r)] {
                        if let Some(i) = idx {
                            self.draw_row(buf, area, (x, y, half), i, sel, ticks);
                            drawn.push((i, y, x));
                        }
                    }
                }
                self.cursor_y = Some(self.compact.y + pin as usize);
            }
        }
        // The line the cursor is on, for Space to keep it there.
        if layout != Layout::Compact {
            self.cursor_y = drawn.iter().find(|d| d.0 == self.cursor).map(|d| d.1);
        }
        self.drawn_rows = drawn.iter().map(|&(i, y, _)| (i, y)).collect();
        // Longer than the pane, the scroll bar of the middle, or of the half
        // the cursor is in: in the line on its right, else in its last
        // column, which its rows, folded a column short of the pane, leave
        // blank. Read in place, the agent's stream's, beside its lines.
        if !beside {
            self.pane_bar(Wheeled::Middle, area, buf.area, (0, h), shown);
            self.stream_bar(area, buf.area, &drawn);
        }
        if anchor.is_some() {
            return self.draw_editor(buf, area, editor_y.unwrap_or(h / 3), Focus::Diff);
        }
        if !beside {
            self.draw_preview(buf, area, &drawn);
        }
        None
    }

    /// What a click on row `i` of the middle is on: in the other half of
    /// the middle split in two, while it is drawn, its row.
    fn row_spot(&self, i: usize) -> Spot {
        if self.drawing_beside {
            Spot::Beside(i)
        } else {
            Spot::Row(i)
        }
    }

    /// The patch's title, row `t`, on the first line of the middle at
    /// `area`, `w` wide: its row is scrolled past. A click on it goes to it.
    fn draw_title(&self, buf: &mut Buffer, area: Rect, w: usize, t: usize) {
        put(
            buf,
            area,
            0,
            0,
            w,
            &fit(&self.rows[t].text, w),
            color::header(),
        );
        self.spot(area, (0, 0, w), self.row_spot(t));
    }

    /// Row `i` at `(x, y)`, `w` wide: in the reading mode after its margin,
    /// a check if it is read, or what Space or Delete would make of it.
    /// `selected`, the cursor's row; in the other half of the middle split
    /// in two, that half's pick, as a pane draws what it has picked while
    /// the cursor is in another.
    fn draw_row(
        &self,
        buf: &mut Buffer,
        area: Rect,
        (x, y, w): (usize, usize, usize),
        i: usize,
        selected: bool,
        ticks: Option<&(Tick, HashSet<String>)>,
    ) {
        let row = &self.rows[i];
        let mut x0 = x;
        if let Some(ticks) = ticks {
            let (text, st) = tick_of(row, ticks);
            put(buf, area, x, y, MARGIN_W.min(w), text, st);
            x0 += MARGIN_W;
        }
        let tw = w.saturating_sub(x0 - x);
        let parts = match selected && self.drawing_beside {
            true => row_parts(row, false)
                .into_iter()
                .map(|(text, st)| (text, st.patch(color::picked())))
                .collect(),
            false => row_parts(row, selected),
        };
        put_parts(buf, area, x0, y, tw, &ruled(row, parts, tw));
        // The search of the middle is the cursor's half's alone.
        if !self.drawing_beside {
            self.paint_found(buf, area, (x0, y, tw), i);
        }
        self.spot(area, (x, y, w), self.row_spot(i));
    }

    /// The last row of what a comment being written in the middle goes
    /// under: its line and the comments on it, or the turns of the comment
    /// it answers, the agent's stream and the references under the editor.
    fn editor_anchor(&self) -> Option<usize> {
        self.editor_anchor_in(&self.rows)
    }

    /// The last of `rows` that a comment being written in the middle goes
    /// under, as `editor_anchor` says.
    fn editor_anchor_in(&self, rows: &[Row]) -> Option<usize> {
        let e = self.writing()?;
        if e.pane != Focus::Diff {
            return None;
        }
        let first = match &e.target {
            Target::Line { key, .. } => rows
                .iter()
                .position(|r| r.key.as_deref() == Some(key) && r.note.is_none())?,
            Target::Reply { id, .. } | Target::Edit { id, .. } => {
                rows.iter().position(|r| r.note.as_deref() == Some(id))?
            }
            // Where the turn written again was, or the turns rewound: under
            // what comes before it, over what comes after, the agent's
            // stream included.
            Target::Turn { id, turn, .. } | Target::Rewind { id, from: turn, .. } => {
                return rows.iter().rposition(|r| {
                    r.note.as_deref() == Some(id)
                        && !r.is_reference()
                        && !r.stream
                        && r.turn.is_none_or(|t| t < *turn)
                });
            }
            // Your answer to a reply, in its review: under the thread.
            Target::Answer { run, k } => {
                let id = &self.db.run(run)?.held.as_ref()?.replies.get(*k)?.id;
                return rows.iter().rposition(|r| r.note.as_deref() == Some(id));
            }
            _ => return None,
        };
        // A line folded: its last piece, its comments under it.
        let mut last = first;
        while rows.get(last + 1).is_some_and(|r| r.cont) {
            last += 1;
        }
        while rows
            .get(last + 1)
            .is_some_and(|r| matches!(r.kind, Kind::Comment | Kind::Stream))
        {
            if let Target::Reply { id, .. } | Target::Edit { id, .. } = &e.target
                && (rows[last + 1].note.as_deref() != Some(id)
                    || rows[last + 1].is_reference()
                    || rows[last + 1].stream)
            {
                break;
            }
            last += 1;
        }
        Some(last)
    }

    /// With the cursor in the comments pane, its comment in the middle:
    /// marked where it is if the middle shows it; else its thread over the
    /// top or the bottom, as it is above or below what the middle shows.
    /// The middle itself does not move.
    fn draw_preview(&self, buf: &mut Buffer, area: Rect, drawn: &[(usize, usize, usize)]) {
        if self.focus != Focus::Notes || self.notes_head || self.on_banner {
            return;
        }
        let (w, h) = (area.width as usize, area.height as usize);
        let notes = self.notes();
        let Some((head, id)) = notes.get(self.note_sel) else {
            return;
        };
        let head = *head;
        let end = (head..self.rows.len())
            .take_while(|&i| self.rows[i].note.as_ref() == Some(id))
            .last()
            .unwrap_or(head);
        let Some(first) = drawn.iter().map(|d| d.0).min() else {
            return;
        };
        if drawn.iter().any(|d| (head..=end).contains(&d.0)) {
            for &(i, y, x) in drawn {
                if (head..=end).contains(&i) {
                    put(
                        buf,
                        area,
                        x,
                        y,
                        1,
                        "▶",
                        by_style(self.rows[i].by.as_ref()).add_modifier(Modifier::BOLD),
                    );
                }
            }
            return;
        }
        let above = end < first;
        // The line it is on, every piece of it folded, then its thread, as
        // much as a third of the pane.
        let mut rows: Vec<&Row> = Vec::new();
        if let Some(a) = head
            .checked_sub(1)
            .filter(|&a| self.rows[a].note.is_none() && self.rows[a].key.is_some())
        {
            let first = (0..=a).rev().find(|&k| !self.rows[k].cont).unwrap_or(a);
            rows.extend(&self.rows[first..=a]);
        }
        rows.extend(&self.rows[head..=end]);
        let room = (h / 3).max(3).min(h).saturating_sub(1);
        rows.truncate(room);
        let bh = rows.len() + 1;
        let y0 = if above { 0 } else { h.saturating_sub(bh) };
        let n = notes.len();
        let rule = self.say_keys(if above {
            format!(
                "▲ comment {} of {n}, above · enter: go to it ",
                self.note_sel + 1
            )
        } else {
            format!(
                "▼ comment {} of {n}, below · enter: go to it ",
                self.note_sel + 1
            )
        });
        let rule = format!(
            "{rule}{}",
            "─".repeat(w.saturating_sub(rule.chars().count()))
        );
        let (rule_y, rows_y) = if above {
            (y0 + rows.len(), y0)
        } else {
            (y0, y0 + 1)
        };
        put(buf, area, 0, rule_y, w, &rule, color::meta());
        for (k, row) in rows.iter().enumerate() {
            put_parts(buf, area, 0, rows_y + k, w, &row_parts(row, false));
        }
    }

    /// The comments of what the middle shows, under a header: two lines
    /// each, a mark for where it stands, who and where, then its last word.
    fn draw_notes(&mut self, buf: &mut Buffer, area: Rect) -> Option<(u16, u16)> {
        let (w, h) = (area.width as usize, area.height as usize);
        self.scrolls_in(area, Wheeled::Notes);
        let change = self.subject_change()?;
        let notes = self.notes();
        let busy = self.busy();
        // The filter showing the closed ones, each as it was, as the middle
        // shows it.
        let closed: HashMap<String, Note> = match self.show {
            Show::Closed => self
                .closed()
                .into_iter()
                .map(|(_, n)| (n.id.clone(), n))
                .collect(),
            _ => HashMap::new(),
        };
        let all: Vec<Note> = notes
            .iter()
            .filter_map(|(_, id)| {
                self.db
                    .note(&change, id)
                    .cloned()
                    .or_else(|| closed.get(id).cloned())
            })
            .collect();
        let with = all
            .iter()
            .filter(|n| {
                busy.get(&(n.change.clone(), n.id.clone()))
                    .is_some_and(|(_, run)| self.db.git_worktree_locked_cache_of(run).is_none())
            })
            .count();
        let to_read = all
            .iter()
            .filter(|n| self.shows(Show::ToRead, n, &busy, false))
            .count();
        let to_review = all
            .iter()
            .filter(|n| self.shows(Show::ToReview, n, &busy, false))
            .count();
        let total = self.subject_notes().len();
        // Listing nothing, it says what the filter is, and that it lists
        // nothing: the line under it says why.
        let mut header = match self.show {
            _ if all.is_empty() => format!(" {} · nothing listed", self.show.name()),
            Show::All => format!(" {} comment{}", all.len(), plural(all.len())),
            Show::Closed => format!(" {} closed comment{}", all.len(), plural(all.len())),
            _ => format!(" {} · {} of {total}", self.show.name(), all.len()),
        };
        if with > 0 {
            header += &format!(" · {with} with the agent");
        }
        if to_review > 0 {
            header += &format!(" · {to_review} to review");
        }
        if to_read > 0 {
            header += &format!(" · {to_read} to read");
        }
        let mut st = color::header();
        if self.focus == Focus::Notes && self.notes_head && !self.on_banner {
            st = on_cursor(st);
        }
        put(buf, area, 0, 0, w, &fit(&header, w), st);
        self.spot(area, (0, 0, w), Spot::NotesHead);
        // Nothing listed: why, under the header, as the pane is wide.
        if all.is_empty() {
            for (k, l) in wrap(&self.nothing_listed(), w.saturating_sub(2))
                .iter()
                .take(h.saturating_sub(1))
                .enumerate()
            {
                put(buf, area, 1, 1 + k, w.saturating_sub(1), l, color::dim());
            }
            return None;
        }
        // The one the middle's cursor is in, when the cursor is there.
        let lit = match self.focus {
            _ if self.on_banner => None,
            Focus::Notes if !self.notes_head => Some(self.note_sel),
            Focus::Notes => None,
            _ => self.note_at_cursor(),
        };
        let editing = self
            .writing()
            .filter(|e| e.pane == Focus::Notes)
            .map(|e| e.target.clone());
        // A comment's lines: compact, its mark, who and where; expanded, the
        // first line of what was said last too.
        let per = if self.comments == Pane::Compact { 1 } else { 2 };
        let edit_h = self.editor_height(area, Focus::Notes);
        let fits = ((h.saturating_sub(1 + edit_h)) / per).max(1);
        let on = lit.unwrap_or(0);
        // The first shown: the one shown first when last drawn, of the same
        // change's comments, moved only to keep the one lit in sight, as the
        // patches pane's first is (`list_scrolled`); never past the end.
        // Scrolled by the wheel: as many comments further as the lines it
        // turned take, one at least; and since, until a key, where the
        // wheel left it, the one lit in sight or not.
        let mut first = self
            .notes_top
            .as_ref()
            .filter(|(c, _)| *c == change)
            .map_or(0, |(_, k)| *k);
        if let Some(n) = self.turned(Wheeled::Notes) {
            let comments = n.unsigned_abs().div_ceil(per) as isize;
            first = moved(first, comments * n.signum(), all.len().saturating_sub(fits));
        }
        if !self.free(Wheeled::Notes) {
            if on < first {
                first = on;
            } else if on >= first + fits {
                first = on + 1 - fits;
            }
        }
        let first = first.min(all.len().saturating_sub(fits));
        self.notes_top = Some((change, first));
        // More comments than it has room for: its scroll bar beside them,
        // under its header, in its last column, which they then leave to it.
        let tw = self.pane_bar(
            Wheeled::Notes,
            area,
            buf.area,
            (1, h.saturating_sub(1)),
            Shown {
                top: first,
                rows: fits,
                all: all.len(),
            },
        );
        let held = self.held_replies();
        let mut cursor = None;
        let mut y = 1;
        for (i, n) in all.iter().enumerate().skip(first) {
            if y + per > h {
                break;
            }
            let (said, last) = self.note_said(n, &busy, &held);
            let mut head = by_style(Some(&by_of(n)));
            let mut tail = color::dim();
            if lit == Some(i) {
                (head, tail) = if self.focus == Focus::Notes {
                    (on_cursor(head), on_cursor(tail))
                } else {
                    // Its author's colour, on what the cursor's pane is not.
                    (head.patch(color::picked()), color::picked())
                };
            }
            put(buf, area, 0, y, tw, &fit(&said, tw), head);
            if per == 2 {
                put(buf, area, 0, y + 1, tw, &fit(&last, tw), tail);
            }
            spot_in(&self.spots, area, (0, y, w, per), Spot::Note(i));
            y += per;
            if matches!(&editing, Some(Target::Reply { change, id } | Target::Edit { change, id } | Target::Turn { change, id, .. } | Target::Rewind { change, id, .. }) if *change == n.change && *id == n.id)
            {
                cursor = self.draw_editor(buf, area, y, Focus::Notes);
                y += edit_h;
            }
        }
        cursor
    }

    /// The first line a list screen's list of `n` shows at `area`, as many
    /// of them as it is high: the one it showed, moved only to keep the
    /// pick in sight. Scrolled by the wheel, moved by the lines it turned, as
    /// far as its last line on the bottom one; and since, until a key, where
    /// the wheel left it, the pick in sight or not. And the width its lines
    /// have, its scroll bar's column left out while that is its last
    /// (`pane_bar`), the list on the screen `screen`.
    fn list_top(&mut self, area: Rect, screen: Rect, n: usize) -> (usize, usize) {
        let h = area.height as usize;
        self.scrolls_in(area, Wheeled::Picks);
        if let Some(lines) = self.turned(Wheeled::Picks) {
            self.pick_top = moved(self.pick_top, lines, n.saturating_sub(h));
        }
        if !self.free(Wheeled::Picks) {
            if self.pick < self.pick_top {
                self.pick_top = self.pick;
            } else if self.pick >= self.pick_top + h {
                self.pick_top = self.pick + 1 - h;
            }
        }
        let w = self.pane_bar(
            Wheeled::Picks,
            area,
            screen,
            (0, h),
            Shown {
                top: self.pick_top,
                rows: h,
                all: n,
            },
        );
        (self.pick_top, w)
    }

    fn draw_tree(&mut self, buf: &mut Buffer, area: Rect) {
        let (w, h) = (area.width as usize, area.height as usize);
        let lines = tree::graph(&self.db, &self.stack);
        let (top, tw) = self.list_top(area, buf.area, lines.len());
        for (y, (i, l)) in lines.iter().enumerate().skip(top).take(h).enumerate() {
            let s = self.db.node(l.rev).unwrap();
            let text = format!(" {}@{} {}", l.lanes, l.rev, s.op);
            let st = if i == self.pick {
                on_cursor(Style::new())
            } else {
                Style::new()
            };
            put(buf, area, 0, y, tw, &fit(&text, tw), st);
            self.spot(area, (0, y, w), Spot::Pick(i));
        }
    }

    fn draw_stacks(&mut self, buf: &mut Buffer, area: Rect) {
        let (w, h) = (area.width as usize, area.height as usize);
        let stacks: Vec<(String, usize)> = self
            .db
            .stacks()
            .iter()
            .map(|s| (s.name.clone(), s.patches.len()))
            .collect();
        let (top, tw) = self.list_top(area, buf.area, stacks.len());
        for (y, (i, (name, n))) in stacks.iter().enumerate().skip(top).take(h).enumerate() {
            let text = format!(" {name} ({n} patches)");
            let st = if i == self.pick {
                on_cursor(Style::new())
            } else {
                Style::new()
            };
            put(buf, area, 0, y, tw, &fit(&text, tw), st);
            self.spot(area, (0, y, w), Spot::Pick(i));
        }
    }

    /// The stack the tree or the stack list is on: what it holds, how it
    /// came to be, and what its edit changed.
    fn draw_node(&self, buf: &mut Buffer, area: Rect) {
        let (w, h) = (area.width as usize, area.height as usize);
        let node = match self.screen {
            Screen::Tree => tree::graph(&self.db, &self.stack)
                .get(self.pick)
                .map(|l| l.rev),
            _ => self
                .db
                .stacks()
                .get(self.pick)
                .and_then(|s| self.db.head(&s.name))
                .map(|(r, _)| r),
        };
        let Some(rev) = node else { return };
        let Ok(s) = self.db.node(rev) else { return };
        let mut lines: Vec<(String, Style)> = vec![
            (format!(" @{rev} {} · {}", s.name, s.op), color::file()),
            (
                format!(
                    " {}{}",
                    local_time(s.time),
                    s.parent
                        .map_or(String::new(), |p| format!(" · edited from @{p}"))
                ),
                color::dim(),
            ),
            (String::new(), Style::new()),
        ];
        for (i, id) in s.patches.iter().enumerate() {
            lines.push((
                format!(" {:>2} {}", i + 1, self.db.patch(id).title()),
                Style::new(),
            ));
        }
        if self.screen == Screen::Tree {
            lines.push((String::new(), Style::new()));
            lines.push((
                self.say_keys(" what this edit changed (space: in full)".into()),
                color::meta(),
            ));
            let changed: Vec<Diffed> = crate::history::what_changed(&self.db, rev)
                .into_iter()
                .filter(|d| d.is_change() && !matches!(d, Diffed::Code(_)))
                .collect();
            lines.extend(diff_lines(&changed));
        }
        for (y, (l, st)) in lines.iter().take(h).enumerate() {
            put(buf, area, 0, y, w, &fit(l, w), *st);
        }
    }

    fn draw_versions(&mut self, buf: &mut Buffer, area: Rect) {
        let (w, h) = (area.width as usize, area.height as usize);
        let list = self.versions_list();
        let (top, tw) = self.list_top(area, buf.area, list.len());
        let current = self
            .current()
            .map(|s| s.patches.clone())
            .unwrap_or_default();
        for (y, (i, (p, first))) in list.iter().enumerate().skip(top).take(h).enumerate() {
            // The one in the stack, marked; each with the edit that made it.
            let here = if current.contains(&p.id) { "●" } else { " " };
            let made = first
                .as_ref()
                .map_or("never in the stack".to_string(), |(r, s)| {
                    format!("@{r} {}", s.op)
                });
            let text = format!(" v{}{here} {made}", i + 1);
            let st = if i == self.pick {
                on_cursor(Style::new())
            } else {
                Style::new()
            };
            put(buf, area, 0, y, tw, &fit(&text, tw), st);
            self.spot(area, (0, y, w), Spot::Pick(i));
        }
    }

    /// The version picked: what changed from the version before, in the
    /// view the pane draws interdiffs in, the two versions named as the
    /// list names them, the interdiff or the change; or the whole of it.
    fn draw_version(&self, buf: &mut Buffer, area: Rect) {
        let (w, h) = (area.width as usize, area.height as usize);
        self.inter_w.set(w);
        let list = self.versions_list();
        let Some((p, first)) = list.get(self.pick) else {
            return;
        };
        let before = self
            .pick
            .checked_sub(1)
            .and_then(|i| list.get(i))
            .filter(|_| !self.whole);
        let lines = match before {
            Some((before, _)) => ops::interdiff_lines(before, p),
            None => ops::render(p).lines().map(ops::InterLine::from).collect(),
        };
        let say = if self.whole || self.pick == 0 {
            "the version whole"
        } else {
            "what changed from the version before"
        };
        let made = first
            .as_ref()
            .map_or("never in the stack".to_string(), |(r, s)| {
                format!("@{r} {} · {}", local_time(s.time), s.op)
            });
        let here = if self.current().is_some_and(|s| s.patches.contains(&p.id)) {
            ", in the stack"
        } else {
            ""
        };
        put(
            buf,
            area,
            0,
            0,
            w,
            &fit(&format!(" v{}{here} · {say} · {made}", self.pick + 1), w),
            color::file(),
        );
        let refs: Vec<&ops::InterLine> = lines.iter().collect();
        let drawn: Vec<Parts> = match before {
            // What changed, in the view the pane draws interdiffs in, the two
            // versions named as the list names them: the interdiff, or the
            // change, each version on the stack that first held it.
            Some((before, _)) => {
                let (old, new) = (format!("v{}", self.pick), format!("v{}", self.pick + 1));
                let two = interdiffs::Two {
                    old: &old,
                    new: &new,
                    one_base: ops::one_base(&lines, &before.diff, &p.diff),
                };
                let v = self.inter_in(w);
                let change = v
                    .change()
                    .then(|| self.versions_change(before, p, &refs, [&old, &new]));
                interdiffs::view_stops(
                    &refs,
                    v,
                    &two,
                    change.as_ref(),
                    (self.change_whole, self.only_changed()),
                    w,
                    0,
                )
                .into_iter()
                .flat_map(|s| s.lines)
                .collect()
            }
            None => inter_parts(&refs),
        };
        for (y, parts) in drawn.iter().take(h.saturating_sub(1)).enumerate() {
            put_parts(buf, area, 0, y + 1, w, parts);
        }
    }

    fn draw_history(&mut self, buf: &mut Buffer, area: Rect) -> Option<(u16, u16)> {
        let (w, h) = (area.width as usize, area.height as usize);
        let events = self.history();
        // On the record it was on, wherever it now is.
        if let Some(p) = self
            .hist_rev
            .and_then(|r| events.iter().position(|e| e.rev == r))
        {
            self.pick = p;
        }
        self.pick = self.pick.min(events.len().saturating_sub(1));
        self.hist_rev = events.get(self.pick).map(|e| e.rev);
        put(
            buf,
            area,
            0,
            0,
            w,
            &fit(&format!(" the history of {}, newest first", self.stack), w),
            color::file(),
        );
        let busy = self.busy();
        // Each record, then the comments on it, each its last word and where
        // it stands.
        let mut lines: Vec<(Option<usize>, String, Style)> = Vec::new();
        for (i, e) in events.iter().enumerate() {
            lines.push((
                Some(i),
                format!(" {}{} {}", e.lanes, local_time(e.time), e.text),
                Style::new(),
            ));
            for n in self.about(e.rev) {
                let last = thread_turns(&n.text)
                    .last()
                    .map(|t| {
                        let who = match t.role {
                            Role::You => "you".to_string(),
                            Role::Agent => crate::thread::agent_at(&t.agent_asked()),
                            Role::Reviewer => "reviewer".to_string(),
                        };
                        format!("{who}: {}", crate::markdown::first_line(&t.body))
                    })
                    .unwrap_or_default();
                let state = self.tag(&n, &busy);
                let state = if state.is_empty() {
                    String::new()
                } else {
                    format!(" · {state}")
                };
                lines.push((
                    None,
                    format!(" {}   └ {last}{state}", e.under),
                    by_style(Some(&by_of(&n))),
                ));
            }
        }
        let editing = self
            .writing()
            .is_some_and(|e| matches!(e.target, Target::About(_)));
        let edit_h = if editing {
            self.editor_height(area, Focus::Diff)
        } else {
            0
        };
        // The picked record in sight, with what is written under it. Scrolled
        // by the wheel, moved by the lines it turned, as far as the last line
        // on the bottom one; and since, until a key, where the wheel left
        // it, the record picked in sight or not.
        self.scrolls_in(area, Wheeled::Picks);
        let h = h.saturating_sub(1);
        let at = lines
            .iter()
            .position(|l| l.0 == Some(self.pick))
            .unwrap_or(0);
        let below = lines[at + 1..].iter().take_while(|l| l.0.is_none()).count();
        if let Some(n) = self.turned(Wheeled::Picks) {
            self.pick_top = moved(self.pick_top, n, lines.len().saturating_sub(h));
        }
        if editing || !self.free(Wheeled::Picks) {
            if at < self.pick_top {
                self.pick_top = at;
            } else if at + below + edit_h + 1 > self.pick_top + h {
                self.pick_top = (at + below + edit_h + 1).saturating_sub(h);
            }
        }
        // Longer than the pane, its scroll bar beside the lines under its
        // title: in the line on its right, else in its last column.
        let tw = self.pane_bar(
            Wheeled::Picks,
            area,
            buf.area,
            (1, h),
            Shown {
                top: self.pick_top,
                rows: h,
                all: lines.len(),
            },
        );
        let mut cursor = None;
        let mut y = 1;
        let mut owner = 0;
        for (k, (i, text, st)) in lines.iter().enumerate() {
            owner = i.unwrap_or(owner);
            if k < self.pick_top {
                continue;
            }
            if y > h {
                break;
            }
            let st = if *i == Some(self.pick) {
                on_cursor(*st)
            } else {
                *st
            };
            put(buf, area, 0, y, tw, &fit(text, tw), st);
            self.spot(area, (0, y, w), Spot::Pick(owner));
            y += 1;
            if editing && k == at + below {
                cursor = self.draw_editor(buf, area, y, Focus::Diff);
                y += edit_h;
            }
        }
        cursor
    }

    /// The stack diff of the record picked: from the stack before it to the
    /// one after, each patch marked, what changed in each new version under
    /// it. Only to look at.
    fn draw_history_diff(&mut self, buf: &mut Buffer, area: Rect) {
        let (w, h) = (area.width as usize, area.height as usize);
        let Some(e) = self.hist_entry() else {
            put(
                buf,
                area,
                1,
                0,
                w,
                "nothing changed the stack yet",
                color::dim(),
            );
            return;
        };
        self.scrolls_in(area, Wheeled::HistDiff);
        self.inter_w.set(w);
        let want = (
            e.from,
            e.to,
            w,
            self.inter_in(w),
            self.change_whole,
            self.inter_lines,
            self.changes.ended(),
        );
        if self.hist_built != Some(want) {
            // The same record drawn otherwise (in another view, at another
            // width, a change read meanwhile): the cursor kept on its line.
            if self.hist_keep.is_none()
                && self
                    .hist_built
                    .is_some_and(|b| (b.0, b.1) == (e.from, e.to))
                && let Some(at) =
                    interdiffs::locate(&self.hist_of, self.hist_cursor, self.hist_line)
            {
                self.hist_keep = Some((at, self.hist_cursor.saturating_sub(self.hist_top)));
            }
            // Made, or deleted, its header says.
            let mut diff = crate::history::stack_diff(&self.db, e.from, e.to, true);
            diff.retain(|d| !matches!(d, Diffed::Made | Diffed::Deleted));
            // Each line folded to the pane, with the lines of the diff each
            // row shows; side by side, each interdiff under a heading of the
            // stacks before and after; in a view of the change, each patch's
            // change, its versions on those stacks.
            let say = |rev: Option<usize>| rev.map_or(String::new(), |r| format!("@{r}"));
            let (before, after) = (say(e.from), say(e.to));
            let node = |rev: Option<usize>| rev.and_then(|r| self.db.node(r).ok());
            let changes =
                self.stack_changes(&diff, (node(e.from), node(e.to)), [&before, &after], want.3);
            let (mut rows, mut of) = (Vec::new(), Vec::new());
            for stop in interdiffs::stack_stops(
                &diff,
                want.3,
                (&before, &after),
                w.saturating_sub(1),
                &changes,
                (self.change_whole, self.only_changed()),
            ) {
                let seen = interdiffs::Seen::from(&stop);
                for parts in stop
                    .lines
                    .iter()
                    .flat_map(|parts| fold_parts(parts, w.saturating_sub(1), 6))
                {
                    rows.push(parts);
                    of.push(seen.clone());
                }
            }
            (
                self.hist_rows,
                self.hist_of,
                self.hist_diff,
                self.hist_built,
            ) = (rows, of, diff, Some(want));
            // Drawn otherwise: the cursor on the line it was on, on its line
            // of the pane.
            self.hist_line = None;
            if let Some((at, below)) = self.hist_keep.take() {
                self.hist_cursor = interdiffs::find(&self.hist_of, at);
                self.hist_top = self.hist_cursor.saturating_sub(below);
                self.hist_line = Some((self.hist_cursor, at));
            }
            self.hist_cursor = self.hist_cursor.min(self.hist_rows.len().saturating_sub(1));
        }
        let focus = self.hist_focus == HistFocus::Diff;
        let mut head = color::header();
        if focus {
            head = head.add_modifier(Modifier::UNDERLINED);
        }
        put(buf, area, 0, 0, w, &fit(&format!(" {}", e.span()), w), head);
        put(
            buf,
            area,
            0,
            1,
            w,
            &fit(&format!(" {} · {}", e.op, local_time(e.time)), w),
            color::dim(),
        );
        // The cursor in sight; scrolled by the wheel, moved by the lines it
        // turned, as far as the last line on the bottom one, and since,
        // until a key, where the wheel left it.
        let rows = h.saturating_sub(2);
        if let Some(n) = self.turned(Wheeled::HistDiff) {
            self.hist_top = moved(self.hist_top, n, self.hist_rows.len().saturating_sub(rows));
        }
        if !self.free(Wheeled::HistDiff) {
            if self.hist_cursor < self.hist_top {
                self.hist_top = self.hist_cursor;
            } else if self.hist_cursor >= self.hist_top + rows {
                self.hist_top = self.hist_cursor + 1 - rows;
            }
        }
        // Longer than the pane, its scroll bar beside the lines under the two
        // that say what the record is: in its last column, which its lines,
        // folded a column short of the pane, leave blank.
        self.pane_bar(
            Wheeled::HistDiff,
            area,
            buf.area,
            (2, rows),
            Shown {
                top: self.hist_top,
                rows,
                all: self.hist_rows.len(),
            },
        );
        for y in 0..rows {
            let i = self.hist_top + y;
            let Some(parts) = self.hist_rows.get(i) else {
                break;
            };
            match focus && i == self.hist_cursor {
                true => put_parts(buf, area, 0, y + 2, w, &on_cursor_parts(parts)),
                false => put_parts(buf, area, 0, y + 2, w, parts),
            }
            spot_in(&self.spots, area, (0, y + 2, w, 1), Spot::HistRow(i));
        }
    }

    /// The text screen: its title, then its lines from the top one shown.
    /// Of interdiffs, drawn again first in the view a pane as wide as the
    /// screen draws them, when it was drawn otherwise (`text_again`).
    fn draw_text(&mut self, buf: &mut Buffer, area: Rect) {
        let (w, h) = (area.width as usize, area.height as usize);
        if self.text.as_ref().is_some_and(|t| t.inter.is_some()) {
            self.inter_w.set(w);
            self.text_again(w);
        }
        // Scrolled by the wheel: by the lines it turned, as far as the
        // arrows go, until its last line is the first shown.
        self.scrolls_in(area, Wheeled::Text);
        let turned = self.turned(Wheeled::Text);
        if let (Some(n), Some(t)) = (turned, &mut self.text) {
            t.scroll = moved(t.scroll, n, t.lines.len().saturating_sub(1));
        }
        let Some(t) = &self.text else { return };
        put(
            buf,
            area,
            0,
            0,
            w,
            &fit(&format!(" {}", t.title), w),
            color::file(),
        );
        // Longer than the screen, or scrolled past its first line, its
        // scroll bar beside the lines under the title, in the screen's last
        // column, which they then leave to it.
        let rows = h.saturating_sub(1);
        let tw = self.pane_bar(
            Wheeled::Text,
            area,
            buf.area,
            (1, rows),
            Shown {
                top: t.scroll,
                rows,
                all: t.lines.len(),
            },
        );
        for (y, parts) in t.lines.iter().skip(t.scroll).take(rows).enumerate() {
            put_parts(buf, area, 0, y + 1, tw, parts);
        }
    }

    fn draw_runs(&mut self, buf: &mut Buffer, area: Rect) {
        let (w, h) = (area.width as usize, area.height as usize);
        let lines: Vec<(String, Style)> = self
            .runs_newest()
            .iter()
            .map(|r| {
                let state = if ask::running(r) {
                    "running".to_string()
                } else {
                    format!("{:?}", r.state).to_lowercase()
                };
                let req = if r.request.is_empty() {
                    String::new()
                } else {
                    format!(" \"{}\"", r.request)
                };
                let st = match r.state {
                    RunState::Failed => color::del(),
                    RunState::Done => Style::new(),
                    RunState::Started => color::note(),
                };
                (
                    format!(
                        " {} {:<7} {} {}{req} · {}",
                        local_time(r.time),
                        state,
                        ask::what_said(r),
                        r.stack,
                        r.summary
                    ),
                    st,
                )
            })
            .collect();
        if lines.is_empty() {
            put(buf, area, 1, 0, w, "no runs yet", color::dim());
        }
        let (top, tw) = self.list_top(area, buf.area, lines.len());
        for (y, (i, (text, st))) in lines.iter().enumerate().skip(top).take(h).enumerate() {
            let st = if i == self.pick { on_cursor(*st) } else { *st };
            put(buf, area, 0, y, tw, &fit(text, tw), st);
            self.spot(area, (0, y, w), Spot::Pick(i));
        }
    }

    fn draw_transcript(&mut self, buf: &mut Buffer, area: Rect) {
        let h = area.height as usize;
        let Some(id) = &self.transcript else { return };
        let mut lines = ask::tail(&self.db, id, usize::MAX);
        if let Some(r) = self.db.run(id) {
            if !r.output.is_empty() {
                lines.push(String::new());
                lines.extend(r.output.lines().map(String::from));
            }
            if !r.summary.is_empty() {
                lines.push(String::new());
                lines.push(format!("→ {}", r.summary));
            }
        }
        // Scrolled by the wheel: how far up from its end, by the lines it
        // turned, as far as its first line on the top one, as the arrows go.
        self.scrolls_in(area, Wheeled::Transcript);
        if let Some(n) = self.turned(Wheeled::Transcript) {
            self.scroll = moved(self.scroll, -n, lines.len().saturating_sub(h));
            self.keep_transcript();
        }
        self.scroll = self.scroll.min(lines.len().saturating_sub(h));
        let end = lines.len() - self.scroll;
        let start = end.saturating_sub(h);
        // Longer than the screen, its scroll bar in the screen's last column,
        // which its lines then leave to it.
        let tw = self.pane_bar(
            Wheeled::Transcript,
            area,
            buf.area,
            (0, h),
            Shown {
                top: start,
                rows: h,
                all: lines.len(),
            },
        );
        for (y, l) in lines[start..end].iter().enumerate() {
            put(buf, area, 1, y, tw.saturating_sub(1), l, Style::new());
        }
    }
}

/// The comments claude is working on, and the way it was asked and the run.
pub type Busy = HashMap<(String, String), (Way, String)>;

/// What a reply written in $EDITOR opens on, and its line the cursor is
/// put on, from 1: the conversation `text` it answers, each turn under who
/// said it, the references it attaches left out; the empty line after it,
/// where you write; then `refs`, the lines of the comment's references, to
/// name in what you write, and the rules. Every line stacked writes there
/// but the empty ones starts with `#`, and is dropped as any such line is.
fn reply_file(text: &str, refs: &[String]) -> (String, usize) {
    let above = said_turns(&thread_turns(text));
    let mut below = refs_said(refs);
    below.push("# Write your reply above these lines, under the conversation. Lines".into());
    below.push("# starting with # are dropped; with nothing written, nothing is saved.".into());
    (
        format!("{}\n\n\n{}\n", above.join("\n"), below.join("\n")),
        above.len() + 1,
    )
}

/// What turn `at` of all the turns of `text`, written again in $EDITOR,
/// opens on, as a reply does: the turns before it, then what it says (the
/// references it attaches left out, as it keeps them), the cursor on its
/// first line, under who said it when that is not you; then the turns
/// after it, `refs`, the lines of the comment's references, and the rules.
/// And the lines stacked wrote there, every one starting with `#`: only
/// they are dropped once it is saved, any other line yours, `#` or not.
/// And the line of the cursor, from 1. None if there is no such turn.
fn rewrite_file(text: &str, at: usize, refs: &[String]) -> Option<(String, Vec<String>, usize)> {
    let turns = all_turns(text);
    let t = turns.get(at).filter(|t| !t.deleted)?;
    let mut above = said_turns(turns[..at].iter().filter(|t| !t.deleted));
    if t.role != Role::You {
        above.push(format!("# {}:", who_said(t)));
    }
    let mut below = Vec::new();
    let after: Vec<&Turn> = turns[at + 1..].iter().filter(|t| !t.deleted).collect();
    if !after.is_empty() {
        below.push("# The conversation goes on after it:".to_string());
        below.extend(said_turns(after));
        below.push("#".into());
    }
    below.extend(refs_said(refs));
    below.push(format!(
        "# Write {} again above these lines. The lines stacked wrote here,",
        t.name(at)
    ));
    below.push("# starting with #, are dropped; any other line is yours, # or not. If you".into());
    below.push("# write nothing, or quit without saving, it stays as it was.".into());
    let line = above.len() + 1;
    let mut lines = above.clone();
    lines.push(crate::refs::split(&t.body).0);
    lines.push(String::new());
    lines.extend(below.iter().cloned());
    let mut wrote = above;
    wrote.extend(below);
    Some((lines.join("\n") + "\n", wrote, line))
}

/// The lines $EDITOR shows of `turns` of a conversation, each starting with
/// `#`: each turn under who said it, the references it attaches left out.
fn said_turns<'a>(turns: impl IntoIterator<Item = &'a Turn>) -> Vec<String> {
    let mut out = Vec::new();
    for t in turns {
        out.push(format!("# {}:", who_said(t)));
        let (body, _) = crate::refs::split(&t.body);
        out.extend(body.lines().map(|l| {
            if l.trim().is_empty() {
                "#".to_string()
            } else {
                format!("#   {l}")
            }
        }));
    }
    out
}

/// Who said turn `t`, as $EDITOR's lines say it: `you`, `agent`, `ann`;
/// the agent's, its run asked at an effort, `agent(max)`.
fn who_said(t: &Turn) -> String {
    match t.role {
        Role::You => "you".into(),
        Role::Agent => crate::thread::agent_at(&t.agent_asked()),
        Role::Reviewer => t
            .tag
            .as_deref()
            .filter(|w| !w.is_empty())
            .unwrap_or("reviewer")
            .into(),
    }
}

/// The lines $EDITOR shows of a comment's references, `refs`, under what
/// you write: none, without any.
fn refs_said(refs: &[String]) -> Vec<String> {
    if refs.is_empty() {
        return vec![];
    }
    let mut out =
        vec!["# The comment's references, to name as @r1, @r{1,2}, @r{2-4} or @r*:".to_string()];
    out.extend(refs.iter().map(|r| format!("#   {r}")));
    out.push("#".into());
    out
}

/// Every line a rewind from turn `from` writes in its editor, all of them
/// dropped once saved: its rules, then what goes.
fn rewind_written(text: &str, from: usize) -> Vec<String> {
    let mut out: Vec<String> = REWIND_SAYS.iter().map(|l| l.to_string()).collect();
    out.extend(rewound_lines(text, from));
    out
}

/// The comments whose reply waits for review: (change, id) to the run, and
/// the reply's place in what it holds.
pub type Held = HashMap<(String, String), (String, usize)>;

/// Whether the filter `show` lets `n` be shown: `gone` when its line is
/// not in its patch's version in the stack.
pub fn shows(show: Show, n: &Note, busy: &Busy, held: &Held, gone: bool) -> bool {
    let with = busy.contains_key(&(n.change.clone(), n.id.clone()));
    let waits = held.contains_key(&(n.change.clone(), n.id.clone()));
    let last = last_role(&n.text);
    let to_read = last == Some(Role::Agent) && !with && n.moved.is_none() && n.queued.is_none();
    match show {
        Show::All => true,
        Show::Nothing => false,
        Show::ToSend => !with && !waits && ask::sendable(n),
        Show::ToReview => waits,
        Show::ToRead => to_read,
        // A try push's reply is read-only, as an answer is.
        Show::ToReadAnswer => {
            to_read && matches!(last_reply_way(&n.text).as_deref(), Some("answer" | "try"))
        }
        Show::ToReadChange => to_read && last_reply_way(&n.text).as_deref() == Some("change"),
        Show::InProgress => with || n.queued.is_some(),
        // Deprecated, kept only to read what older stacked wrote: a comment
        // it moved to the stack's comments, which nothing does any more.
        Show::Failed => n.failed.is_some() || n.moved.is_some(),
        Show::Gone => gone,
        // The comments there are are open: the closed ones are shown apart.
        Show::Closed => false,
    }
}

/// Where a comment moved to stack `name` came from, said.
pub fn where_was(db: &Db, name: &str, m: &crate::db::Moved) -> String {
    let at = db
        .stack(name)
        .ok()
        .and_then(|s| {
            s.patches
                .iter()
                .position(|id| db.patch(id).change == m.change)
        })
        .map_or("a patch".to_string(), |i| format!("patch {}", i + 1));
    format!("{at} · {}", m.where_said())
}

/// Where comment `n` of stack `name` is, in a line: on the history, the
/// stack, a patch as a whole, or a line of a file of it.
pub fn where_on(db: &Db, name: &str, n: &Note) -> String {
    if n.about.is_some() {
        return format!("the history, {}", n.preview);
    }
    if let Some(said) = n.commit_said(None) {
        return said;
    }
    if n.on_stack() {
        return "the stack".into();
    }
    let at = db
        .stack(name)
        .ok()
        .and_then(|s| {
            s.patches
                .iter()
                .position(|id| db.patch(id).change == n.change)
        })
        .map_or("a patch no longer in the stack".to_string(), |i| {
            format!("patch {}", i + 1)
        });
    let p = db.latest_version(&n.change);
    if n.file == MSG_PATH && p.is_some_and(|p| title_key(p) == n.line) {
        format!("{at}, as a whole")
    } else {
        format!("{at} · {}", n.where_said())
    }
}

/// The open comments on each patch a work under review adds, by its
/// change, for that work's run and the database's count of changes.
type OnAdded = (
    (String, usize),
    std::rc::Rc<std::collections::BTreeMap<String, usize>>,
);

/// What a comment's first line says of where it stands: with claude,
/// ready, failed, replied, moved, and what its answer opened. With the
/// agent, or replied to, it says the effort and the model the agent's run
/// was asked with after how it was asked: `with the agent (answer only, at
/// max with claude-opus-5-5)`.
pub fn note_state(db: &Db, name: &str, n: &Note, busy: &Busy) -> String {
    let mut parts = Vec::new();
    // Its workspace kept for you: where, first; then where its work stands.
    let kept = busy
        .get(&(n.change.clone(), n.id.clone()))
        .and_then(|(_, run)| db.git_worktree_locked_cache_of(run));
    if let Some(w) = kept {
        parts.push(format!("its workspace is kept for you in {w}"));
        if let Some((run, k)) = crate::held::reply_waiting(db, &n.change, &n.id) {
            let said = db
                .run(&run)
                .and_then(|r| r.held.as_ref())
                .and_then(|h| h.replies.get(k))
                .map_or("the agent's reply".into(), |rp| rp.said());
            parts.push(format!("{said} waits for your review"));
        } else if last_role(&n.text) == Some(Role::Agent) && n.moved.is_none() {
            parts.push(crate::history::replied_said(&n.text));
        }
    } else if let Some((way, run)) = busy.get(&(n.change.clone(), n.id.clone())) {
        // A patch's comment, asked of the whole stack.
        let whole = way.changes() && !n.on_stack() && ask::run_scope(db, run) == Some(Scope::Stack);
        let how = if whole { crate::db::WHOLE } else { way.said() };
        let at = match db
            .run(run)
            .map_or(String::new(), |r| crate::thread::asked_at(&ask::at_of(r)))
        {
            at if at.is_empty() => at,
            at => format!(",{at}"),
        };
        parts.push(push_state(db, run).unwrap_or_else(|| format!("with the agent ({how}{at})")));
    } else if let Some(q) = n.queued.as_ref().filter(|q| q.batched()) {
        parts.push(format!("batched ({})", q.said()));
    } else if let Some(q) = &n.queued {
        let on = ask::waits_on(db, name, q.way).unwrap_or_else(|| "next".into());
        parts.push(format!("ready ({}), {on}", q.said()));
    } else if let Some((run, k)) = crate::held::reply_waiting(db, &n.change, &n.id) {
        let said = db
            .run(&run)
            .and_then(|r| r.held.as_ref())
            .and_then(|h| h.replies.get(k))
            .map_or("the agent's reply".into(), |rp| rp.said());
        parts.push(format!("{said} waits for your review"));
    } else if let Some(f) = &n.failed {
        parts.push(format!(
            "ask failed: {}",
            f.split_whitespace().collect::<Vec<_>>().join(" ")
        ));
    } else if last_role(&n.text) == Some(Role::Agent) && n.moved.is_none() {
        parts.push(crate::history::replied_said(&n.text));
    }
    if let Some(m) = &n.moved {
        parts.push(format!("moved from {}", where_was(db, name, m)));
    }
    let opened = db.opened_from(name, &n.change, &n.id);
    if !opened.is_empty() {
        let replied = opened
            .iter()
            .filter(|o| last_role(&o.text) == Some(Role::You))
            .count();
        let mut t = format!("opened {} comment{}", opened.len(), plural(opened.len()));
        if replied > 0 {
            t += &format!(", {replied} with your replies");
        }
        parts.push(t);
    }
    parts.join(" · ")
}

/// Where run `run` is, when it is a try push's, said for its comment: `try
/// push: mach checks the tasks`. None for any other run.
fn push_state(db: &Db, run: &str) -> Option<String> {
    #[cfg(feature = "try-push")]
    return db
        .run(run)
        .and_then(|r| r.push.as_deref())
        .map(crate::try_push::state_said);
    #[cfg(not(feature = "try-push"))]
    {
        let _ = (db, run);
        None
    }
}

/// Where a run's scope is, said: for the transcript's title.
pub fn scope_said(db: &Db, name: &str, s: &Scope) -> String {
    match s {
        Scope::Stack => "the stack".into(),
        Scope::Patch(c) => db
            .stack(name)
            .ok()
            .and_then(|st| st.patches.iter().position(|id| db.patch(id).change == *c))
            .map_or("a patch".into(), |i| format!("patch {}", i + 1)),
    }
}

pub fn run(path: &Path) -> Result<()> {
    let mut app = App::new(path)?;
    // `0` anchors the middle's cursor here alone (`anchored`).
    app.terminal = true;
    // Opened: on StackED's File → Open Recent too.
    crate::state::opened_in_editor(path);
    app.launch();
    let mut terminal = ratatui::init();
    let res = event_loop(&mut terminal, &mut app);
    ratatui::restore();
    app.say_still_running();
    res
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let io = |e: std::io::Error| crate::db::Error(e.to_string());
    let mut launched = Instant::now();
    loop {
        app.refresh();
        // What waits goes, and what an agent left lands, away from the
        // screen.
        if launched.elapsed() > Duration::from_secs(5) {
            app.launch();
            launched = Instant::now();
        }
        terminal
            .draw(|f| {
                if let Some((x, y)) = app.draw(f.buffer_mut()) {
                    f.set_cursor_position((x, y));
                }
            })
            .map_err(io)?;
        if !event::poll(Duration::from_millis(300)).map_err(io)? {
            continue;
        }
        // All the keys that came meanwhile, before the screen is drawn
        // again, as StackED and the browser take them: the wheel, which the
        // terminal sends as ↑ and ↓, is many. Until one asks the loop for
        // something, and for a frame at most, so that a long run of them is
        // seen moving.
        let more =
            || event::poll(Duration::ZERO).and_then(|ready| ready.then(event::read).transpose());
        let first = event::read().map_err(io)?;
        let effect = batch(
            app,
            std::iter::once(Ok(first)).chain(std::iter::from_fn(|| more().transpose())),
        )
        .map_err(io)?;
        match effect {
            Effect::Quit => {
                app.leave();
                return Ok(());
            }
            Effect::None => {}
            e => {
                ratatui::restore();
                let out = app.effect(e);
                *terminal = ratatui::init();
                terminal.clear().map_err(io)?;
                if let Err(e) = out {
                    app.status = e.0;
                }
            }
        }
    }
}

/// What a stack diff is made of, of either stack (`App::stacks_diff`): its
/// patches, its base and its repository; and whether with the code.
type StacksKey = (
    (Vec<String>, Option<String>),
    (Vec<String>, Option<String>),
    bool,
);

/// How long the terminal's editor takes the keys that came before it draws
/// the screen again.
const FRAME: Duration = Duration::from_millis(16);

/// The terminal's events `events`, its keys done one after another until
/// one asks the loop for something, or a `FRAME` has gone by: what the loop
/// must do then. The events left are read on the next pass, once the screen
/// is drawn.
pub fn batch<E>(
    app: &mut App,
    events: impl IntoIterator<Item = std::result::Result<Event, E>>,
) -> std::result::Result<Effect, E> {
    let start = Instant::now();
    let mut events = events.into_iter();
    loop {
        let Some(e) = events.next() else {
            return Ok(Effect::None);
        };
        if let Event::Key(k) = e? {
            let effect = app.key(k);
            if effect != Effect::None {
                return Ok(effect);
            }
        }
        if start.elapsed() >= FRAME {
            return Ok(Effect::None);
        }
    }
}

#[allow(dead_code)]
fn _short_id(c: &str, i: &str) -> String {
    short_id(c, i)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_arrows_stop_at_either_end_of_a_dropdown_and_the_next_goes_round_both_past_those_grayed()
    {
        use super::{Choice, Choices};
        // Four choices, `a` to `d`, those in `gray` grayed, `pick` picked.
        let of = |gray: &[&str], pick: &str| {
            let list =
                ["a", "b", "c", "d"].map(|n| Choice::new(n, n, n, None).when(!gray.contains(&n)));
            Choices::new("x", "what", list.into(), Some(pick))
        };
        // ← → one at a time, past those grayed, no further than either end:
        // nothing picked anew there.
        let mut c = of(&["b"], "a");
        assert_eq!(c.step(true), Some(("x", "c")));
        assert_eq!(c.step(true), Some(("x", "d")));
        assert_eq!((c.step(true), c.pick()), (None, "d"));
        assert_eq!(c.step(false), Some(("x", "c")));
        assert_eq!(c.step(false), Some(("x", "a")));
        assert_eq!((c.step(false), c.pick()), (None, "a"));
        // Only grayed ones that way: nothing moves.
        let mut c = of(&["a", "d"], "b");
        assert_eq!((c.step(false), c.pick()), (None, "b"));
        assert_eq!(c.step(true), Some(("x", "c")));
        assert_eq!((c.step(true), c.pick()), (None, "c"));
        // The next goes round past the last, past those grayed, as a click
        // on a dropdown drawn as one picks it; with no other to pick, it
        // stays.
        let mut c = of(&["a"], "d");
        assert_eq!(c.after(), 1);
        assert_eq!(c.cycle(), ("x", "b"));
        assert_eq!(c.cycle(), ("x", "c"));
        let mut c = of(&["a", "b", "c"], "d");
        assert_eq!(c.cycle(), ("x", "d"));
    }

    #[test]
    fn a_reply_in_editor_opens_under_the_conversation_its_references_under_it() {
        let text = [
            "Why so loud?".to_string(),
            crate::thread::fenced(
                "agent answer",
                "As @r2 shows.\n\nIt is a shout.\n\n```refs\nr2 a.txt:2 @1\n```",
            ),
            crate::thread::fenced("reviewer ann", "Agreed."),
        ]
        .join("\n");
        let refs = [
            "r1 ↗ patch 1 · a.txt: TWO · \"why so loud?\"".to_string(),
            "r2 ⇢ a.txt:2 · as patch 1 leaves it (the agent's)".to_string(),
        ];
        let (file, at) = super::reply_file(&text, &refs);
        let lines: Vec<&str> = file.lines().collect();
        assert_eq!(
            lines,
            [
                "# you:",
                "#   Why so loud?",
                "# agent:",
                "#   As @r2 shows.",
                "#",
                "#   It is a shout.",
                "# ann:",
                "#   Agreed.",
                "",
                "",
                "# The comment's references, to name as @r1, @r{1,2}, @r{2-4} or @r*:",
                "#   r1 ↗ patch 1 · a.txt: TWO · \"why so loud?\"",
                "#   r2 ⇢ a.txt:2 · as patch 1 leaves it (the agent's)",
                "#",
                "# Write your reply above these lines, under the conversation. Lines",
                "# starting with # are dropped; with nothing written, nothing is saved.",
            ]
        );
        // The cursor on the line after the last reply; what is written there
        // is all that is kept.
        assert_eq!((at, lines[at - 2], lines[at - 1]), (9, "#   Agreed.", ""));
        let mut written = lines.clone();
        written[at - 1] = "So be it.";
        assert_eq!(crate::ops::strip_comments(&written.join("\n")), "So be it.");
        // No references: the rules alone under it.
        let (file, at) = super::reply_file("Why?", &[]);
        assert_eq!(
            (file.as_str(), at),
            (
                "# you:\n#   Why?\n\n\n# Write your reply above these lines, under the conversation. Lines\n# starting with # are dropped; with nothing written, nothing is saved.\n",
                3
            )
        );
    }

    #[test]
    fn a_turn_written_again_in_editor_is_in_its_place_in_the_conversation() {
        let text = [
            "Why so loud?".to_string(),
            crate::thread::fenced(
                "agent answer",
                "As @r2 shows.\n\n```refs\nr2 a.txt:2 @1\n```",
            ),
            "Then @r2 it is.\n# Mine, kept".to_string(),
        ]
        .join("\n");
        let refs = ["r2 ⇢ a.txt:2 · as patch 1 leaves it (the agent's)".to_string()];
        let rules = |name: &str| {
            [
                format!("# Write {name} again above these lines. The lines stacked wrote here,"),
                "# starting with #, are dropped; any other line is yours, # or not. If you".into(),
                "# write nothing, or quit without saving, it stays as it was.".into(),
            ]
        };
        let refs_lines = [
            "# The comment's references, to name as @r1, @r{1,2}, @r{2-4} or @r*:",
            "#   r2 ⇢ a.txt:2 · as patch 1 leaves it (the agent's)",
            "#",
        ];
        // Your last reply: the conversation above it, the cursor on it, a #
        // line of yours kept.
        let (file, wrote, line) = super::rewrite_file(&text, 2, &refs).unwrap();
        let mut want: Vec<String> = [
            "# you:",
            "#   Why so loud?",
            "# agent:",
            "#   As @r2 shows.",
            "Then @r2 it is.",
            "# Mine, kept",
            "",
        ]
        .map(String::from)
        .to_vec();
        want.extend(refs_lines.map(String::from));
        want.extend(rules("your reply"));
        assert_eq!(file.lines().collect::<Vec<_>>(), want);
        assert_eq!(line, 5);
        assert_eq!(
            crate::thread::without_written(&file, &wrote),
            "Then @r2 it is.\n# Mine, kept"
        );
        // The agent's, in the middle: under who said it, its text alone (it
        // keeps the references it attaches, listed under it), the turns
        // after it under it.
        let (file, wrote, line) = super::rewrite_file(&text, 1, &refs).unwrap();
        let mut want: Vec<String> = [
            "# you:",
            "#   Why so loud?",
            "# agent:",
            "As @r2 shows.",
            "",
        ]
        .map(String::from)
        .to_vec();
        want.extend(
            [
                "# The conversation goes on after it:",
                "# you:",
                "#   Then @r2 it is.",
                "#   # Mine, kept",
                "#",
            ]
            .map(String::from),
        );
        want.extend(refs_lines.map(String::from));
        want.extend(rules("the agent's reply"));
        assert_eq!(file.lines().collect::<Vec<_>>(), want);
        assert_eq!(line, 4);
        assert_eq!(
            crate::thread::without_written(&file, &wrote),
            "As @r2 shows."
        );
        // Your comment, first: nothing above it. No such turn: none.
        let (file, _, line) = super::rewrite_file(&text, 0, &[]).unwrap();
        assert!(
            file.starts_with("Why so loud?\n\n# The conversation goes on after it:\n# agent:\n"),
            "{file}"
        );
        assert_eq!(line, 1);
        assert!(super::rewrite_file(&text, 3, &refs).is_none());
    }

    #[test]
    fn a_long_line_of_a_stack_diff_folds_between_words() {
        use ratatui::style::{Color, Modifier, Style};
        let fold = |line: &str, w: usize, indent: usize| -> Vec<String> {
            super::fold_parts(&[(line.to_string(), Style::new())], w, indent)
                .into_iter()
                .map(|parts| parts.into_iter().map(|(text, _)| text).collect())
                .collect()
        };
        let line = " 1 ~ Bug 1 - parse skips blank lines, total does not overflow (reworded)";
        assert_eq!(
            fold(line, 40, 6),
            [
                " 1 ~ Bug 1 - parse skips blank lines,",
                "      total does not overflow (reworded)"
            ]
        );
        // A word longer than the line is cut where the line ends.
        assert_eq!(
            fold("     ++averyveryverylongwordindeedsolong", 20, 6),
            [
                "     ++averyveryvery",
                "      longwordindeed",
                "      solong"
            ]
        );
        assert_eq!(fold("short", 20, 6), ["short"]);
        // Each character keeps its colour, folded; the indent is the first
        // part's.
        let (plain, word) = (
            Style::new().fg(Color::Green),
            Style::new()
                .fg(Color::Green)
                .add_modifier(Modifier::REVERSED),
        );
        let parts = vec![
            ("+ the total is ".to_string(), plain),
            ("price times quantity".to_string(), word),
            (" now".to_string(), plain),
        ];
        assert_eq!(
            super::fold_parts(&parts, 24, 2),
            [
                // Ending in a word: the room after it, the line's.
                vec![
                    ("+ the total is ".to_string(), plain),
                    ("price".to_string(), word),
                    (String::new(), plain)
                ],
                vec![
                    ("  ".to_string(), plain),
                    ("times quantity".to_string(), word),
                    (" now".to_string(), plain)
                ],
            ]
        );
    }

    #[test]
    fn a_note_in_parts_folds_at_spaces_as_its_text_would_each_mark_with_the_word_after_it() {
        use ratatui::style::{Color, Modifier, Style};
        let (dim, green, red) = (
            Style::new().add_modifier(Modifier::DIM),
            Style::new().fg(Color::Green),
            Style::new().fg(Color::Red),
        );
        let parts = vec![
            ("tools: ".to_string(), dim),
            ("✓ 1 allowed for this work".to_string(), green),
            (", ".to_string(), dim),
            ("✗ 2 refused".to_string(), red),
        ];
        let texts = |lines: Vec<super::Parts>| -> Vec<String> {
            lines
                .iter()
                .map(|l| l.iter().map(|(t, _)| t.as_str()).collect())
                .collect()
        };
        // In room enough, as it is, each part in its style.
        assert_eq!(super::wrap_parts(&parts, 60), std::slice::from_ref(&parts));
        // Folded at the spaces `wrap` folds its text at.
        let text: String = parts.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(texts(super::wrap_parts(&parts, 20)), super::wrap(&text, 20));
        assert_eq!(
            texts(super::wrap_parts(&parts, 20)),
            ["tools: ✓ 1 allowed", "for this work, ✗ 2", "refused"]
        );
        // But never between a mark and its count, which `wrap` would leave
        // apart: each character in its part's style still, a space where the
        // line goes on in the style of the space it stands for.
        assert_eq!(
            super::wrap(&text, 35),
            ["tools: ✓ 1 allowed for this work, ✗", "2 refused"]
        );
        assert_eq!(
            super::wrap_parts(&parts, 35),
            [
                vec![
                    ("tools: ".to_string(), dim),
                    ("✓ 1 allowed for this work".to_string(), green),
                    (",".to_string(), dim)
                ],
                vec![("✗ 2 refused".to_string(), red)],
            ]
        );
    }
}
