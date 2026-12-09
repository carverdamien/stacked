//! The dialog every "Ask agent…" item opens, in the place of asking from
//! the menu: a comment's, a question's on the history, the comments listed
//! (`Ask agent about all…`), and the comment being written, from the menu
//! Esc opens. On its first line, what the agent may do, its permission; on
//! the second, the model it works with, by its full id (`Model`); on the
//! third, how hard it works, its effort. Each is unset as it opens, but the
//! model and the effort the settings name for it to open with
//! (`agent.ask_model`, `agent.ask_effort`), set already and changed as any.
//! On a line, ← or → sets its first option, whichever the arrow, so that a
//! stray key never sets the most permissive or the most expensive; then →
//! the next and ← the one before, never round past either end, as the
//! menus' dropdowns go. Enter on a line opens the list of its options under
//! it, over the dialog, its cursor on the one set (the first, unset): ↑↓
//! there go round past either end as in a menu, Home and End to the first
//! and the last; Enter sets the line to the option the cursor is on, Esc
//! leaves the line as it was, and either closes the list alone. While it is
//! open, nothing else in the dialog takes keys. Under the lines, its
//! buttons: Ask Now, Ask Later (in the stack's batch) and Cancel, which Esc
//! is too. Ask Now and Ask Later are grayed until the three lines are set, and
//! Ask Now while the agent cannot be reached (`reach`): its program not
//! found, or the network not reaching the host claude talks to, checked
//! away from the screen as the dialog opens, unless it was a moment ago.
//! The dialog says what keeps each one grayed. Nothing set in it is kept:
//! each dialog opens as the settings say, unset without them.
//!
//! The review's `Send it back to the agent…` opens it too, on the work it
//! sends back, with the same three lines and keys, its buttons Send Now and
//! Cancel. A permission that changes the stack sends the work back, a
//! round of its own asked as the dialog sets it; one that only reads asks a
//! follow-up, the work staying waiting for your review, and what the
//! follow-up brings back comes into that review.

use super::*;
use crate::reach;

/// What an experiment lets the agent do, as the line under the permission
/// says it.
const EXPERIMENT_SAID: &str = "The agent works with the whole stack in its worktree: it may change the code, build it and run anything there to find out what you ask. What it changes waits for your review, every change rejected until you accept it; what it changed only to find out is in a patch of its own on top, its commit message saying it is throwaway.";

/// What the agent may do, as the dialog's first line sets it: its options,
/// in this order, those that apply where it is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Answer,
    ChangePatch,
    ChangeStack,
    /// An experiment, with the whole stack (`Way::Experiment`).
    Experiment,
    Test,
    #[cfg(feature = "try-push")]
    Try,
    /// A bug drafted for the patch, as a comment of yours that says the
    /// word bug asks, built with the `moz-phab` feature (`bug`).
    #[cfg(feature = "moz-phab")]
    Bug,
}

impl Permission {
    /// As the dialog draws it.
    pub fn label(self) -> &'static str {
        match self {
            Permission::Answer => "answer only",
            Permission::ChangePatch => "change patch",
            Permission::ChangeStack => "change stack",
            Permission::Experiment => "experiment",
            Permission::Test => "build and test",
            #[cfg(feature = "try-push")]
            Permission::Try => "try push",
            #[cfg(feature = "moz-phab")]
            Permission::Bug => "file a bug",
        }
    }

    /// How the agent is asked.
    pub fn way(self) -> Way {
        match self {
            Permission::Answer => Way::Answer,
            Permission::ChangePatch | Permission::ChangeStack => Way::Change,
            Permission::Experiment => Way::Experiment,
            Permission::Test => Way::Test,
            #[cfg(feature = "try-push")]
            Permission::Try => Way::Try,
            #[cfg(feature = "moz-phab")]
            Permission::Bug => Way::Bug,
        }
    }

    /// What it lets the agent do, as the line under the permission says
    /// it: of one comment, or of each of the comments listed.
    fn said(self, listed: bool) -> &'static str {
        match (self, listed) {
            (Permission::Answer, false) => "The agent answers, and changes nothing.",
            (Permission::Answer, true) => "The agent answers each comment, and changes nothing.",
            (Permission::ChangePatch, false) => {
                "The agent may change the code within the comment's place: its patch, and no other."
            }
            (Permission::ChangePatch, true) => {
                "The agent may change the code within each comment's place: its patch, and no other."
            }
            (Permission::ChangeStack, _) => {
                "The agent works with the whole stack in its worktree: it may change any patch, add patches anywhere and reorder them."
            }
            (Permission::Experiment, _) => EXPERIMENT_SAID,
            (Permission::Test, _) => {
                "The agent builds and tests in the stack's build worktree, and changes nothing."
            }
            #[cfg(feature = "try-push")]
            (Permission::Try, _) => {
                "The agent selects the CI tasks the comment asks for, for a try push, each with why: it pushes nothing and changes nothing, and the tasks wait for your review."
            }
            #[cfg(feature = "moz-phab")]
            (Permission::Bug, _) => {
                "The agent drafts a bug for this patch from a comment of yours that says the word bug: it files nothing and changes nothing, and the draft waits for your review. Closing the review opens Bugzilla's form, filled in, in your browser, and you give the bug's number once you file it there."
            }
        }
    }

    /// Whether it changes the stack: sending work back with it rejects the
    /// work, and asks a round of its own; with any other, a follow-up that
    /// only reads, the work staying waiting for your review.
    pub fn changes(self) -> bool {
        matches!(
            self,
            Permission::ChangePatch | Permission::ChangeStack | Permission::Experiment
        )
    }

    /// What sending work back with it does, as the line under the
    /// permission says it: of `n` comments going back.
    fn sent_said(self, n: usize) -> String {
        let what = match (self, n) {
            (Permission::Answer, _) => {
                "This work stays waiting for your review: the agent answers on the stack this work makes, and changes nothing, and its replies come into this review."
            }
            (Permission::ChangePatch, 1) => {
                "This work is rejected, its change not applied: the agent may change the code within the comment's place, its patch and no other, going on from the stack this work makes, and its new work lands for your review in place of this one."
            }
            (Permission::ChangePatch, _) => {
                "This work is rejected, its change not applied: the agent may change the code within the comments' place, their patch and no other, going on from the stack this work makes, and its new work lands for your review in place of this one."
            }
            (Permission::ChangeStack, _) => {
                "This work is rejected, its change not applied: the agent works with the whole stack this work makes in its worktree, and may change any patch, add patches anywhere and reorder them; its new work lands for your review in place of this one."
            }
            (Permission::Experiment, _) => {
                "This work is rejected, its change not applied: the agent experiments with the whole stack this work makes in its worktree, and may change the code, build it and run anything there; its new work lands for your review in place of this one, every change rejected until you accept it."
            }
            (Permission::Test, _) => {
                "This work stays waiting for your review: the agent builds and tests the stack this work makes, in the stack's build worktree, and changes nothing; what it finds comes into this review, to read."
            }
            #[cfg(feature = "try-push")]
            (Permission::Try, _) => {
                "This work stays waiting for your review: the agent selects the CI tasks the comments ask for, for a try push of the stack this work makes, and pushes nothing; the tasks come into this review, to accept or reject."
            }
            // Never offered to send work back (`sent_ways`).
            #[cfg(feature = "moz-phab")]
            (Permission::Bug, _) => {
                "This work stays waiting for your review: the agent drafts a bug for the patch, and files nothing."
            }
        };
        match n {
            1 => format!("{what} 1 comment goes back to the agent."),
            n => format!("{what} {n} comments go back to the agent."),
        }
    }

    /// What sending a pull's change back with it does, as the line under
    /// the permission says it: the change of the patches whose conflicts it
    /// marked, from the stack it makes, a comment of yours saying what to
    /// rework.
    fn pull_sent_said(self) -> String {
        let what = match self {
            Permission::ChangePatch => {
                "The pull's change is not applied, and the comments it pulled are filed: the agent may change the patch whose conflicts the pull marked, and no other, going on from the stack the pull makes, and its new work lands for your review in place of this one."
            }
            _ => {
                "The pull's change is not applied, and the comments it pulled are filed: the agent works with the whole stack the pull makes in its worktree, and may change any patch; its new work lands for your review in place of this one."
            }
        };
        format!(
            "{what} A comment of yours goes back with it, saying which patches no longer apply on the pulled versions, and where their conflicts are marked."
        )
    }

    /// What a comment is asked for with it, as the dialog says that none of
    /// those listed can be.
    fn asked(self) -> &'static str {
        match self {
            Permission::Answer => "to answer",
            Permission::ChangePatch | Permission::ChangeStack => "to change the code",
            Permission::Experiment => "for an experiment",
            Permission::Test => "to build and test",
            #[cfg(feature = "try-push")]
            Permission::Try => "for a try push",
            #[cfg(feature = "moz-phab")]
            Permission::Bug => "to draft a bug",
        }
    }
}

