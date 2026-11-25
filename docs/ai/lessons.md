# Lessons

What working on stacked has taught, for the agents that change it: each
rule with the change that taught it, so that the reason is not lost. A
change that breaks one of these rules is not merged; a rule found wrong is
changed here first.

## Nothing slow on a key or a redraw

The editor draws again on every key, every turn of the wheel and every
change of the database. Nothing reached from drawing, from a key, or from
what builds a menu, a hint, the help, a banner line, a list of the
comments or of the review, or a frame of the web page runs git, reads a
file, hashes the lines of whole patches, or scans the whole database. What
costs is worked out away from the screen (`App::spawn`, the background
checks) or once when work lands, stored, and only looked up while drawing,
kept by `Db::changes` (or by what it depends on outside the database, such
as HEAD's commit, named in the key).

Taught by e7bfb83 (the comments of a patch a change leaves out, listed as
closing): `held::leaving` hashed every line of every patch of the stack on
every key, 97% of the time spent on keys, sampled on a 33-patch stack while
an arrow key was held in a review; it was taken off dev and parked.

Before merging a change that touches a screen used on large stacks, hold an
arrow key there and sample the process (macOS `sample PID 20 -file F`),
and add a test that counts what must not run per key (`git::runs_on_this_thread`
counts git runs per thread).

The screen's own looks at the database never wait for its lock either:
another process may hold it for seconds. `refresh` reads what was appended
with `Db::catch_up_unless_busy`, which reads nothing while a writer holds
the lock, and reads it at the next look. Only a reload after the screen's
own edit waits (`reload`), to show what the edit wrote.

Taught by the screen stalling as a job landed: `ask::file_landed` files
under the database's lock, for a change git asked of its worktree and the
stack checked to apply, seconds on Firefox, while `refresh` waited for the
shared lock to read the records the agent's stream had appended. The test
`the_screen_does_not_wait_for_a_writer_holding_the_database_s_lock` holds
the lock from another thread.

## One piece of code for one behaviour

What the user sees in several places, or what several places decide alike,
comes from one function, so that a change reaches every place and they never
drift: menus and their items, dialogs and their lines, the rows of a list,
scrolling (`wheel::scrolled`), the stack diff and the interdiff
(`history::patches_diff`, `interdiffs::stack_stops`, `interdiffs::view_stops`),
which commit is which patch (`head::on_stack`), whether two diffs are the same
code (`submit::same_code`). Where a shared piece does not fit, it is extended
for every caller, never copied.

Taught by the Phabricator line and the submit disagreeing on the same patch
(each compared diffs its own way, until 653f54d); by the review's right pane
scrolling past its end where the middle stopped (three copies of the scroll,
until e03460a); by a click that acted as Enter but skipped Enter's step that
brings the pane back (until 339564f); and by the Phabricator submenus that
looked different on the stack and on a patch.

## The agent never writes what git makes

An agent works in its worktree with git and gives back commits; stacked
reads them. It is never asked to copy diffs, hunks or patches into its
answer: models copy them badly and at great cost, and git makes them exactly
and for nothing. Where stacked needs to know what an agent did, it reads it
from the commits, or the agent names commits.

Taught by the operations an agent gave back as text (`edit-ops`, reverted
and parked): an agent changing a patch copied about 80 lines of diff into
its answer, after 80 turns and 97k tokens out where the change before took
13 turns and 3.7k, and the hunk headers it wrote did not count their lines,
so nothing was kept.

## What only macOS builds is built on macOS

Code under `#[cfg(target_os = "macos")]` (process start times, the process
list, StackED's menus) is not built by the Linux check. A change that
touches it goes through the macOS gate before merging: clippy with every
feature and the tests of the modules it touches, on the Mac, one heavy job
at a time.

Taught by the git worktree locks (f6494fe), whose macOS start-time code
was written against the libc source but never compiled until the gate ran
it.

## A test waits for what it checks, never for time

A test never sleeps a fixed time nor polls a fixed number of times: it waits
for the condition itself with the suite's helpers (`until`, `eventually`,
`wait_for`, `settle`, `landed`, and `fresh` for the editor's look, as
`refresh` reads nothing while another holds the lock), on a deadline long enough for a loaded
machine, failing with what it waited for and what it saw. A state that only
lasts a moment (a lock held while a job runs) is checked while the job is
held at work, not raced. A test found flaky is run many times under load
before and after its fix.

Taught by the git-lock tests (eab295e): a run records its landing, then
gives up its worktree's lock; four tests checked the lock right after the
landing and failed 7 times in 5 rounds under load, none in 15 once they
waited for the lock to go.

## A test written to a time is not a test of the code

A test that asserts how long something took (`under 400 ms`) fails on a
loaded machine for no fault of the code. Where speed matters, the test
checks what is done (nothing waits on the screen's thread, no git per key),
not the clock.

Taught by the Kill… dialog's test (283e104), the one place left that
asserts a time.

## Where something is lost, find what made it so

When the user reports that work, a comment or an answer is gone, the
database is read through a copy, the run's events and records in order,
until the record that lost it is found; the fix is to that, and the case
becomes a test with the user's own shape of data.

Taught by the answers lost on bug-2084854 (2026-11-17): one dropped because
the comment it answered was closed, with the comment that had opened it,
while the agent worked (To build 23); one because the agent gave its answer
twice, the second empty (To build 24); and by the send-back that refused
because a reply moved its comment to the stack before the comments to ask
again were looked for (promoting, removed in 640a8e4).

## No key the user did not ask for

No key is added unless the user names one. Giving a key that exists a new
place to act counts as adding a key, and so do its word on the bottom bar
and its line in `?`. When the user asks for a menu item, the menu item is
built, and nothing else. A key can be offered as a question to settle, but
never put in a proposal or built on its own.

Taught by the backlog's item 32 (dad7000). The user asked that "the menu
offers \"Open <LINK>\"" on a line of code, and the first plan (bf613da) also
had `o` open the link there, with its hint and `?`.