/// What a dialog asks the agent about.
#[derive(Debug, Clone, PartialEq)]
pub enum AskOf {
    /// Comment (change, id), from its menu.
    Comment(String, String),
    /// The comments listed that can be asked about, from the menu of the
    /// stack's header or of the comments pane's header: build and test
    /// among the ways if `test`.
    Listed { test: bool },
    /// The comment being written, from the menu Esc opens: saved first if
    /// it `changed`, else asked about as it is.
    Written { changed: bool },
    /// The work of run `0`, from its review's menu: sent back to the agent
    /// with what you wrote there, or followed up.
    SendBack(String),
}

/// The dialog's buttons, from the left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Now,
    Later,
    Cancel,
}

impl Button {
    pub const ALL: [Button; 3] = [Button::Now, Button::Later, Button::Cancel];

    pub fn label(self) -> &'static str {
        match self {
            Button::Now => "Ask Now",
            Button::Later => "Ask Later",
            Button::Cancel => "Cancel",
        }
    }

    /// Its place among every button, from the left: what `ask_buttons`
    /// says of it is there.
    pub fn at(self) -> usize {
        Button::ALL.iter().position(|b| *b == self).unwrap_or(0)
    }
}

/// The buttons of the dialog that sends work back: Send Now, which is
/// `Now`, and Cancel.
const SENDING: [Button; 2] = [Button::Now, Button::Cancel];

/// The dialog's lines, from the top: the permission's, the model's, the
/// effort's, the buttons'.
pub const PERMISSION_LINE: usize = 0;
pub const MODEL_LINE: usize = 1;
pub const EFFORT_LINE: usize = 2;
pub const BUTTONS_LINE: usize = 3;

/// How many lines the dialog has, the buttons' among them.
const LINES: usize = 4;

/// The dialog that asks the agent, open.
#[derive(Debug, Clone, PartialEq)]
pub struct AskDialog {
    /// What its box says on its top: what is asked about.
    pub title: String,
    pub about: AskOf,
    /// Whether what it asks about is on the stack rather than a patch: its
    /// change stack then changes the stack as any of the stack's comments
    /// does, rather than a patch's comment asked of the whole stack.
    pub on_stack: bool,
    /// The permissions that apply here, in order; of the comments listed,
    /// each with how many of them it asks about.
    pub permissions: Vec<(Permission, Option<usize>)>,
    /// The permission set, by its place among those: none until ← →, or
    /// the list Enter opens, sets one.
    pub permission: Option<usize>,
    /// The model set: the one the settings name for the dialog to open
    /// with, else none until ← →, or the list Enter opens, sets one.
    pub model: Option<Model>,
    /// The effort set: the one the settings name for the dialog to open
    /// with, else none until ← →, or the list Enter opens, sets one.
    pub effort: Option<Effort>,
    /// The line the cursor is on: `PERMISSION_LINE`, `MODEL_LINE`,
    /// `EFFORT_LINE` or `BUTTONS_LINE`.
    pub line: usize,
    /// The list of the options of the line the cursor is on, open under
    /// that line: the place in it of the option its cursor is on. None
    /// while no list is open.
    pub list: Option<usize>,
    /// The button the cursor is on, on the buttons' line.
    pub button: Button,
    /// Why the agent's program cannot be run, if it cannot: Ask Now is
    /// grayed.
    pub missing: Option<String>,
    /// Where the network is checked to reach, if it is checked.
    pub target: Option<reach::Target>,
    /// The cell of the screen that was clicked to open it, when a click
    /// opened it: it is drawn next to that cell.
    pub at: Option<(u16, u16)>,
}

impl AskDialog {
    /// The permission set, if one is.
    pub fn permission(&self) -> Option<Permission> {
        self.permission
            .and_then(|k| self.permissions.get(k))
            .map(|(p, _)| *p)
    }

    /// The permissions that apply here, as drawn, in order.
    pub fn permission_labels(&self) -> Vec<&'static str> {
        self.permissions.iter().map(|(p, _)| p.label()).collect()
    }

    /// Whether the three lines are set.
    pub fn set(&self) -> bool {
        self.permission.is_some() && self.model.is_some() && self.effort.is_some()
    }

    /// What is not set yet, as the dialog says it, in the lines' order:
    /// `the permission`, `the model`, `the effort`.
    fn unset(&self) -> Vec<&'static str> {
        let lines = [
            (self.permission.is_none(), "the permission"),
            (self.model.is_none(), "the model"),
            (self.effort.is_none(), "the effort"),
        ];
        lines
            .into_iter()
            .filter(|(unset, _)| *unset)
            .map(|(_, said)| said)
            .collect()
    }

    /// Whether it sends work back, from the review of that work.
    pub fn sends_back(&self) -> bool {
        matches!(self.about, AskOf::SendBack(_))
    }

    /// Its buttons, from the left: Ask Now, Ask Later and Cancel; sending
    /// work back, Send Now and Cancel.
    pub fn buttons(&self) -> &'static [Button] {
        if self.sends_back() {
            &SENDING
        } else {
            &Button::ALL
        }
    }

    /// Button `b` as this dialog names it: `Ask Now`, or `Send Now` sending
    /// work back.
    pub fn label(&self, b: Button) -> &'static str {
        match (b, self.sends_back()) {
            (Button::Now, true) => "Send Now",
            (b, _) => b.label(),
        }
    }

    /// Button `b` as the dialog draws it: `< Ask Now >`.
    pub fn drawn(&self, b: Button) -> String {
        format!("< {} >", self.label(b))
    }

    /// Whether `p` asks a patch's comment of the whole stack.
    fn whole(&self, p: Permission) -> bool {
        p == Permission::ChangeStack
            && !self.on_stack
            && !matches!(self.about, AskOf::Listed { .. })
    }

    /// Of the comments listed, how many the permission set asks about.
    fn count(&self) -> Option<usize> {
        self.permission
            .and_then(|k| self.permissions.get(k))
            .and_then(|(_, n)| *n)
    }

    /// The options of line `line`, as drawn, in order: the permissions that
    /// apply here, the models by their full ids, in the list's order, or
    /// the efforts, low to max; none on the buttons' line.
    pub fn options(&self, line: usize) -> Vec<&'static str> {
        match line {
            PERMISSION_LINE => self.permission_labels(),
            MODEL_LINE => Model::IDS.to_vec(),
            EFFORT_LINE => Effort::NAMES.to_vec(),
            _ => vec![],
        }
    }

    /// The place among line `line`'s options of the one set, if one is.
    pub fn set_at(&self, line: usize) -> Option<usize> {
        match line {
            PERMISSION_LINE => self.permission,
            MODEL_LINE => self.model.map(|m| m as usize),
            EFFORT_LINE => self.effort.map(|e| e as usize),
            _ => None,
        }
    }

    /// Line `line` set to its option at place `k`, if it has one there.
    fn set_to(&mut self, line: usize, k: usize) {
        match line {
            PERMISSION_LINE if k < self.permissions.len() => self.permission = Some(k),
            MODEL_LINE if k < Model::ALL.len() => self.model = Some(Model::ALL[k]),
            EFFORT_LINE if k < Effort::ALL.len() => self.effort = Some(Effort::ALL[k]),
            _ => {}
        }
    }

    /// ← (not `forward`) or → on line `line`: unset, its first option,
    /// whichever the arrow; else the next or the one before, never round
    /// past either end, so that ← held ends on the first and → held on the
    /// last.
    fn step(&mut self, line: usize, forward: bool) {
        let n = self.options(line).len();
        if n == 0 {
            return;
        }
        let k = match (self.set_at(line), forward) {
            (None, _) => 0,
            (Some(k), true) => (k + 1).min(n - 1),
            (Some(k), false) => k.saturating_sub(1),
        };
        self.set_to(line, k);
    }

    /// Enter on the line the cursor is on: the list of its options opened,
    /// its cursor on the one set, or on the first while the line is unset.
    fn open_list(&mut self) {
        self.list = Some(self.set_at(self.line).unwrap_or(0));
    }

    /// A key in the list open, the only keys the dialog takes while it is
    /// open: ↑↓ from option to option, round past either end as in a menu,
    /// Home and End to the first and the last; Enter sets the line to the
    /// option the cursor is on, and Esc leaves the line as it was: either
    /// closes the list alone, the cursor staying on that line. Any other key
    /// does nothing.
    fn list_key(&mut self, code: KeyCode) {
        let Some(at) = self.list else { return };
        let n = self.options(self.line).len().max(1);
        match code {
            KeyCode::Enter => {
                self.set_to(self.line, at);
                self.list = None;
            }
            KeyCode::Esc => self.list = None,
            code => self.list = Some(list_moved(at, n, code).unwrap_or(at)),
        }
    }
}

/// Where the cursor of a dialog's list of `n` options, on the one at `at`,
/// goes under key `code`, as in a menu: ↑↓ to the one before or after, round
/// past either end, Home and End to the first and the last. None for any
/// other key. The ask dialog's lists, and those of the dialog of the views
/// of the interdiffs, go so.
pub(super) fn list_moved(at: usize, n: usize, code: KeyCode) -> Option<usize> {
    let n = n.max(1);
    match code {
        KeyCode::Down => Some((at + 1) % n),
        KeyCode::Up => Some((at + n - 1) % n),
        KeyCode::Home => Some(0),
        KeyCode::End => Some(n - 1),
        _ => None,
    }
}

/// `labels` one after the other, the last after `and`: `low, medium and
/// high`.
fn and_list(labels: &[&str]) -> String {
    match labels.split_last() {
        None => String::new(),
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// `labels`, one to pick, the last after `or`: `answer only, change patch
/// or change stack`; one alone, `answer only, the only one here`.
pub(super) fn one_of(labels: &[&str]) -> String {
    match labels.split_last() {
        None => String::new(),
        Some((last, [])) => format!("{last}, the only one here"),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
    }
}

/// What ← → and Enter do on a line not set yet, of options `labels` in
/// order: `← or → sets answer only, then steps to change patch and change
/// stack. Enter opens the list of them`; one alone, `← or → sets answer
/// only, the only one here. Enter opens the list, which holds that one
/// alone`.
fn unset_keys(labels: &[&str]) -> String {
    match labels {
        [] => String::new(),
        [one] => format!(
            "← or → sets {one}, the only one here. Enter opens the list, which holds that one alone"
        ),
        [first, rest @ ..] => format!(
            "← or → sets {first}, then steps to {}. Enter opens the list of them",
            and_list(rest)
        ),
    }
}

/// What a dialog opens with: what its box says on its top, whether what it
/// asks about is on the stack, and the permissions that apply there.
type Opened = (String, bool, Vec<(Permission, Option<usize>)>);

/// Whether Ask Now can reach the agent, as the dialog says it.
enum Reach {
    Yes,
    /// The network being checked: to reach the host, said.
    Checking(String),
    /// The agent's program not found: why.
    Missing(String),
    /// The network not reaching the host, said.
    Unreached(String),
}

impl App {
    /// The dialog that asks the agent about `about`, opened with nothing
    /// set but the model and the effort the settings name for it to open
    /// with: the agent's program looked for, and the network checked away
    /// from the screen, unless it was a moment ago.
    pub(super) fn open_ask(&mut self, about: AskOf) {
        let Some((title, on_stack, permissions)) = self.asking_of(&about) else {
            self.status = match about {
                AskOf::SendBack(_) => {
                    "none of what you wrote in this review is open to send back".into()
                }
                _ => "there is nothing to ask the agent about here any more".into(),
            };
            return;
        };
        let missing = self.agent_missing();
        let target = self.reach_target();
        if missing.is_none()
            && let Some(t) = &target
        {
            self.check_reach(t);
        }
        self.mode = Mode::Ask(Box::new(AskDialog {
            title,
            about,
            on_stack,
            permissions,
            permission: None,
            model: self.cfg.agent.ask_model,
            effort: self.cfg.agent.ask_effort,
            line: PERMISSION_LINE,
            list: None,
            button: Button::Now,
            missing,
            target,
            at: None,
        }));
    }

    /// What the dialog asking about `about` says on its top, whether that is
    /// on the stack, and the permissions that apply, in order, as the menus
    /// had them: a patch's comment may be asked to change its patch, or the
    /// whole stack; the stack's, the stack; the stack's and a patch's as a
    /// whole, to build and test, and, built with the `try-push` feature, to
    /// select the CI tasks of a try push; a patch's comment, what you ask in
    /// it saying the word bug, built with the `moz-phab` feature, to draft
    /// one; a question on the history, to answer alone. None
    /// if what it asks about is gone.
    fn asking_of(&self, about: &AskOf) -> Option<Opened> {
        let ways = |patch: bool, test: bool| {
            let mut out = vec![Permission::Answer];
            if patch {
                out.push(Permission::ChangePatch);
            }
            out.push(Permission::ChangeStack);
            out.push(Permission::Experiment);
            if test {
                out.push(Permission::Test);
            }
            #[cfg(feature = "try-push")]
            if test {
                out.push(Permission::Try);
            }
            out.into_iter().map(|p| (p, None)).collect::<Vec<_>>()
        };
        match about {
            AskOf::Comment(change, id) => {
                let n = self.db.note(change, id)?;
                if let Some(rev) = n.about {
                    return Some((
                        format!("ask the agent about the question on @{rev}"),
                        true,
                        vec![(Permission::Answer, None)],
                    ));
                }
                let title = format!(
                    "ask the agent about the comment on {}",
                    where_on(&self.db, &self.stack, n)
                );
                #[cfg_attr(not(feature = "moz-phab"), allow(unused_mut))]
                let mut all = ways(!n.on_stack(), ask::can_test(&self.db, n));
                #[cfg(feature = "moz-phab")]
                if ask::can_bug(&self.db, n) {
                    all.push((Permission::Bug, None));
                }
                Some((title, n.on_stack(), all))
            }
            AskOf::Listed { test } => {
                let place = if self.on_stack {
                    "the stack".to_string()
                } else {
                    format!("patch {}", self.sel + 1)
                };
                let change = if self.on_stack {
                    Permission::ChangeStack
                } else {
                    Permission::ChangePatch
                };
                let mut all = vec![
                    (
                        Permission::Answer,
                        Some(self.listed_sendable(Way::Answer).len()),
                    ),
                    (change, Some(self.listed_sendable(Way::Change).len())),
                ];
                if *test {
                    all.push((
                        Permission::Test,
                        Some(self.listed_sendable(Way::Test).len()),
                    ));
                }
                Some((
                    format!("ask the agent about the comments listed on {place}"),
                    self.on_stack,
                    all,
                ))
            }
            AskOf::Written { changed } => {
                let e = self.pending.as_ref()?;
                let title = self.written_title(&e.target, *changed);
                if self.answer_only(&e.target) {
                    return Some((title, true, vec![(Permission::Answer, None)]));
                }
                let (patch, test) = self.written_ways(&e.target);
                #[cfg_attr(not(feature = "moz-phab"), allow(unused_mut))]
                let mut all = ways(patch, test);
                #[cfg(feature = "moz-phab")]
                if patch && self.written_bug(e) {
                    all.push((Permission::Bug, None));
                }
                Some((title, !patch, all))
            }
            // A pull's change holding patches whose conflicts it marked: a
            // change of them, the comment that hands them over on the patch,
            // or on the stack for more than one.
            #[cfg(feature = "moz-phab")]
            AskOf::SendBack(run) if self.db.run(run).is_some_and(crate::held::pulled) => {
                let (r, h) = self.work(run)?;
                let (at, note) = crate::held::handed_over(&self.db, r, h)?;
                let apply = if at.len() == 1 { "applies" } else { "apply" };
                let title = format!(
                    "send back the pull from Phabricator: {} no longer {apply} on the pulled versions",
                    crate::head::patches_said(&at)
                );
                let mut ways = Vec::new();
                if !note.on_stack() {
                    ways.push((Permission::ChangePatch, None));
                }
                ways.push((Permission::ChangeStack, None));
                Some((title, note.on_stack(), ways))
            }
            AskOf::SendBack(run) => {
                let notes = self.going_back(run);
                if notes.is_empty() {
                    return None;
                }
                Some((
                    self.send_back_title(run),
                    notes.iter().all(|n| n.on_stack()),
                    self.sent_ways(&notes),
                ))
            }
        }
    }

    /// The comments that go back to the agent from the review of run
    /// `run`, as it is marked (`held::going_back`): not those a follow-up
    /// of it going is asked about.
    fn going_back(&self, run: &str) -> Vec<Note> {
        let (Some(r), Some(rv)) = (
            self.db.run(run),
            self.reviewing.as_ref().filter(|rv| rv.run == run),
        ) else {
            return vec![];
        };
        let busy = ask::following(&self.db, run);
        crate::held::going_back(&self.db, r, &rv.marks, &busy)
            .iter()
            .filter_map(|(c, i)| self.db.note(c, i).cloned())
            .collect()
    }

    /// The permissions that apply to every one of `notes`, the comments
    /// that go back, as each one's own dialog has them: to answer, always;
    /// on one patch alone, to change that patch; to change the stack, but
    /// on the history; and, all on one place, the stack or a patch as a
    /// whole, to build and test, and for a try push.
    fn sent_ways(&self, notes: &[Note]) -> Vec<(Permission, Option<usize>)> {
        let mut out = vec![Permission::Answer];
        let places: Vec<ask::Scope> =
            notes
                .iter()
                .map(ask::scope_of)
                .fold(Vec::new(), |mut all, s| {
                    if !all.contains(&s) {
                        all.push(s);
                    }
                    all
                });
        let one = places.len() == 1;
        if notes.iter().all(|n| n.about.is_none()) {
            if one && matches!(places.first(), Some(ask::Scope::Patch(_))) {
                out.push(Permission::ChangePatch);
            }
            out.push(Permission::ChangeStack);
            out.push(Permission::Experiment);
            if one && notes.iter().all(|n| ask::can_test(&self.db, n)) {
                out.push(Permission::Test);
            }
            #[cfg(feature = "try-push")]
            if one && notes.iter().all(|n| ask::can_try(&self.db, n)) {
                out.push(Permission::Try);
            }
        }
        out.into_iter().map(|p| (p, None)).collect()
    }

    /// What the dialog sending back the work of run `run` says on its top:
    /// that it sends it back, whose work, what it holds, and what was asked.
    fn send_back_title(&self, run: &str) -> String {
        let Some(r) = self.db.run(run) else {
            return "send back the agent's work".into();
        };
        let whose = crate::thread::named_at("the agent's work", &ask::at_of(r));
        let asked = if r.request.is_empty() {
            String::new()
        } else {
            format!(" · asked \"{}\"", short(&r.request, 40))
        };
        format!(
            "send back {whose}: {}{asked}",
            crate::held::left(&self.db, r)
        )
    }

    /// Of a comment written for `t`: whether it is a patch's, which may be
    /// asked of the whole stack; and whether it may be asked to build and
    /// test, and for a try push, as the stack's comments and a patch's as a
    /// whole may: one written there, or one there replied to or written
    /// again, as its own menu has them.
    fn written_ways(&self, t: &Target) -> (bool, bool) {
        let patch = match t {
            Target::Patch(_) => true,
            // But one on HEAD's commit, the stack's.
            Target::Line { change, .. } => *change != stack_change(&self.stack),
            Target::Reply { change, .. }
            | Target::Edit { change, .. }
            | Target::Turn { change, .. }
            | Target::Rewind { change, .. } => *change != stack_change(&self.stack),
            _ => false,
        };
        let test = match t {
            Target::Stack | Target::Patch(_) => true,
            Target::Reply { change, id }
            | Target::Edit { change, id }
            | Target::Turn { change, id, .. }
            | Target::Rewind { change, id, .. } => self
                .db
                .note(change, id)
                .is_some_and(|n| ask::can_test(&self.db, n)),
            _ => false,
        };
        (patch, test)
    }

    /// Of comment `e`, being written on a patch: whether it may be asked to
    /// draft a bug, as it may once saved (`ask::can_bug`): what you ask the
    /// agent in its thread as saving it makes it (`written_thread`), what
    /// is typed so far in it, says the word bug (`ask::bug_asked`).
    #[cfg(feature = "moz-phab")]
    fn written_bug(&self, e: &Edit) -> bool {
        self.written_thread(e)
            .is_some_and(|(change, text)| ask::bug_asked(&self.db, change, &text))
    }

    /// Of comment `e`, being written on a patch: the patch's change, and
    /// its thread as saving it makes it (`save_with`), what is typed so far
    /// taking its place; a rewind's, without the lines stacked wrote back
    /// for it. Nothing typed, the thread as it is, as it is asked then.
    #[cfg(feature = "moz-phab")]
    fn written_thread<'a>(&self, e: &'a Edit) -> Option<(&'a String, String)> {
        let typed = e.ed.text();
        let typed = typed.trim();
        let note = |change: &String, id: &String| self.db.note(change, id).map(|n| n.text.clone());
        let thread = match &e.target {
            Target::Patch(change) => (change, crate::thread::yours(typed)),
            Target::Line { change, key, .. } => match note(change, key) {
                Some(text) if typed.is_empty() => (change, text),
                Some(text) => (change, append_turn(&text, Role::You, typed, None)),
                None => (change, crate::thread::yours(typed)),
            },
            Target::Reply { change, id }
            | Target::Edit { change, id }
            | Target::Turn { change, id, .. }
            | Target::Rewind { change, id, .. }
                if typed.is_empty() =>
            {
                (change, note(change, id)?)
            }
            Target::Reply { change, id } => (
                change,
                append_turn(&note(change, id)?, Role::You, typed, None),
            ),
            Target::Edit { change, id } => {
                let text = note(change, id)?;
                let body = crate::refs::kept(&last_mine(&text).unwrap_or_default(), typed);
                (
                    change,
                    replace_last_turn(&text, &body)
                        .unwrap_or_else(|| append_turn(&text, Role::You, typed, None)),
                )
            }
            Target::Turn { change, id, turn } => {
                let text = note(change, id)?;
                let was = all_turns(&text)
                    .into_iter()
                    .nth(*turn)
                    .map(|t| t.body)
                    .unwrap_or_default();
                (
                    change,
                    edit_turn(&text, *turn, &crate::refs::kept(&was, typed)).unwrap_or(text),
                )
            }
            Target::Rewind { change, id, from } => {
                let text = note(change, id)?;
                let body = without_written(typed, &rewind_written(&text, *from));
                (
                    change,
                    crate::thread::rewind(&text, *from, &body).unwrap_or(text),
                )
            }
            _ => return None,
        };
        Some(thread)
    }

    /// The bug the title of the patch that comment `about` is on names,
    /// the comment being asked to draft another one: its number. None for
    /// a patch whose title names none, and for what is on no one patch.
    #[cfg(feature = "moz-phab")]
    fn bug_titled(&self, about: &AskOf) -> Option<String> {
        let change = match about {
            AskOf::Comment(change, _) => change.clone(),
            AskOf::Written { .. } => match &self.pending.as_ref()?.target {
                Target::Patch(change) | Target::Line { change, .. } => change.clone(),
                Target::Reply { change, .. }
                | Target::Edit { change, .. }
                | Target::Turn { change, .. }
                | Target::Rewind { change, .. } => change.clone(),
                _ => return None,
            },
            _ => return None,
        };
        crate::bug::named_in(self.db.latest_version(&change)?.title())
    }

    /// What the dialog says on its top of a comment written for `t`: saved
    /// first if it `changed`, else asked about as it is.
    fn written_title(&self, t: &Target, changed: bool) -> String {
        let patch = |change: &str| {
            self.current()
                .and_then(|s| {
                    s.patches
                        .iter()
                        .position(|p| self.db.patch(p).change == change)
                })
                .map_or("a patch".to_string(), |i| format!("patch {}", i + 1))
        };
        let note = |change: &str, id: &str| {
            self.db
                .note(change, id)
                .map_or("its place".to_string(), |n| {
                    where_on(&self.db, &self.stack, n)
                })
        };
        let (what, place) = match t {
            Target::Stack => ("comment", "the stack".to_string()),
            Target::Patch(change) => ("comment", format!("{}, as a whole", patch(change))),
            Target::Line {
                change, key, file, ..
            } if crate::diff::is_file_key(key) => {
                ("comment", format!("{} · {file}, as a whole", patch(change)))
            }
            Target::Line {
                change,
                file,
                preview,
                ..
            } => (
                "comment",
                format!("{} · {file}: {}", patch(change), short(preview, 30)),
            ),
            Target::Reply { change, id } => ("reply", note(change, id)),
            Target::Edit { change, id }
            | Target::Turn { change, id, .. }
            | Target::Rewind { change, id, .. } => ("comment", note(change, id)),
            Target::About(rev) => ("question", format!("@{rev}")),
            _ => ("comment", "its place".to_string()),
        };
        match changed {
            true => format!("save the {what} on {place}, then ask the agent about it"),
            false => format!("ask the agent about the {what} on {place}, as it is"),
        }
    }

    /// Why the agent's program cannot be run, if it cannot: the program the
    /// tests stand in with, else the one the settings name
    /// (`$STACKED_CLAUDE`, `agent.command`, else `claude`), looked for as
    /// the asks run it.
    fn agent_missing(&self) -> Option<String> {
        let program = ask::claude_stand_in().map_or_else(
            || self.cfg.agent_command(),
            |p| p.to_string_lossy().into_owned(),
        );
        reach::missing(&program, std::env::var_os("PATH").as_deref())
    }

    /// Where the network is checked to reach, as a dialog opens: none where
    /// it is not checked, with `agent.reach_check` off in the
    /// settings, or from a process that keeps nothing with no stand-in set
    /// (`reach::checker`).
    fn reach_target(&self) -> Option<reach::Target> {
        if !self.cfg.agent.reach_check || reach::checker(&self.path).is_none() {
            return None;
        }
        Some(reach::target_here())
    }

    /// The network checked to reach `t`, away from the screen: unless it is
    /// being checked already, or was a moment ago (`reach::KEPT`).
    fn check_reach(&mut self, t: &reach::Target) {
        if self.bg.reaching.is_some() {
            return;
        }
        if self
            .reached
            .as_ref()
            .is_some_and(|(at, _, when)| at == t && when.elapsed() < reach::KEPT)
        {
            return;
        }
        let Some(check) = reach::checker(&self.path) else {
            return;
        };
        self.bg.reaching = Some(t.clone());
        let t = t.clone();
        self.spawn(move || {
            let ok = check(&t);
            Done::Reached(t, ok)
        });
    }

    /// What checking whether the network reaches `t` came to: kept, for
    /// the dialogs opened in a moment, and the one open, which says it.
    pub(super) fn reach_found(&mut self, t: reach::Target, ok: bool) {
        self.bg.reaching = None;
        self.reached = Some((t, ok, Instant::now()));
    }

    /// Whether Ask Now can reach the agent, for dialog `d`.
    fn reach_of(&self, d: &AskDialog) -> Reach {
        if let Some(why) = &d.missing {
            return Reach::Missing(why.clone());
        }
        let Some(t) = &d.target else {
            return Reach::Yes;
        };
        if self.bg.reaching.as_ref() == Some(t) {
            return Reach::Checking(t.said.clone());
        }
        match &self.reached {
            Some((at, true, _)) if at == t => Reach::Yes,
            Some((at, false, _)) if at == t => Reach::Unreached(t.said.clone()),
            _ => Reach::Checking(t.said.clone()),
        }
    }

    /// Which of dialog `d`'s buttons can be pressed, by their places among
    /// every button (`Button::at`): Ask Now and Ask Later once the three lines
    /// are set (and, of the comments listed, one is asked about), Ask Now while
    /// the agent can be reached; Cancel always. Sending work back, Send Now
    /// as Ask Now; it has no Ask Later.
    pub fn ask_buttons(&self, d: &AskDialog) -> [bool; 3] {
        let ready = d.set() && d.count() != Some(0);
        [
            ready && matches!(self.reach_of(d), Reach::Yes),
            ready && !d.sends_back(),
            true,
        ]
    }

    /// What dialog `d` says under its buttons: what keeps Ask Now and Ask
    /// Later grayed, if anything does; sending work back, Send Now, and then
    /// what sending the work back with the permission set does besides.
    pub fn ask_note(&self, d: &AskDialog) -> Vec<String> {
        let mut out = Vec::new();
        let (now, both) = match d.sends_back() {
            true => ("Send Now", "Send Now is"),
            false => ("Ask Now", "Ask Now and Ask Later are"),
        };
        // What is not set, said as one: `until the permission, the model
        // and the effort are set`, `until the model is set`.
        let unset = d.unset();
        match (unset.len(), d.permission()) {
            (0, Some(p)) if d.count() == Some(0) => {
                out.push(format!(
                    "{both} grayed: no comment listed can be asked {}.",
                    p.asked()
                ));
            }
            (0, _) => {}
            (1, _) => out.push(format!("{both} grayed until {} is set.", unset[0])),
            _ => out.push(format!("{both} grayed until {} are set.", and_list(&unset))),
        }
        match self.reach_of(d) {
            Reach::Yes => {}
            Reach::Checking(said) => out.push(format!(
                "{now} is grayed while stacked checks that the network reaches {said}."
            )),
            Reach::Missing(why) => out.push(format!("{now} is grayed: {why}.")),
            Reach::Unreached(said) => {
                out.push(format!(
                    "{now} is grayed: the network does not reach {said}."
                ));
                out.push("If claude reaches it all the same, `stacked config agent.reach_check false` turns this check off.".to_string());
            }
        }
        if let (AskOf::SendBack(_), Some(p)) = (&d.about, d.permission()) {
            out.extend(self.sending_back_said(p.changes()));
        }
        out
    }

    /// What the line under dialog `d`'s permission says: what the one set
    /// lets the agent do, and of the comments listed, how many it asks
    /// about; unset, what ← → set and what Enter opens.
    fn permission_said(&self, d: &AskDialog) -> String {
        let listed = matches!(d.about, AskOf::Listed { .. });
        // A bug drafted for a patch whose title names one: another one.
        #[cfg(feature = "moz-phab")]
        if matches!(d.permission(), Some(Permission::Bug))
            && let Some(n) = self.bug_titled(&d.about)
        {
            return format!(
                "The agent drafts another bug for this patch from a comment of yours that says the word bug, as the patch's title names bug {n} already: it files nothing and changes nothing, and the draft waits for your review. Closing the review opens Bugzilla's form, filled in, in your browser, and the patch's title keeps bug {n}."
            );
        }
        match (d.permission(), d.count()) {
            (None, _) => format!("Not set yet: {}.", unset_keys(&d.permission_labels())),
            // Sending work back: what that does with the work, and how many
            // comments go back.
            (Some(p), _) if d.sends_back() => {
                let AskOf::SendBack(run) = &d.about else {
                    return String::new();
                };
                if self.db.run(run).is_some_and(crate::held::pulled) {
                    return p.pull_sent_said();
                }
                p.sent_said(self.going_back(run).len())
            }
            (Some(p), Some(0)) => format!("{} No comment listed can be asked so.", p.said(listed)),
            (Some(p), Some(1)) => format!("{} 1 comment listed is asked about.", p.said(listed)),
            (Some(p), Some(n)) => {
                format!("{} {n} comments listed are asked about.", p.said(listed))
            }
            (Some(p), None) => p.said(listed).to_string(),
        }
    }

    /// What the line under dialog `d`'s model says.
    fn model_said(d: &AskDialog) -> String {
        match d.model {
            None => format!("Not set yet: {}.", unset_keys(&Model::IDS)),
            Some(m) => format!("claude is given --model {}.", m.id()),
        }
    }

    /// What the line under dialog `d`'s effort says.
    fn effort_said(d: &AskDialog) -> String {
        match d.effort {
            None => format!("Not set yet: {}.", unset_keys(&Effort::NAMES)),
            Some(e) => format!("claude is given --effort {}.", e.name()),
        }
    }

    /// What dialog `d`'s lines say, from the top, as drawn: the
    /// permission's, the line under it, the model's, the line under it, the
    /// effort's, the line under it.
    pub fn ask_lines(&self, d: &AskDialog) -> [String; 6] {
        let value = |v: Option<&str>| v.map_or("[ — ]".to_string(), |v| format!("[{v}]"));
        [
            format!(
                "Permission: {}",
                value(d.permission().map(Permission::label))
            ),
            self.permission_said(d),
            format!("Model: {}", value(d.model.map(Model::id))),
            App::model_said(d),
            format!("Effort: {}", value(d.effort.map(Effort::name))),
            App::effort_said(d),
        ]
    }

    /// A key in the ask dialog `d`: ↑↓ from line to line and to the
    /// buttons; on the three lines, ← → step the option set, the first from
    /// unset, and Enter opens the list of the line's options; on the
    /// buttons, ← → from button to button, past those grayed, and Enter
    /// presses the one the cursor is on; Esc cancels. The list open, its own
    /// keys alone (`AskDialog::list_key`).
    pub(super) fn ask_key(&mut self, mut d: AskDialog, k: KeyEvent) -> Effect {
        if d.list.is_some() {
            d.list_key(k.code);
            self.mode = Mode::Ask(Box::new(d));
            return Effect::None;
        }
        match k.code {
            KeyCode::Down => d.line = (d.line + 1) % LINES,
            KeyCode::Up => d.line = (d.line + LINES - 1) % LINES,
            KeyCode::Home => d.line = PERMISSION_LINE,
            KeyCode::End => d.line = BUTTONS_LINE,
            KeyCode::Left | KeyCode::Right if d.line == BUTTONS_LINE => {
                let on = self.ask_buttons(&d);
                let list = d.buttons();
                let at = list.iter().position(|b| *b == d.button).unwrap_or(0);
                let next = match k.code {
                    KeyCode::Right => (at + 1..list.len()).find(|n| on[list[*n].at()]),
                    _ => (0..at).rev().find(|n| on[list[*n].at()]),
                };
                if let Some(n) = next {
                    d.button = list[n];
                }
            }
            // On the three lines, the option set stepped: the first from
            // unset, whichever the arrow, then none past either end.
            KeyCode::Left | KeyCode::Right => d.step(d.line, k.code == KeyCode::Right),
            KeyCode::Enter => match d.line {
                PERMISSION_LINE | MODEL_LINE | EFFORT_LINE => d.open_list(),
                _ => return self.press_ask(d),
            },
            KeyCode::Esc => return self.cancel_ask(d),
            _ => {}
        }
        self.mode = Mode::Ask(Box::new(d));
        Effect::None
    }

    /// The button the cursor is on in dialog `d`, pressed: grayed, nothing
    /// done, and the status says why.
    fn press_ask(&mut self, d: AskDialog) -> Effect {
        if !self.ask_buttons(&d)[d.button.at()] {
            let label = d.label(d.button);
            self.status = self
                .ask_note(&d)
                .into_iter()
                .find(|l| l.contains(label))
                .unwrap_or_else(|| format!("{label} is grayed."));
            self.mode = Mode::Ask(Box::new(d));
            return Effect::None;
        }
        match d.button {
            Button::Cancel => self.cancel_ask(d),
            b => {
                self.ask_from(d, b == Button::Later);
                Effect::None
            }
        }
    }

    /// Dialog `d` closed, nothing asked: from the menu of the comment being
    /// written, back to writing it, as it was.
    fn cancel_ask(&mut self, d: AskDialog) -> Effect {
        self.mode = Mode::Normal;
        if matches!(d.about, AskOf::Written { .. })
            && let Some(e) = self.pending.take()
        {
            self.mode = Mode::Edit(Box::new(e));
        }
        Effect::None
    }

    /// What dialog `d` asks, asked as its lines set it: now, or `later`, in
    /// the stack's batch.
    fn ask_from(&mut self, d: AskDialog, later: bool) {
        let (Some(p), Some(model), Some(effort)) = (d.permission(), d.model, d.effort) else {
            return;
        };
        let (way, whole) = (p.way(), d.whole(p));
        self.mode = Mode::Normal;
        match d.about {
            AskOf::Comment(change, id) => {
                self.now_or_later(vec![(change, id)], way, whole, model, effort, later)
            }
            AskOf::Listed { .. } => {
                let notes = self.listed_sendable(way);
                self.now_or_later(notes, way, false, model, effort, later);
            }
            AskOf::Written { .. } => self.ask_written(way, whole, model, effort, later),
            // Sent back: a round of its own, the work rejected; or a
            // follow-up, the work staying for your review.
            AskOf::SendBack(_) if p.changes() => self.review_send_back(way, whole, model, effort),
            AskOf::SendBack(_) => self.review_follow_up(way, model, effort),
        }
    }

    /// `notes` asked about now, on the agent's queue, or `later`, in the
    /// stack's batch.
    fn now_or_later(
        &mut self,
        notes: Vec<(String, String)>,
        way: Way,
        whole: bool,
        model: Model,
        effort: Effort,
        later: bool,
    ) {
        // A build and test, or an experiment, works in a workspace you pick,
        // one of the repository's, shared by its stacks.
        if matches!(way, Way::Test | Way::Experiment) {
            let asked = AskedIn {
                notes,
                way,
                whole,
                model,
                effort,
                later,
            };
            return self.pick_workspace(asked);
        }
        match later {
            true => self.batch(notes, way, whole, Some(model), effort, None),
            false => self.send(notes, way, whole, Some(model), effort, None),
        }
    }

    /// The build workspaces to pick from, each with whether an ask works in
    /// it, and "New workspace…": the picking is the ask's last step.
    fn pick_workspace(&mut self, asked: AskedIn) {
        let names = ask::build_workspaces(&self.checkout, self.cfg.agent.worktrees.as_deref());
        self.asked_in = Some(asked);
        if names.is_empty() {
            return self.prompt(Asking::Workspace, ask::DEFAULT_BUILD);
        }
        let mut items: Vec<Item> = names
            .iter()
            .map(|n| {
                let label = match ask::workspace_in_use(&self.db, &self.stack, n) {
                    true => format!("{n}   (in use: the ask waits for it)"),
                    false => n.clone(),
                };
                Item::new(label, Action::BuildIn(Some(n.clone())))
            })
            .collect();
        items.push(Item::line());
        items.push(Item::new("New workspace…", Action::BuildIn(None)));
        items.push(Item::new("Cancel", Action::Cancel));
        let note = "Workspaces are the repository's, shared by every stack. The ask waits, in the queue, while another ask works in the one you pick.".to_string();
        self.mode = Mode::Menu(Menu::new("the workspace to build in", items, Some(note)));
    }

    /// The ask that waited for its workspace, asked in `workspace`.
    pub(super) fn ask_in(&mut self, workspace: String) {
        let Some(a) = self.asked_in.take() else {
            return;
        };
        self.mode = Mode::Normal;
        let workspace = Some(workspace.trim().to_string());
        match a.later {
            true => self.batch(a.notes, a.way, a.whole, Some(a.model), a.effort, workspace),
            false => self.send(a.notes, a.way, a.whole, Some(a.model), a.effort, workspace),
        }
    }

    /// The comment being written saved, unless it is as it was, then asked
    /// about, now or `later`: taken by the agent meanwhile, it stays in the
    /// editor; not saved, nothing is asked, and the comment goes back on
    /// the queue as it was, if it was on it.
    fn ask_written(&mut self, way: Way, whole: bool, model: Model, effort: Effort, later: bool) {
        let Some(e) = self.pending.take() else { return };
        if let Some(why) = self.locked_target(&e.target) {
            self.status = why;
            self.mode = Mode::Edit(Box::new(e));
            return;
        }
        let text = e.ed.text();
        match self.save_attached(&e.target, &text, &e.attached) {
            Some(saved) => self.now_or_later(vec![saved], way, whole, model, effort, later),
            None => self.settle_edit(&e, false),
        }
        self.say_detached();
    }

    /// What can be done in dialog `d`, said: what Enter does first, then
    /// where the arrows go, and that nothing is kept. The list open, what
    /// Enter sets there, and how to go through the list or leave it.
    pub(super) fn ask_help(&self, d: &AskDialog) -> Vec<String> {
        let kept = match (self.cfg.agent.ask_model, self.cfg.agent.ask_effort) {
            (None, None) => "Nothing is set as the dialog opens, and nothing set in it is kept: each dialog opens unset.",
            _ => "Nothing set in the dialog is kept: each dialog opens with nothing set but what the settings name for it to open with (agent.ask_model, agent.ask_effort).",
        }
        .to_string();
        if let Some(at) = d.list {
            let (what, said) = match d.line {
                PERMISSION_LINE => (
                    "permission",
                    self.permission_said(&AskDialog {
                        permission: Some(at),
                        ..d.clone()
                    }),
                ),
                MODEL_LINE => (
                    "model",
                    App::model_said(&AskDialog {
                        model: Model::ALL.get(at).copied(),
                        ..d.clone()
                    }),
                ),
                _ => (
                    "effort",
                    App::effort_said(&AskDialog {
                        effort: Effort::ALL.get(at).copied(),
                        ..d.clone()
                    }),
                ),
            };
            let option = d.options(d.line).get(at).copied().unwrap_or_default();
            return vec![
                format!("Press Enter to set the {what} to {option} and close the list. {said}"),
                format!(
                    "Press ↑↓ for another option, Esc to close the list and leave the {what} as it was."
                ),
                kept,
            ];
        }
        let on = self.ask_buttons(d);
        let written = match d.about {
            AskOf::Written { changed: true } => "save the comment, then ",
            _ => "",
        };
        let first = match (d.line, d.button) {
            (PERMISSION_LINE, _) if d.sends_back() => format!(
                "Press Enter to open the list of what the agent may do with the work you send back, to pick one: {}. The line under the permission says what the one set does with this work: a permission that changes the stack rejects it, and one that only reads asks a follow-up, the work staying waiting for your review.",
                one_of(&d.permission_labels())
            ),
            (PERMISSION_LINE, _) => format!(
                "Press Enter to open the list of what the agent may do here, to pick one: {}. The line under the permission says what the one set lets the agent do.",
                one_of(&d.permission_labels())
            ),
            (MODEL_LINE, _) => format!(
                "Press Enter to open the list of the models the agent may work with, by their full ids as claude's --model takes them, to pick one: {}.",
                one_of(&Model::IDS)
            ),
            (EFFORT_LINE, _) => format!(
                "Press Enter to open the list of how hard the agent works, as claude's --effort takes it, to pick one: {}.",
                one_of(&Effort::NAMES)
            ),
            (_, b) if !on[b.at()] => self.ask_note(d).into_iter().find(|l| l.contains(d.label(b))).unwrap_or_else(|| format!("{} is grayed.", d.label(b))),
            (_, Button::Now) if d.sends_back() => match d.permission() {
                Some(p) if p.changes() => {
                    "Press Enter to send the work back now, as the three lines say: this work is rejected, and the agent is asked again, going on from it.".into()
                }
                _ => "Press Enter to ask the follow-up now, as the three lines say: this work stays waiting for your review, and what the agent brings back comes into it.".into(),
            },
            (_, Button::Now) => format!("Press Enter to {written}ask the agent now, as the three lines say: the ask starts at once, or waits its turn."),
            (_, Button::Later) => {
                format!("Press Enter to {written}put the ask in the stack's batch, as the three lines say: it waits there until the banner sends the batch.")
            }
            (_, Button::Cancel) => match d.about {
                AskOf::Written { .. } => "Press Enter to close the dialog and go back to writing the comment: nothing is saved, and nothing is asked.".into(),
                AskOf::SendBack(_) => "Press Enter to close the dialog and go back to the review: nothing is sent.".into(),
                _ => "Press Enter to close the dialog: nothing is asked.".into(),
            },
        };
        let arrows = match d.line {
            PERMISSION_LINE | MODEL_LINE | EFFORT_LINE => {
                let (what, from_unset) = match d.line {
                    PERMISSION_LINE => ("permission", d.permission_labels().first().copied().unwrap_or_default()),
                    MODEL_LINE => ("model", Model::IDS[0]),
                    _ => ("effort", Effort::NAMES[0]),
                };
                format!(
                    "Press ← or → to set the {what} without the list: from unset, either sets {from_unset}; then → steps to the next and ← to the one before, and neither goes round past either end. Press ↑↓ to go from line to line and to the buttons. Esc closes the dialog, as Cancel does."
                )
            }
            _ => "Press ↑↓ to go from line to line and to the buttons. On the buttons, ← → go from one to the next, past those grayed; on the three lines, they set the permission, the model and the effort. Esc closes the dialog, as Cancel does."
                .into(),
        };
        vec![first, arrows, kept]
    }

    /// The keys there are in dialog `d`.
    pub(super) fn ask_hint(d: &AskDialog) -> String {
        match (d.line, d.list) {
            (PERMISSION_LINE, Some(_)) => "↑↓ choose · enter: set the permission · esc: close the list · ?: what it does".into(),
            (MODEL_LINE, Some(_)) => "↑↓ choose · enter: set the model · esc: close the list · ?: what it does".into(),
            (EFFORT_LINE, Some(_)) => "↑↓ choose · enter: set the effort · esc: close the list · ?: what it does".into(),
            (PERMISSION_LINE, None) => "↑↓ choose · ←→: set the permission · enter: open the list · esc: cancel · ?: what it does".into(),
            (MODEL_LINE, None) => "↑↓ choose · ←→: set the model · enter: open the list · esc: cancel · ?: what it does".into(),
            (EFFORT_LINE, None) => "↑↓ choose · ←→: set the effort · enter: open the list · esc: cancel · ?: what it does".into(),
            _ => "↑↓ choose · ←→: another button · enter: press it · esc: cancel · ?: what it does".into(),
        }
    }

    /// The ask dialog, if one is open: its lines, the line under each, its
    /// buttons, then what keeps them grayed; beside the comment being
    /// written, as a menu is, or next to the cell clicked to open it.
    pub(super) fn draw_ask(&mut self, buf: &mut Buffer, body: Rect) {
        let Mode::Ask(d) = &self.mode else { return };
        let d = (**d).clone();
        let on = self.ask_buttons(&d);
        let note = self.ask_note(&d);
        let [
            permission,
            permission_said,
            model,
            model_said,
            effort,
            effort_said,
        ] = self.ask_lines(&d);
        let screen = buf.area;
        let area = match d.at {
            Some(_) => Rect::new(
                screen.x,
                screen.y + 1,
                screen.width,
                screen.height.saturating_sub(2),
            ),
            None => body,
        };
        let (w, h) = (area.width as usize, area.height as usize);
        let bw = (d.title.chars().count() + 6)
            .clamp(64, 78)
            .min(w.saturating_sub(2));
        // The lines under the three, indented, as many as the longest of
        // what they may say takes, so that the box keeps its size as they
        // are set.
        let said_w = bw.saturating_sub(6).max(1);
        let tallest = d
            .permissions
            .iter()
            .enumerate()
            .map(|(k, _)| AskDialog {
                permission: Some(k),
                ..d.clone()
            })
            .chain([AskDialog {
                permission: None,
                ..d.clone()
            }])
            .map(|one| wrap(&self.permission_said(&one), said_w).len())
            .max()
            .unwrap_or(1);
        let mut under_permission = wrap(&permission_said, said_w);
        under_permission.resize(tallest, String::new());
        let unset = wrap(
            &App::model_said(&AskDialog {
                model: None,
                ..d.clone()
            }),
            said_w,
        )
        .len();
        let mut under_model = wrap(&model_said, said_w);
        under_model.resize(unset.max(under_model.len()), String::new());
        let unset = wrap(
            &App::effort_said(&AskDialog {
                effort: None,
                ..d.clone()
            }),
            said_w,
        )
        .len();
        let mut under_effort = wrap(&effort_said, said_w);
        under_effort.resize(unset.max(under_effort.len()), String::new());
        let note: Vec<String> = note
            .iter()
            .flat_map(|l| wrap(l, bw.saturating_sub(4)))
            .collect();
        // Where each line's value starts, `[ — ]`: the list of its options
        // opens under it.
        let value_at = |line: &str| line.chars().take_while(|c| *c != '[').count();
        let (permission_col, model_col, effort_col) =
            (value_at(&permission), value_at(&model), value_at(&effort));
        // Each line from the top: what it says, in its style, and what a
        // click there is on; none for the buttons' line.
        let line_st = |k: usize| {
            if d.line == k {
                on_cursor(Style::new())
            } else {
                Style::new()
            }
        };
        type Drawn = Option<(String, Style, Option<Spot>)>;
        let plain = |text: String| -> Drawn { Some((text, Style::new(), None)) };
        let mut rows: Vec<Drawn> = vec![Some((
            permission,
            line_st(PERMISSION_LINE),
            Some(Spot::AskLine(PERMISSION_LINE)),
        ))];
        rows.extend(under_permission.iter().map(|l| plain(format!("  {l}"))));
        rows.push(Some((
            model,
            line_st(MODEL_LINE),
            Some(Spot::AskLine(MODEL_LINE)),
        )));
        rows.extend(under_model.iter().map(|l| plain(format!("  {l}"))));
        rows.push(Some((
            effort,
            line_st(EFFORT_LINE),
            Some(Spot::AskLine(EFFORT_LINE)),
        )));
        rows.extend(under_effort.iter().map(|l| plain(format!("  {l}"))));
        rows.push(plain(String::new()));
        rows.push(None);
        if !note.is_empty() {
            rows.push(plain(String::new()));
            rows.extend(note.iter().map(|l| Some((l.clone(), color::note(), None))));
        }
        let bh = (rows.len() + 2).min(h);
        let (x, y) = self.boxed_at(area, bw, bh, d.at);
        window(buf, area, x, y, bw, bh, &d.title, color::meta());
        spot_in(&self.spots, area, (x, y, bw, bh), Spot::Box);
        for (k, row) in rows.iter().enumerate().take(bh.saturating_sub(2)) {
            let r = y + 1 + k;
            match row {
                Some((text, st, spot)) => {
                    put(
                        buf,
                        area,
                        x + 1,
                        r,
                        bw - 2,
                        &fit(&format!(" {text}"), bw - 2),
                        *st,
                    );
                    if let Some(s) = spot {
                        spot_in(&self.spots, area, (x + 1, r, bw - 2, 1), *s);
                    }
                }
                // The buttons, each a spot of its own: grayed, dim; the one
                // the cursor is on, on the buttons' line, under the cursor.
                None => {
                    let list = d.buttons();
                    let buttons: Vec<(String, bool, bool)> = list
                        .iter()
                        .map(|&b| {
                            (
                                d.drawn(b),
                                on[b.at()],
                                d.line == BUTTONS_LINE && d.button == b,
                            )
                        })
                        .collect();
                    self.draw_buttons(buf, area, (x, r, bw), &buttons, |k| {
                        Spot::AskButton(list[k])
                    });
                }
            }
        }
        // The list of the options of the line the cursor is on, open: just
        // under that line, from the column of its value, over the dialog and
        // past its edge if need be; above the line where the area has no
        // room under it. Framed as a menu is, the option its cursor is on
        // under the cursor, each option a spot of its own, which a click
        // picks.
        let Some(at) = d.list else { return };
        let (k, col) = match d.line {
            PERMISSION_LINE => (0, permission_col),
            MODEL_LINE => (1 + under_permission.len(), model_col),
            EFFORT_LINE => (2 + under_permission.len() + under_model.len(), effort_col),
            _ => return,
        };
        // The line itself not drawn, the box too small for it: no list.
        if k + 2 >= bh {
            return;
        }
        let options: Vec<(&str, bool)> = d.options(d.line).into_iter().map(|o| (o, true)).collect();
        self.draw_options(
            buf,
            area,
            (x + 2 + col, area.y + (y + 1 + k) as u16),
            &options,
            at,
            Spot::AskOption,
        );
    }

    /// A dialog's buttons, on row `r` of `area` in its box at `x`, `bw`
    /// wide: each as it is drawn (`< Ask Now >`), whether it can be pressed,
    /// and whether the cursor is on it, from the left, three columns apart;
    /// one that cannot be pressed dim, the cursor's under the cursor, each a
    /// spot of its own (`spot`, by its place), those the box has no room for
    /// left out.
    pub(super) fn draw_buttons(
        &self,
        buf: &mut Buffer,
        area: Rect,
        (x, r, bw): (usize, usize, usize),
        buttons: &[(String, bool, bool)],
        spot: impl Fn(usize) -> Spot,
    ) {
        let mut bx = x + 2;
        for (k, (drawn, on, cursor)) in buttons.iter().enumerate() {
            let len = drawn.chars().count();
            let mut st = if *on { Style::new() } else { color::dim() };
            if *cursor {
                st = on_cursor(st);
            }
            if bx + len < x + bw - 1 {
                put(buf, area, bx, r, len, drawn, st);
                spot_in(&self.spots, area, (bx, r, len, 1), spot(k));
            }
            bx += len + 3;
        }
    }

    /// The list of the options of a dialog's line, open: just under the
    /// line, row `line` of the screen, from column `col` of `area`, over
    /// the dialog and past its edge if need be; above the line where the
    /// area has no room under it. Framed as a menu is, the option its cursor
    /// is on, `at`, under the cursor; one that cannot be set dim; each a spot
    /// of its own (`spot`, by its place), which a click picks.
    pub(super) fn draw_options(
        &self,
        buf: &mut Buffer,
        area: Rect,
        (col, line): (usize, u16),
        options: &[(&str, bool)],
        at: usize,
        spot: impl Fn(usize) -> Spot,
    ) {
        let (w, h) = (area.width as usize, area.height as usize);
        let lw = options
            .iter()
            .map(|(o, _)| o.chars().count())
            .max()
            .unwrap_or(0)
            + 4;
        let lh = options.len() + 2;
        let lx = col.min(w.saturating_sub(lw));
        let ly = next_to(line, area.y, lh, h);
        window(buf, area, lx, ly, lw, lh, "", color::meta());
        for (j, (option, on)) in options.iter().enumerate() {
            let mut st = if *on { Style::new() } else { color::dim() };
            if j == at {
                st = on_cursor(st);
            }
            put(
                buf,
                area,
                lx + 1,
                ly + 1 + j,
                lw - 2,
                &fit(&format!(" {option}"), lw - 2),
                st,
            );
            spot_in(&self.spots, area, (lx + 1, ly + 1 + j, lw - 2, 1), spot(j));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_options_are_said_in_the_order_the_arrows_step_through_them() {
        assert_eq!(
            unset_keys(&["answer only"]),
            "← or → sets answer only, the only one here. Enter opens the list, which holds that one alone"
        );
        assert_eq!(
            unset_keys(&["answer only", "change stack"]),
            "← or → sets answer only, then steps to change stack. Enter opens the list of them"
        );
        assert_eq!(
            unset_keys(&["answer only", "change patch", "change stack"]),
            "← or → sets answer only, then steps to change patch and change stack. Enter opens the list of them"
        );
        assert_eq!(
            unset_keys(&Effort::NAMES),
            "← or → sets low, then steps to medium, high, xhigh and max. Enter opens the list of them"
        );
        // As `?` says what the list holds, to pick one.
        assert_eq!(one_of(&["answer only"]), "answer only, the only one here");
        assert_eq!(
            one_of(&["answer only", "change stack"]),
            "answer only or change stack"
        );
        assert_eq!(one_of(&Effort::NAMES), Effort::listed());
        // The models by their full ids, in the list's order.
        assert_eq!(
            unset_keys(&Model::IDS),
            "← or → sets claude-haiku-5-5, then steps to claude-sonnet-5-5, claude-opus-5-5 and claude-fable-5-1. Enter opens the list of them"
        );
        assert_eq!(one_of(&Model::IDS), Model::listed());
    }

    #[test]
    fn what_keeps_the_buttons_grayed_names_every_line_not_set_in_the_lines_order() {
        let mut d = listed();
        let said = |d: &AskDialog| d.unset();
        assert_eq!(said(&d), ["the permission", "the model", "the effort"]);
        d.model = Some(Model::Opus55);
        assert_eq!(said(&d), ["the permission", "the effort"]);
        d.permission = Some(0);
        assert_eq!(said(&d), ["the effort"]);
        d.model = None;
        d.effort = Some(Effort::Max);
        assert_eq!((said(&d), d.set()), (vec!["the model"], false));
        d.model = Some(Model::Haiku55);
        assert!(said(&d).is_empty() && d.set());
        assert_eq!(
            and_list(&["the permission", "the model", "the effort"]),
            "the permission, the model and the effort"
        );
    }

    /// A dialog of the comments listed, nothing set, the cursor on its
    /// permission's line.
    fn listed() -> AskDialog {
        AskDialog {
            title: String::new(),
            about: AskOf::Listed { test: false },
            on_stack: false,
            permissions: vec![
                (Permission::Answer, None),
                (Permission::ChangePatch, None),
                (Permission::ChangeStack, None),
            ],
            permission: None,
            model: None,
            effort: None,
            line: PERMISSION_LINE,
            list: None,
            button: Button::Now,
            missing: None,
            target: None,
            at: None,
        }
    }

    #[test]
    fn the_arrows_step_each_line_from_unset_to_its_first_option_and_stop_at_either_end() {
        // From unset, either arrow sets the first option.
        for forward in [false, true] {
            let mut d = listed();
            d.step(PERMISSION_LINE, forward);
            d.step(MODEL_LINE, forward);
            d.step(EFFORT_LINE, forward);
            let set = (
                d.permission().map(Permission::label),
                d.model.map(Model::id),
                d.effort.map(Effort::name),
            );
            assert_eq!(
                set,
                (Some("answer only"), Some("claude-haiku-5-5"), Some("low")),
                "{forward}"
            );
        }
        // Then → steps on, and stops on the last; ← back, and stops on the
        // first.
        let mut d = listed();
        let mut seen = Vec::new();
        for forward in [true, true, true, true, false, false, false] {
            d.step(PERMISSION_LINE, forward);
            seen.push(d.permission().map(Permission::label).unwrap_or_default());
        }
        assert_eq!(
            seen,
            [
                "answer only",
                "change patch",
                "change stack",
                "change stack",
                "change patch",
                "answer only",
                "answer only"
            ]
        );
        let mut seen = Vec::new();
        for forward in [true; 6].into_iter().chain([false; 6]) {
            d.step(EFFORT_LINE, forward);
            seen.push(d.effort.map(Effort::name).unwrap_or_default());
        }
        assert_eq!(
            seen,
            [
                "low", "medium", "high", "xhigh", "max", "max", "xhigh", "high", "medium", "low",
                "low", "low"
            ]
        );
        let mut seen = Vec::new();
        for forward in [true; 5].into_iter().chain([false; 5]) {
            d.step(MODEL_LINE, forward);
            seen.push(d.model.map(Model::id).unwrap_or_default());
        }
        let (haiku, sonnet, opus, fable) = (
            "claude-haiku-5-5",
            "claude-sonnet-5-5",
            "claude-opus-5-5",
            "claude-fable-5-1",
        );
        assert_eq!(
            seen,
            [
                haiku, sonnet, opus, fable, fable, opus, sonnet, haiku, haiku, haiku
            ]
        );
        // The buttons' line has no options: nothing set there.
        let before = d.clone();
        d.step(BUTTONS_LINE, true);
        assert_eq!(d, before);
        // Of the comments listed, a change is never of the whole stack; of a
        // patch's comment, change stack is.
        assert!(!d.whole(Permission::ChangeStack));
        d.about = AskOf::Comment("c".into(), "i".into());
        assert!(d.whole(Permission::ChangeStack) && !d.whole(Permission::ChangePatch));
        d.on_stack = true;
        assert!(!d.whole(Permission::ChangeStack));
    }

    #[test]
    fn the_list_of_a_line_s_options_goes_round_as_a_menu_does_and_closes_with_enter_or_esc() {
        let mut d = listed();
        // Unset, it opens on the first; ↑ from there goes round to the
        // last, ↓ from the last round to the first; Home and End go to
        // either end. Nothing is set meanwhile.
        d.open_list();
        assert_eq!(d.list, Some(0));
        let mut seen = Vec::new();
        for code in [
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Down,
            KeyCode::End,
            KeyCode::Home,
        ] {
            d.list_key(code);
            seen.push(d.list.unwrap_or(9));
        }
        assert_eq!(seen, [2, 0, 1, 2, 0]);
        // ← →, and the keys the list does not take, do nothing in it.
        for code in [
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Tab,
            KeyCode::Char(' '),
        ] {
            d.list_key(code);
        }
        assert_eq!((d.list, d.permission), (Some(0), None));
        // Enter sets the option the cursor is on and closes the list, the
        // cursor still on that line.
        d.list_key(KeyCode::End);
        d.list_key(KeyCode::Enter);
        assert_eq!(
            (d.list, d.permission().map(Permission::label), d.line),
            (None, Some("change stack"), PERMISSION_LINE)
        );
        // Opened again, it is on the one set; Esc leaves the line as it was.
        d.open_list();
        assert_eq!(d.list, Some(2));
        d.list_key(KeyCode::Up);
        d.list_key(KeyCode::Esc);
        assert_eq!(
            (d.list, d.permission().map(Permission::label)),
            (None, Some("change stack"))
        );
        // The model's: the full ids, in the list's order, on the one set.
        d.line = MODEL_LINE;
        d.open_list();
        assert_eq!(
            (d.list, d.options(MODEL_LINE)),
            (Some(0), Model::IDS.to_vec())
        );
        d.list_key(KeyCode::Down);
        d.list_key(KeyCode::Enter);
        assert_eq!(d.model, Some(Model::Sonnet55));
        d.open_list();
        assert_eq!(d.list, Some(1));
        d.list_key(KeyCode::Esc);
        // The effort's: low to max, on the level set.
        d.line = EFFORT_LINE;
        d.open_list();
        assert_eq!((d.list, d.options(EFFORT_LINE).len()), (Some(0), 5));
        d.list_key(KeyCode::Up);
        d.list_key(KeyCode::Enter);
        assert_eq!(d.effort.map(Effort::name), Some("max"));
        d.open_list();
        assert_eq!(d.list, Some(4));
    }
}
