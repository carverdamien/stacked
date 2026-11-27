# Backlog

What is asked for and not built yet, in the words it was asked in, with what
was found about it. Two lists: **To build**, asked for, waiting their turn;
**Parked**, asked to be kept for later, started only when asked. An item that
is built leaves this file in the commit that builds it.

## To build

1. **Reword and HEAD** (2026-11-05: "Can we double check that accepting a
   Reword work should offer sync HEAD if it can do it safely.").
   - **Checked by reading: yes.** The review's Esc menu has
     `HEAD [x] sync [ ] no sync`, shown when `head_can_follow` holds
     (`src/tui/reviewing.rs`): a stack change not rejected, HEAD seen in sync
     at the stack's top, a clean checkout. Closing accepted runs
     `head::follow` (`src/head.rs`), and `put` rewrites from the first marked
     commit up. Nothing compares diffs, so a message-only change follows like
     any other. Nothing follows from a close from the banner, nor from
     `stacked review`.
   - **To build:**
     - (a) A test of a reword-only review with HEAD following; the three in
       `tests/tui.rs` that cover HEAD following land a Modify.
     - (b) A reword that changes or drops the `Differential Revision:`
       trailer marks its commit `!`. `put` then keeps it and says "HEAD is at
       patch N of s already" while HEAD keeps the old message, though sync
       was offered. The fix: `head_can_follow` declines then, or `follow`
       says why.

2. **A first submit sets the status icons** (2026-11-05: "When submitting a
   pach for the first time, the status icons should be set.").
   - **Today:** a new revision's line shows the letter cell blank, then `↻`.
     The `↻` comes from the Submitted record (`sync_mark`,
     `src/tui/revisions.rs`); the letter comes from a fetched state only
     (`revision_status`), and none is stored for a new revision.
   - **Proposal:** `Record::Submitted` keeps the status the submit set
     (`changes-planned` for a new revision, `#[serde(default)]`). The letter
     is drawn from it while nothing of the revision is fetched: `[W]↻` until a
     fetch.
   - **To settle:** `[W]↻`, or `[W]✓`, as stacked knows Phabricator has
     exactly this version.

3. **Needs Review protects a patch too** (2026-11-05: "Do we have a feature to
   warn/block editting a patch which is marked "Needs Review"?", then "Add it
   to the backlog").
   - **Today:** `protecting()` (`src/protected.rs`) lists `accepted` and
     `published` alone. A submit sends no new diff to a revision that is not
     in work (`src/submit.rs`), so a local edit stays local.
   - **The change:** one arm for `needs-review` in `protecting()`, with its
     words ("Patch 3, D123, is in review on Phabricator: a reviewer may be
     reading this version."); the dialog's per-status tests extended;
     `docs/ai/phabricator.md` ("Patches that should not change") and the
     README.
   - **To settle:** strict like the others (the default), or a lighter
     warning for Needs Review alone.

5. **Questions open on what was merged on 2026-11-06:**
   - `--model` on `stacked send` and `stacked review --send-back` (beside
     their `--effort`): keep, or drop as a CLI duplicate of the dialog?
   - The Ask Agent dialog's unset Model line wraps to three lines, so the
     dialog covers the comment being written on a 30-row screen: shorten it
     to one line?
   - A protected child whose diff's context lines change because its parent
     changed still asks for `accept` (`protected::rebased` compares context
     lines too): keep, or compare only the added and removed lines?
   - Editing the stack as a list still asks about every protected patch
     before `$EDITOR` opens: keep?

6. **UI pieces built in several places** (the audit of 2026-11-06, at
   82c8acd, after "whenever we change a small piece of UI somewhere, it
   impacts all the places that uses that piece"). Ranked; none started,
   waiting for a pick. Each needs a test that the places stay alike.
   1. Three dialogs (ask, views, protected; now also the bug dialog) built
      apart, their keys, hover, clicks and help each three times. Drift: Tab
      moves between lines in the protected dialog only; ← → skip grayed
      buttons differently; views never opens beside a click; the protected
      dialog's `?` help is never shown. One `src/tui/dialog.rs`.
   2. Key hints and help sentences written apart; "?: what it does" in menus
      and dialogs, "?: what can I do here" on screens.
   3. Marks ✓ ✗ ↻ and their colours in about eight places: green and red in
      the review, plain in the patches pane; `MARKS` kept in step by hand.
      One `src/marks.rs`. To settle: colour everywhere, or plain everywhere.
   4. Phabricator statuses named by hand in `protected.rs` and `submit.rs`,
      not by `Status::name()`: "is Accepted on Phabricator" but "is Landed".
   5. "Submitted after fetched" said twice, in opposite orders.
   6. Choices drawn three ways: `Effort [high]` in a menu, `Effort: [high]`
      in the dialog.
   7. Pane headers painted `color::file()` in some places, `header()` in
      others; seen only once `[colors] header` is set.
   8. stacked web and StackED copy their palette, dim, notch, cursor and
      modifier bits; they differ in the largest size (400×200 against
      1000×500), the `$EDITOR` message and the wheel.
   9. "X is grayed: why" phrased inline about ten times; the ask dialog
      finds a button's reason by matching its text.
   10. Dropping a run waiting its turn built three to five times: "Let it
       run" for the agent, "Let it go on" for the linter and the try push.
   11. Menu labels as literals ("Move HEAD…" three times, "Edit this patch in
       $EDITOR" three times).
   12. Keeping the cursor in sight written eleven times.
   13. The list beside its detail written four times.
   14. `and()`, `plural()`, capitalizing written four to six times.
   15. Confirm questions built two ways.
   16. A grayed or picked item's style computed four times.
   17. Box sizes and places inline.
   18. The `< X >` button frame written three times.

8. **"File a bug" on the stack's comments** (2026-11-09: "Is it offered on
   the stack?", then "Backlog it").
   - **Today:** offered only on a comment on a patch: `ask::can_bug` refuses
     a stack comment (`!n.on_stack()`, `src/ask.rs`), and the dialog for a
     comment being written offers it only on a patch (`written_bug`,
     `src/tui/ask_dialog.rs`). The flow ends by putting `Bug N - …` in a
     patch's title, which a stack comment has none of.
   - **Proposed:** offered on a stack comment when your request says the
     word bug, as on a patch; the agent drafts a bug for the stack; closing
     the review opens Bugzilla's form, and nothing more (no number asked, no
     title changed), as for a patch whose title names a bug already.
   - **To settle:** whether the draft links the stack's patches' bugs
     (`see_also`, `blocked`), and whether the number is asked after all to
     reply on the comment.

9. **Accept or reject the bug to file** (2026-11-09: "When reviewing "File a
   Bug", I should be able to accept/reject "the bug to file".").
   - **Today:** the agent's draft lands for review as a section to read only,
     `the bug to file, to read`, its fields in the right pane, with nothing
     to accept or reject (`Held.bug`, `src/tui/reviewing.rs`). Closing the
     review always opens Bugzilla's form (`src/tui/bug_dialog.rs`).
   - **The change:** the section is an item marked accept or reject, as a
     review's other items are. Accepted: closing opens the form, then what
     follows today (the number asked and the title changed, or form only).
     Rejected: no form opens and nothing follows; the review closes as
     rejected for the bug, or sends it back with a comment, as the review
     already lets for other items.
   - **To settle:** whether the review can close with the bug left unmarked
     (as other items, no), and whether `stacked review --accept-all` takes
     the bug (it opens no form on the command line today).

10. **Remove egui; File moves into the `< stacked >` menu** (2026-11-09:
    "Remove egui. Move "File" in < stacked > where "Configure" is.").
    - **Today:** StackED is an egui window (`src/app.rs`, `src/app/menu.rs`,
      `src/app/windows.rs`, `src/launcher.rs`, `src/icon.rs`) with a File
      menu of its own: New…, Open…, Open Recent ⏵, Close Window, Quit
      StackED. The `< stacked >` button on the top bar offers Configure.
    - **The change:** the egui app and its dependency go. The File items
      join Configure under `< stacked >`, from the shared menu builder, in
      the TUI and in stacked web. The docs follow
      (`docs/ai/in-a-window-of-its-own-stacked.md`, `install.md`,
      `layout-of-the-code.md`, `tests.md`).
    - **To settle:** which File items still make sense without a window of
      their own (New…, Open… and Open Recent in a terminal or a browser
      tab; Close Window and Quit as one Quit); whether anything replaces
      StackED's launcher and icon on macOS and Linux; and that StackED's
      state directory is left alone, as the user's.

11. **A referenced comment previews instead of jumping** (2026-11-09:
    "Jumping to an attached comment breaks the workflow. Instead, show a
    preview window like attached code.").
    - **Today:** Enter on a reference to a comment (`r1 ↗ patch 2 · a.txt:
      …`) leaves the comment being read or written and goes to the other
      one, opening it if closed (`docs/ai/writing-comments.md`). Enter on
      a reference to lines opens a preview over the screen instead
      (`Mode::Preview`, `Preview` in `src/tui.rs`), which Esc closes,
      leaving you where you were.
    - **The change:** a comment's reference opens the same preview, through
      the same builder: the comment's turns as it stands (closed, as it
      was last), with its patch and file line at the top. Esc closes it
      and you are back where you were, the comment being written
      untouched. The wheel and scrollbar treat it as the lines' preview.
    - **To settle:** whether the preview still offers a way to go to the
      comment (an item or a key in it), and what the same reference does
      in the agent's reply waiting for review and in a menu naming several.

12. **Watch landing** (2026-11-09: "Offer "Watch landing". So that we can
    monitor Accpted -> Close -> Landed.").
    - **Today:** a patch's letter shows its revision's status as last
      fetched, `[A]` Accepted, `[L]` Closed (landed)
      (`docs/ai/the-editor.md`), and changes only when the stack is fetched
      again. Nothing follows a landing once it is asked on Lando. A try push
      is followed on Lando and Treeherder until it is done, then its
      summary waits for review (`follow`, `docs/ai/layout-of-the-code.md`).
    - **The change:** a "Watch landing" item, in the Phabricator submenu
      (`phab_menus.rs`, the same for the stack and for a patch), offered
      for Accepted revisions. It follows each revision from Accepted to
      Closed to Landed, in the background, the way a try push is followed,
      read-only: no write to Phabricator or Lando. The letter and the
      Phabricator line show each step as it is seen, a notification (and
      the bell in stacked web) says when a revision lands or the landing
      fails, and the watch stops by itself then.
    - **To settle:** what "Landed" is past Closed (Lando's landing job done
      on autoland, or merged to mozilla-central), the step it shows between
      them, and whether it needs a new letter; how often it reads, keeping
      to the rate limit (the 406 of 2026-11-04); whether the watch outlives
      quitting stacked; and whether a backout is watched too.

13. **Build and test on a workspace over ssh** (2026-11-09: "Allow build
    and test to run on ssh remote workspace.").
    - **Today:** a build and test always runs in the stack's build worktree
      on the machine stacked runs on, `.stacked/NAME/build`, kept for the
      next build to build on (`docs/ai/asking-the-agent.md`). The agent may
      run any command there.
    - **The change:** a setting names a remote workspace over ssh (a host
      and a folder there). The build and test sends the patches up to the
      comment's there, the stack's base and patches as the remote checkout
      takes them, and runs the build and the tests there, its output in the
      ask's stream and what it found coming back as today: in the reply and
      on each patch's title. The remote build folder is kept for the next
      build, as the local one is. Nothing runs in the remote user's own
      checkout.
    - **To settle:** where the agent runs (on this machine, its commands
      sent over ssh, or on the remote machine itself); how the patches get
      there (a git bundle, a push to a branch of the remote's clone, or
      the diffs applied); whether the setting is global, per checkout, or
      chosen per ask; what happens when the host cannot be reached; and
      whether a try push or a lint may use the same workspace.
    - **Losing the connection** (2026-11-09: "Also consider losing
      connection to the host."): the connection dropping in the middle of
      a build and test, through sleep, a network change or the host
      rebooting. To settle: whether the remote build keeps running on its
      own (in a session that outlives the connection, its output kept in a
      file there), so that stacked reconnects and goes on reading it, or is
      lost; how long stacked retries and how the stream and the status line
      say so meanwhile; how the ask lands when the host never comes back
      (failed, its partial output kept, as a stopped ask lands); that Stop
      still stops the remote build once the host is back; and that a
      restart of stacked finds a remote build still going, as it finds a
      local one by its pid today.

14. **The Phabricator line pinned at the top, as the title is**
    (2026-11-09: "Make the Phabricator status line stick to the top like
    the commit title.").
    - **Today:** the Phabricator line over a patch's message (`Phabricator:
      D12 · Needs Review · in sync · …`) "is not pinned, and scrolls away
      with the rows, the title pinned in its place"
      (`docs/ai/the-editor.md`, the line's rows in `src/tui/revisions.rs`,
      `line_rows`); the title alone stays at the top of the middle as you
      scroll.
    - **The change:** the line stays pinned at the top with the title, as
      the title does, in every view of the middle and in stacked web; its
      mark and its menu (Space) work there as on the line in place.
    - **To settle:** above or below the title; whether it stays one row,
      cut to the pane's width, when it folds over several; and whether the
      age line under it (`fetched N minutes ago`) is pinned too.

15. **A review closes the comments its change leaves without a place**
    (2026-11-12: "We already know how to compute the set of visible
    comments. We should be able to pre-compute dependencies between patch
    change and comments to close automatically."; "We cannot be 100%
    precompute when the job lands because comments can be added later,
    before the review. So we need to take these other event into account
    too."). It replaces the earlier attempt, e7bfb83 (on branch `slow`),
    taken off dev as too slow: it hashed every line of every patch on every
    key and redraw (97% of the time spent on keys, sampled on a 33-patch
    stack), through `held::leaving`, `ask::follow_keys` and
    `view::note_keys`.
    - **What it does:** every work that changes the stack and lands for
      review (an agent's change or experiment, an edit by hand, a lint, a
      reconcile with HEAD, a pull) closes, as its review closes, every open
      comment, whoever wrote it, that its accepted operations leave without
      a place: the comments of a patch it removes or folds away, and the
      line and file comments whose key the patch's new version no longer
      has and that `ask::follow_lines` would not move to another patch. A
      comment on a patch as a whole or on the stack stays. A comment
      `follow_lines` moves is not listed.
    - **Precomputed once, at landing:** in the dry run that already works
      out what each operation needs (`operations::needs_of`), away from the
      screen, stored with the work: per operation, the note keys its new
      version keeps (`kept`) and the keys another patch of the new stack
      takes (`moves`), only for the patches the change touches; a removed or
      folded patch needs only its operation.
    - **Comments written after landing count too:** a comment added, closed
      or reopened before the review closes. Each open comment is decided by
      set lookups against what is stored (no hashing, no git, no file read),
      the list kept per `Db::changes`, the only cache key, so nothing runs
      per key or per redraw.
    - **The review:** a section `closing related comments:` lists each such
      comment with the operation it depends on, marked by that operation's
      mark (closing while accepted, open while rejected), following partial
      acceptance; Enter goes to the comment. Closing the review closes
      those of the operations accepted, the summary and the status line
      saying how many. A pull's reviewer comments close locally as any.
    - **Old work** (landed before this, nothing stored): its review shows
      nothing to close.
    - **Before merging:** a held arrow key in a review of a large stack,
      sampled (macOS `sample`), costs nothing new; a test counts the calls
      of `view::note_keys` per key (none).

16. **Ask Agent: Enter on a dropdown's value goes on to the next line**
    (2026-11-17: "In Ask Agent, setting a dropdown value with ENTER should
    move the cursor to the next dropdown.").
    - **Today** (`docs/ai/asking-the-agent.md`, `src/tui/ask_dialog.rs`):
      Enter on a line opens the list of its options under it; Enter on an
      option picks it and closes the list, the dialog's cursor staying on
      that line (Permission, Model, Effort, then the buttons).
    - **The change:** Enter picking an option moves the cursor on to the
      next line (Permission to Model, Model to Effort, Effort to the
      buttons, on Ask Now), as filling the dialog goes; ← → setting a value
      in place, and Esc closing the list, stay as they are. In every dialog
      built from the same lines (the send-back dialog's too), and in the web
      and StackED alike.
    - **To settle:** whether a line already set is skipped (Enter on
      Permission, the model set already, going on to Effort), and where the
      cursor goes from the last line (the first button, or the first that is
      not grayed).

17. **The version shown in the Configure screen and `stacked web`'s page**
    (2026-11-17: "Add stacked --version showing commit hash").
    - **Today:** `stacked --version` says the commit and its date
      (`stacked::VERSION`, read by `build.rs`), and the system's log is told
      it each time the editor opens (`src/syslog.rs`). The commit's date is
      used, not the build's: two builds of one commit say the same.
    - **The change:** the Configure screen and `stacked web`'s page could
      show it too.
    - **To settle:** whether the Configure screen shows it.

18. **A comment written in a review: sent back, or saved for later**
    (2026-11-17: "In review, when I open a comment, I should be able to
    toggle between "send back" or "save". So I can reused them later
    without sending to agent.").
    - **Today** (`docs/ai/what-the-agent-brings-back-waits-for-your-review.md`):
      whatever you write in the review of the agent's work goes back to the
      agent with that work: listed under `what you wrote, to send back`,
      and its presence makes the review a send-back (closing it refuses:
      "you wrote in its review: it is not accepted nor rejected, but sent
      back to the agent"). `Take it back` undoes it: a comment you opened
      is closed, one the ask was about put back as it was. There is no way
      to keep a comment written there as an ordinary comment, open, for
      later.
    - **The change:** each comment written in the review (opened there, or
      a turn of yours in a thread there) is marked `send back` or `save`,
      toggled on its line in the review's list (Space's menu, and Enter's
      or a click's as the list's other marks are); `send back` as today;
      `save`: it stays an ordinary open comment, on its line, not sent with
      the work, so the review can be accepted or rejected with it, and it
      is asked about later as any comment. The list shows the two apart
      (`what you wrote, to send back` and `what you wrote, saved`).
    - **To settle:** the default when a comment is written (send back, as
      today); a saved comment on a patch the work adds, which the stack
      holds only once the work is accepted (closed with the patch if the
      work is rejected, as To build 15 would); a saved answer to the
      agent's reply (it goes into the thread with the reply once accepted,
      without asking again); and whether `Take it back` stays beside the
      toggle.

19. **Every turn records the stack it was written on, and the agent is told**
    (2026-11-17: "replies should record on which version of the stack they
    were made. No need to display to the user for now. I think it's worth
    passing that info to the agent.").
    - **Today:** an agent's turn records the stack it was asked on in its
      fence (```` ````agent answer model … stack 41640 ````), which the
      thread's heading reads (`agent(max), on the stack 2 edits ago:`,
      `docs/ai/asking-the-agent.md`). A turn of yours, a reviewer's reply
      pulled from Phabricator, and an answer to an agent's reply record
      nothing: the agent cannot tell that a turn was written on an older
      version of the stack than the one it works on.
    - **The change:** every turn written records the stack it was written
      on (its rev, as the agent's turns do, in the turn's fence): yours,
      written in the editor, in a review, from the command line; a
      reviewer's pulled reply (the stack the pull was made on, or the
      revision's diff it was written against, if Phabricator says it).
      Nothing new is shown in the editor. The agent's prompt says it of
      each turn of the transcript where it differs from the stack the agent
      works on, by the exact rev, so that the agent can read that stack
      with stacked's commands (2026-11-17: "Shouldn't we give exact stack
      version numbers? So the agent can use the numbers with stacked
      subcommands?"): `you, on @52164, 3 edits ago:`, `you, on @52164,
      another version of the stack:` (the count along the tree of edits, as
      the heading counts, kept beside the rev), the prompt saying once that
      `stacked export NAME --rev N` prints the stack at rev N and `stacked
      show NAME P --rev N` a patch of it. The agent's own turns are told the
      same way, from the rev their fence already holds.
    - **To settle:** a turn edited later (the stack it was first written on,
      or the edit's); turns written before this (nothing recorded: said as
      nothing). Every kind of ask may already run `export` and `show` with
      `--rev`.

21. **Comments on any commit of HEAD** (2026-11-17, the "later" of the
    comments on HEAD's commit, built since): a comment on any commit of
    HEAD, not only HEAD's own, anchored to that commit's hash as HEAD's is
    (`diff::commit_key`): its `○` rows, and the commits that are its
    patches, from the lines of HEAD's interdiff that are theirs.

22. **HEAD's interdiff: the choices taken as it was built** (a84cd86,
    2026-11-17: "Backlog the choice to make"). Each as built, to keep or
    change:
    - **Enter and a second click on HEAD's line** go into the middle; HEAD's
      menu is on Space alone (`Move HEAD…`, `Comment on this commit…`).
    - **A commit HEAD alone has, matched to a patch:** by a commit recorded
      as a version of that patch, else by the same title, else counted as
      added. The title is a guess: two commits titled alike, or a patch
      retitled, could pair a commit with the wrong patch. To settle: keep
      the title, or match only by what is recorded and by code.
    - **At most 50 of HEAD's own commits** are read, a line saying how many
      more there are. To settle: the limit, and whether it is a setting.
    - **`Comment on this commit…`** writes under the header of HEAD's
      interdiff, not under HEAD's line in the patches pane.
    - **In the views of the change** (Compare: the code), a comment is
      anchored to the nearest line of the interdiff, as the other interdiff
      screens map the change's lines to it.
    - **The commit's standing told to the agent** is worked out in the
      stack's repository (`s.repo`), not in the checkout stacked runs in.
    - **An older gap kept:** `look_at_head` asked while a look at HEAD is
      under way gets that look's result, not a fresh one; the tests settle
      first. To settle: whether a look asked meanwhile starts another once
      that one ends.

23. **Bug: closing a comment closes, with it, one an agent is answering**
    (2026-11-17, found on the user's bug-2084854: run
    1794929850679-10510-651 landed "the agent brought nothing back").
    - **What happened:** an answer-only ask about comment
      `agent:1793790992788-57923-8:0` (patch 21, `xpcom/docs/logging.md`)
      was running. At 16:38:06 the user closed the stack comment
      `s1793790992486-57923-6`, whose answer had opened `:0` on 11-04;
      closing an asking comment closes the comments its answer opened
      ("closes it and them"), so `:0` was closed too. The agent landed at
      16:38:16 with a reply; every comment it was asked about being closed,
      its reply was not held, and it said nothing came back. A comment an
      agent works on is locked (its Reply and edits wait for the agent),
      but closing it through the comment that opened it went past that.
    - **The fix:** closing an asking comment closes the comments its
      answer opened but those an agent is working on: they stay open,
      locked, and the status line says why (`1 comment the agent is
      answering stays open`). Check every other path that closes comments
      in bulk (a review's closing, the closing related comments, a pull)
      for the same gap.
    - **To settle:** that, or refusing the close until the agent lands.

24. **An agent's answer given twice, the last one empty** (2026-11-17,
    found on the user's bug-2084854: run 1794929716980-10510-645 landed
    "the agent brought nothing back").
    - **What happened:** the agent called `StructuredOutput` with a full
      reply to `c1`, then, with nothing between, again with
      `{"replies": {}}`; claude's result is the last call, so stacked read
      nothing. The reply is only in the run's transcript (`Runs…`).
    - **The fix:** when the last answer an agent hands over is empty and an
      earlier one of the same run held replies (or comments it opened),
      stacked takes the earlier one, and the run's summary says so (`the
      agent's last answer was empty: its answer before it is taken`).
      Only an empty last answer is passed over, never one that differs.
    - **To settle:** whether the agent's prompt should also say to hand
      its answer over once.

25. **Questions left open on what was merged, 2026-11-12 to 2026-11-17:**
    - **The review's arrow keys past the end** (e03460a, one scroll for the
      middle and the review's pane): the wheel over the review's part view
      now stops with the last line on the bottom line, as in the middle,
      but ↓ there still goes on until the last line is at the top of the
      pane (`scroll.min(view.len() - 1)` kept for the arrows). To settle:
      the arrows stop at the bottom line too, or stay.
    - **The submit review's Esc menu** (5ea689a): with code to show, it has
      `Accept sending to Phabricator`, `Reject sending to Phabricator`,
      `Go back`, then a separator and `The view of the code…`. To settle:
      exactly the three items, the view of the code reached otherwise
      (`1`), or as it is.
    - **`stacked config --unset demo.seen`** (7fda1d2, the tour removed)
      leaves an empty `[demo]` header in the settings file. To settle:
      remove the header too, or leave it.
    - **A blank diff or interdiff** (2026-11-12: "Instead of showing a blank
      content, put a message to explain that the content is being
      generated. For diff and interdiff."): diffs and interdiffs are
      computed as they are drawn; only the views of the change (Compare:
      the code) read their files away from the screen, and they say so
      (`Reading the files of both versions…`). Where the user saw a blank
      one is not known yet (the middle, the review's pane, an interdiff
      screen, the web or StackED alone): find it first, then say what is
      being worked out there, or fix what draws nothing.

27. **Closing a review goes back to the main view at once, the close made
    away from the screen** (2026-11-19: "I've also notice delays when
    closing a review." … "Could close bring me back directly to main
    view?").
    - **Today:** the close is made on the screen's thread
      (`review_closed`, `src/tui/reviewing.rs`): `Db::edit` around
      `held::close`, under the database's exclusive lock, then HEAD
      following the stack, the try push started, the bug's form, the build
      stopped; the review is left only after. Two waits come of it. While a
      job lands, the close waits for the landing to give the lock back
      (seconds on Firefox: d723ab4 keeps the screen's reads from waiting on
      it, but a write must). And accepting a change runs git inside the
      close: replayed on three closes of bug-2094031's stack, 280 to 500 ms
      and 11 git runs in `held::close`, against about 50 ms in all for an
      answer's review, which runs no git. A change accepted in part is
      checked away from the screen first (`check_closing`), the review
      staying open meanwhile; closing from the banner (`reject_work`) keeps
      the main screen.
    - **The change:** close leaves the review for the main view as it is
      pressed, the status line saying the review is closing. What the close
      needs of the screen is worked out there (the change taken, HEAD to
      follow, the try push's tasks and the check of its base, the bug's
      draft, the builds to stop); then, on another thread, the check of the
      stack the operations accepted leave, when it takes the change in part,
      and the write, as one job. What follows a close is done as it lands.
      The in-flight closes are a list (`bg.closing`, today one check, which
      another close replaces), and `settle` waits for them; a review being
      closed does not open again, nor close again from the banner, until it
      lands. Refused or failed, nothing changes: the status line says why,
      the marks are saved (`held::save`, as Save does) for the review in
      the banner to go on from them, and a close refused for patches that
      should not change asks in the dialog over the main view, then closes
      again once accept is typed.
    - **To settle:** whether the banner shows a review being closed (its
      line marked, or left out until it lands); whether a failed close
      brings the review back open rather than leaving it in the banner;
      whether the try push's base check, which runs git, moves off the
      screen too, the review then not staying open for it; and the tests:
      about 110 in `tests/tui.rs` close a review from its menu and check
      what it did at once, and each would wait for the close to land
      (`settle`).

28. **Four tests that fail on macOS** (2026-11-19: "Backlog the four
    failing tests too"). Seen while checking d723ab4: they fail as well on
    1f22c32 and before, with the features `web,moz-phab,try-push`, on the
    Mac. Not yet run on Linux.
    - **In `tests/cli.rs`:**
      `a_command_that_changes_a_patch_that_should_not_change_asks_on_a_terminal_and_refuses_off_one`
      (line 5985) and
      `the_agent_s_work_on_a_patch_under_one_that_should_not_change_is_taken_with_no_one_asked_and_its_work_on_that_patch_asks`
      (line 6048). What the terminal shows comes back empty (`""`), even
      the line saying why nothing changed. `stacked_on_terminal` gives the
      child a pty from `openpty` as its stdin and stderr, and reads the
      master side only after the child exited. The likely cause: on macOS,
      once the last copy of the slave side is closed, a read of the master
      fails (EIO) and what was written there is lost, where Linux still
      gives it. If so, the fix is to read the master on another thread while
      the child runs.
    - **In `tests/tui.rs`:**
      `the_stacked_button_opens_configure_which_shows_each_setting_in_each_file_and_in_effect`
      (line 31153) and
      `configure_writes_through_set_refuses_in_its_words_and_takes_out`
      (line 31232). The local settings file comes back as
      `/private/var/folders/…/src/.stacked/local.toml` where the test
      expects `/var/folders/…`: on macOS, `/var` is a link to
      `/private/var`, and the checkout's path is resolved (as git gives
      it) while the test builds the expected path from the temporary
      folder as named.
    - **To settle:** for the pty tests, whether that is the cause (a read
      while the child runs shows it); for Configure, whether the screen
      should say the path as the checkout was named, or the tests should
      compare resolved paths (`canonicalize` both); and whether the macOS
      gate of `docs/ai/lessons.md` should run every suite, so that tests
      failing only on the Mac are seen when they start.

29. **A stopped fsmonitor daemon hangs stacked's git for ever** (2026-11-23:
    "backlog the fsmonitor issue"). Seen on 2026-11-20: stacked froze on the
    database of `bug/2095570` and would not take Ctrl-C.
    - **What was found:** the repository has `core.fsmonitor=true`. The
      daemon of the checkout `worktrees/2095570` had been stopped (state
      `T`) for 2h15m, likely by a Ctrl-Z in the terminal (ttys009) of the
      job that started it, as it kept that job's process group. A stopped
      daemon still takes connections on its socket but never answers. A
      `land` held the launch lock while `check::Index::new` ran
      `git update-index -z --index-info` on its scratch index
      (`src/check.rs`). That git read its index, asked the daemon what
      changed (`refresh_fsmonitor`), and waited for the answer for ever.
      Everything waiting for the launch lock waited with it: a second
      `land`, the editor's `land_orphans` thread, and the editor's quit
      (`App::leave` → `ask::forget`). `kill -CONT` on the daemon let it
      answer, and all of them went on and exited.
    - **The fix:** stacked's git runs do not ask the daemon:
      `-c core.fsmonitor=false` in `git_env` (`src/git.rs`), beside
      `GIT_OPTIONAL_LOCKS=0`.
    - **To settle:** only the runs on a scratch index (`git_env` given an
      `env`), where the daemon's answer is of no use, as the daemon watches
      the checkout and not that index; or every run, which covers
      `git status` and the rest in the checkouts too, but makes those
      slower in a tree the size of Firefox's.

30. **Quitting the editor waits for the launch lock, and Ctrl-C cannot
    stop it** (2026-11-23: "backlog it"). Seen in the freeze of item 29.
    - **What was found:** on `q`, `tui::run` calls `app.leave()` before
      the terminal is given back (`src/tui.rs`, `Effect::Quit`).
      `App::leave` calls `ask::forget`, which takes the launch lock
      (`launch_lock`, a blocking `flock`) to remove the worktrees made
      ahead. While another process holds the lock, the editor waits
      without limit. Its last screen stays drawn, and the terminal stays in
      raw mode, so Ctrl-C is a key that nothing reads, not a SIGINT.
    - **The fix:** at quit, `forget` takes the launch lock only if it is
      free at once (`LOCK_NB`), and otherwise leaves the worktrees for a
      later run to remove. The terminal is given back before `leave`, so
      that a wait that is left can be stopped with Ctrl-C.
    - **To settle:** whether a quit that skips the removal says so on
      stderr, and whether other waits on the launch lock on the editor's
      main thread should give up the same way.

31. **Control how many times a try push runs each task** (2026-11-24:
    "Then Ask agent try push feature. How could we control the number of
    repeat?", then "backlog it").
    - **Today:** only the comment's own words set it. Asked for repeated
      runs, the agent answers `"rebuild": N`, kept within 2 to 20
      (`REBUILDS`, `src/try_push.rs`), and pushed as mach's `--rebuild N`.
      The review shows it on the heading (`tasks to push to try · each runs
      10 times`, `src/tui/reviewing.rs`), and nothing there changes it.
      `--rebuild` is one number for the whole push, not one per task.
    - **What was found:** a follow-up asked from the review cannot lower
      the count, nor go back to one run. When its selection comes into the
      same review, the counts are merged with `h.rebuild =
      h.rebuild.max(brought.rebuild)` (`src/held.rs`), so "run them only 3
      times" after 10 still pushes 10.
    - **Proposal:**
      - (a) In the review, a Space item on the `tasks to push to try`
        heading, `Change how many times each task runs…`, opens a dialog
        for 1 to 20, 1 being no rebuild. Your number replaces the agent's,
        and the question before closing (more than the 1,000 tasks mach
        pushes without asking, each counted as many times as it runs)
        counts with it.
      - (b) A follow-up's count replaces the earlier one in place of the
        larger of the two; a follow-up that gives none keeps the earlier
        one.
      - (c) Perhaps: in the `Ask agent…` dialog for a try push, a field,
        the agent decides or a fixed N, the agent told N and not choosing.
    - **To settle:** (a) with (b), as proposed, or (c) as well; and
      whether a count of yours set in the review holds over a later
      follow-up's.

32. **Open a link written in the code** (2026-11-25: "Plan. When there is
    a link in code, the menu offers \"Open <LINK>\".").
    - **Today:** only a line of a commit message (`message_lines_here`,
      `src/tui.rs`) and the prose of a comment (`comment_line_here`) have
      their links in the menu, `Open … in your browser` (`link_item`), read
      by `links::of_line` (`src/links.rs`). On a line of the diff, the menu
      has `Comment on this line` and `Edit … here in $EDITOR`, no link; `o`
      does nothing there, and a line of a code block in a comment has none
      either.
    - **Proposal:**
      - (a) The line of code the cursor is on, as written: `Kind::Ctx`,
        `Add` or `Del`, its line of the patch's diff by `diff_at`, its sign
        left out, so that a line folded on screen is read whole, not by the
        row. Wherever a cursor is on one: in the middle, commenting or
        reading; in the review, a patch looked at closer; and in the stack
        diff of the review and of History…, a line of the code part of an
        interdiff (`message_line_of` reads only the message part; its two
        signs left out).
      - (b) Its links by `links::of_line`, as for a message: web links,
        markdown's, and, with moz-phab, `Bug 1234567` written in a comment
        of the code; in the menu alone, after `Comment on this line`, before
        the `Edit …` ones, by `link_item`. No key: `o` stays a message's,
        so the code's links are not in `links_here`, which `o`, the bottom
        bar's `o: open the link` and `?` read, but in a list of their own
        that only the menu reads; nothing said of `o` on a line of code.
      - (c) Tests in `tests/tui.rs`: a web link on an added line, a bug on a
        removed one, a link folded over two rows, and one in an interdiff's
        code, each in the menu, and `o` there doing nothing; the docs,
        `docs/ai/the-editor.md` where it lists where links open, and
        `in-a-browser.md` if the browser's menu differs.
    - **To settle:** whether bugs count in code, or only web links (a
      `b=123` in code could be anything); and whether a code block in a
      comment's text gets them too.

33. **Comments on lines in no hunk of a file the patch touches**
    (2026-11-27: "I need to put comments on lines outside hunks", then
    "Can we be consistent with how hunks are displayed? Because there is no
    +green/-red, user can derive that it's not a real hunk."; the half of
    Parked 1 on files the patch touches, in a patch's own view).
    - **Today:** a comment goes only on a line of the patch's diff, keyed
      by `diff::line_key` (mode, path, sign, the line's ordinal among the
      same lines **of that file's diff**, its content's hash). With each
      file whole (`3`), the lines in no hunk show dim, and Enter or the
      menu on one says `line N of PATH is in no hunk of this patch: no
      comment goes on it` (`src/tui.rs:6767`).
    - **Proposal:**
      - (a) **Writing one:** with each file whole, Enter or `Comment on this
        line` on a dim line writes a comment on it, as on any line.
      - (b) **Its hunk:** with the hunks shown, a comment on a line in no
        hunk brings a hunk of its own, drawn as any hunk: a header
        `@@ -OLD,N +NEW,N @@ CONTEXT`, at most 3 lines of context above,
        the line the comment is on, at most 3 below. It has only context
        lines, no `+` and no `-`, so nothing on it reads as changed. The
        numbers are counted as git counts them: the old side shifted by
        what the hunks before it add and remove. The text after `@@` is
        found by git's default rule (the nearest line above that begins
        with a letter, `_` or `$`), or as self-review-rs finds it, if it
        does. It sits among the real hunks by its line. Fewer lines at the
        top or bottom of the file, as git; a comment hunk whose context
        meets or overlaps a real hunk joins it, the line a context line of
        that hunk, and two comments within 7 lines of each other share one
        hunk. It has nothing to read and no reviewed mark, and it shows
        only while an open comment is on it: when its comment closes, it
        goes.
      - (c) **Its key:** one of its own, so that no key of the diff moves:
        mode, path, `=`, the line's ordinal among the same lines **of the
        whole file** as the patch leaves it (its old side for a file it
        deletes), its content's hash. Counted into the diff's ordinals, a
        new line would move the key of every comment on a later line alike.
        A context line of a real hunk answers to its file key as well, so
        that a comment stays on its line when a later version's hunk grows
        over it or shrinks off it.
      - (d) **Following edits:** the comment keeps its place as long as the
        patch's new version has the line in that file, the same content,
        the same ordinal; a version that no longer touches the file leaves
        it without a place, as To build 15 says of such comments.
        `follow_lines` moves it to another patch only when its own patch
        loses the line, as now.
      - (e) **Display only:** the patch's diff, its commit, an export, a
        try push and a submit never have these hunks; `stacked show` stays
        git's diff. The agent's prompt gives the comment with its hunk
        quoted as drawn, the file and the line's number in the patch's
        version.
      - (f) In the terminal, StackED and the browser alike; in a patch's
        own view only, commenting and reading. The stack diff and the
        review stay as they are (Parked 1).
      - (g) **Long files do not offer it** (2026-11-27: "Long files don't
        offer it"): a file shown as its hunks because it is too long to
        show whole (`whole::MOST_LINES`, `MOST_IN_PATCH`) has no dim lines,
        so no comment goes on a line in no hunk of it, by you or by the
        agent.
      - (h) **The agent may open comments on them** (2026-11-27: "agent may
        open comments"): a comment of its own, in an answer, on a line in
        no hunk of a file the patch touches, quoting the line as it quotes
        any (`file`, `line`, `side`). `ask::opened_notes` looks it up with
        `view::find_line` in the diff's lines alone (`note_lines`): it
        looks in the file's other lines too, read as `whole.rs` reads them
        (`check::versions`, as the answer is filed, not on the screen's
        thread), a line of the diff first when both have the text, and the
        comment takes the file key of (c). The prompt says so where it
        says the agent may open comments on lines of the patch. A quote
        found nowhere, or only in a long file's lines in no hunk, goes on
        the patch's title line, as a quote found nowhere does today.
      - (i) Tests in `tests/tui.rs`: a comment written on a dim line, its
        hunk's header and context with the hunks shown, one near the top
        of a file, one joining a real hunk, two sharing a hunk, a later
        version whose hunk grows over the line, a long file with no dim
        line to write on, an agent's comment quoting a line in no hunk;
        the docs, `docs/ai/writing-comments.md` and `the-editor.md` where
        Enter on a line in no hunk is described, `asking-the-agent.md`
        where the agent's own comments are.

## Parked

1. **Comments outside the patch:** on files the patch does not touch; and,
   in the stack diff and the review, on lines in no hunk (2026-11-27: "park
   stack diff and the review"). Lines in no hunk of a file the patch
   touches, in a patch's own view, are To build 33.

2. **Reducing the agent's token use** (2026-11-03: "What can we do to reduce
   token usage in stacked? Discuss only." then "Park it for later").
   - **Measured** on one database over 22 to 30 October: 187 runs cost $113
     (changes 82 runs, $64, median 15 turns; answers 104 runs, $49, median
     7.5 turns). Cache reads dominate (163M): every turn re-sends the
     conversation, 70 to 90 thousand tokens a turn. The first turn is about
     30,000 tokens: claude's instructions, 28 to 34 tools, the checkout's MCP
     servers, CLAUDE.md/AGENTS.md. Read back most: `stacked show` 971 KB in
     215 calls, `git show` 961 KB, `Read` 905 KB, `git log` 572 KB. 474
     refused calls cost about a turn each.
   - **Levers, ranked:** fewer refusals (one plain command per call,
     stacked's commands in the form their rules allow); the essentials in the
     prompt (the patch or hunk, the thread, the stack's list); focused
     stacked output (`--stat`, `--file`); a smaller fixed context (only the
     tools and MCP servers an ask needs); a cheaper model per kind of ask;
     cost shown beside the effort; one session across rounds; batching
     related comments. The first four first.

3. **The pid reuse gap** (2026-11-03: "Park the 'Fix the pid reuse gap'").
   A run's process is judged alive by its pid alone (`ask::alive`). If it
   dies while no front end runs and the system gives its pid to another
   process first, the run looks alive: a pull holds its stack with no way to
   drop it, an ask or a lint job looks running. The fix: store the process's
   start time with its pid and judge it alive only if both match (macOS
   `proc_pidinfo`, Linux `/proc/PID/stat` field 22).

4. **Colours of a suggested edit's diff in a thread** (2026-11-03: "Park the
   preview for later"). A pulled suggestion is a ```diff block in its
   comment, its `-` and `+` lines drawn in the code's one colour. The offer:
   the diff view's removed and added colours, previewed first with a script
   run in the user's own terminal.

5. **Esc without the keyboard, in the mouse workflow** (2026-11-04: "For
   mouse workflow, we are missing something to avoid pressing ESC", then
   "Park the ESC issue with mouse flow."). In stacked web and StackED,
   leaving a full screen (History, Runs, Versions, a review, an interdiff
   screen, `?`) needs the key. The options: the bottom line's key hints
   become buttons, a click pressing that key (recommended); the mouse's back
   button as Esc, as a complement; a "‹ Back" button at the left of the top
   bar (now `< stacked >` sits there).

6. **The reconnecting tab's two edge cases** (2026-11-04: "Park the two
   reconnect edge cases"). stacked web quits once a page said it goes (the
   `pagehide` beacon) at least 2 s ago, no events stream came since, none is
   open, and one ever was (`src/web.rs`).
   - A tab dropped silently (the laptop slept), then another closed, quits,
     though the first would come back. Fix: a stream that ends without the
     beacon counts as a tab that may come back.
   - A reload slower than 2 s quits: only the new page's events stream
     cancels the beacon, not the page and its wasm, which come first. Fix:
     any request with the token cancels it.

7. **The openpty close-on-exec race** (2026-11-04: "Park the openpty
   close-on-exec race"). `open()` in `src/pty.rs` calls `libc::openpty`, then
   sets `FD_CLOEXEC`; another thread spawning a process between the two
   leaves it the pseudo-terminal's descriptors until it exits. Small: the
   editor is still hung up on by signals and its exit found by `try_wait`.
   Ways out: `posix_openpt` with `O_CLOEXEC` (macOS may refuse it there); one
   process-wide lock around `openpty` and every spawn; `posix_spawn` with
   `POSIX_SPAWN_CLOEXEC_DEFAULT` (macOS only).

8. **The pull from Phabricator puts unwanted sections in the message**
   (2026-11-06: "Import from phabricator adds sections in the message bedy
   that we don't want: "Summuray, Test Plan, Reviewers, Subscribers, Bug
   #:""). None of those words is in stacked's source, so they come from what
   Phabricator returns, its commit-message template, not the message
   moz-phab sent (`local:commits` holds that one). To build: find which call
   the pull takes the message from; take the title, the summary and the
   `Differential Revision:` trailer only, or `local:commits`' message; a test
   with a stored template-shaped answer.

9. **No submit for a revision you did not author** (2026-11-06: "Do not
   offer "Submit to Phabricator" when user is not the author."). The submit
   item (`submit_item`, in the shared `phab_items`,
   `src/tui/phab_menus.rs`) absent when the revision's author is not the
   user. Needs the author's PHID stored with the revision's state (from the
   fetch and pull searches) and the user's own (`user.whoami`, read once and
   stored, never at Send). To settle: absent ("do not offer") or grayed with
   why; a patch with no revision yet is always offered.

10. **The import from Phabricator should pull comments too** (2026-11-06:
    "Import from phabricator should pull comments too."). Against the spec:
    `docs/ai/phabricator.md` says a pull into an empty stack, and
    `stacked moz-phab import`, bring the comments with the patches. So an
    import that brought none is a bug, or brings only some kinds (inline or
    general, done ones). To build: which revision and which comments were
    missing; reproduce on a copy of the database with stored answers.

11. **Agents give back their edits as operations** (2026-11-09 and
    2026-11-10: "Maybe we need new ways of returning edits from jobs? stack
    | [interdiff|split|squash]"; built, then reverted: "Park the idea and
    our findings"). The work is kept on branch `edit-ops` (9a53daf), not
    on dev.
    - **Why we want it:** an agent's change gives back the stack as
      commits, and stacked infers each patch's operation by change id
      (`ops::plan_checked`, `src/operations.rs`). So a split shows as
      `modify` + `add`, a squash as `modify` + `remove`: the review shows no
      intent, accepting half of a split loses code or does not apply, and
      comments follow by content keys alone, which picks the wrong patch
      for a line both pieces share or for one of two identical lines. Told
      what the agent did, stacked could check it exactly (a split's pieces
      add up to the patch, a squash to its patches, nothing else moved),
      show one part per operation (`split 3 into 3 and 4`), and move
      comments with the hunks the operations name.
    - **What was built:** the agents' change asks (change patch, change
      stack, experiment) gave back `[interdiff | reword | split | squash |
      hunks | move | add | remove | base]` in their answer (`interdiff`
      code only, `reword` the message, `hunks N -> M` hunks moved between
      patches, `base` a rebase, a conflicting patch followed by its
      interdiff). stacked made the new stack from the list alone, checked
      each operation, refused the whole list at the first that did not
      hold, reviewed one part per operation, and moved comments with them.
      Tools that are not agents (edits by hand, lint, reconcile, pulls,
      import) kept giving back a stack.
    - **Why it failed:** the operations carried their diffs as text in the
      agent's answer, so the agent had to write the diffs itself. On the
      user's stack (bug-2084854, run 1794299968297-92202-5) the agent
      worked as before in its worktree (edits, a rebase of 30 patches, a
      conflict resolved in patch 32), then copied the diffs into its
      answer: 80 turns, 97k tokens out (65k thinking), 5.8M cached tokens
      read, 8.5 minutes, where the change before took 13 turns, 3.7k
      tokens and 55 seconds. Seeing 600 lines to reproduce, it reversed its
      own work into smaller diffs and retyped them; the interdiff of patch
      19 had hunk headers that did not count their lines (`@@ -668,9
      +664,9 @@` over 10 and 10), git refused it as corrupt, and nothing was
      kept. Models copy diffs badly and at great cost; git makes them
      exactly and for nothing.
    - **What we could do next:**
      - Operations that name the worktree's commits, never diff text
        (`interdiff 19: A -> B`, `add at 33: C`, `split 5: D, E`): stacked
        runs `git diff` itself, the answer stays a few lines.
      - Or nothing new from the agent: stacked infers split, squash and
        moved hunks from the stack it gives back, where the pieces add up
        exactly, and falls back to today's operations otherwise.
      - Either way, a command the agent runs before it answers (say
        `stacked check-ops`) that checks its answer, so a bad one is fixed
        within the run, not refused after it.
      - stacked rebasing the patches above a changed patch itself, which
        cost the agent much of this run even before any diff was written.
      - To settle: which of the first two; what of `edit-ops` to keep (its
        checks, its review parts, comments following hunks); and its
        choices then (a split piece giving a diff where hunks cannot cut;
        an interdiff after a conflict read as the patch's whole new diff;
        hunks numbered as `git diff -U3` writes a patch an earlier
        operation made).


13. **Undo and redo through the review** (2026-11-12: "Undo/Redo could be a
    source of issue. I was thinking that undo/redo should also go through
    the review window."; "Just Park the idea.").
    - **Today** (`docs/ai/asking-the-agent.md`, `docs/ai/the-tree-of-edits.md`):
      undo, redo and picking a state from the tree or a version move the
      stack's head at once, no review. They are off, in the menus and on
      the command line, while something is about to change the stack or
      waits for review having changed it: an agent's change or experiment
      running or waiting for review, work sent back, a lint job, a pull
      from Phabricator from when it is asked until its review. They stay on
      while what only reads runs: an answer, a try push's selection, a bug
      draft (each goes on on the stack as it was, its heading then saying
      `on the stack 2 edits ago` or `on another version of the stack`), a
      build and test (its findings saying which stack they tested), a
      submit's read, HEAD's check, Phabricator's fetches.
    - **Where it could go wrong:** a long build and test whose results land
      for a stack undone meanwhile; a submit's Send writing a version the
      stack has just left (to check: whether Send takes the stack under the
      lock and refuses once it moved); answers landing on another version;
      an undo leaving out patches whose open comments then go out of sight
      silently (Parked 12); a patch that should not change (Accepted,
      Landed) changed by an undo, which today is asked about as any write
      (`Db::guard`).
    - **The idea:** an undo, a redo, or a state picked from the tree is an
      edit that lands for review as an edit by hand does: its review shows
      the stack diff from the stack as it is to the one it goes to, as
      operations accepted or rejected (`operations.rs`), with what it
      leaves behind said (the asks running on the stack as it is, the
      comments of patches it leaves out, the patches that should not
      change), and only closing it moves the head.
    - **To settle:** whether it queues as an edit does (waiting for a
      running change, chained or not), so undo is never refused but waits;
      whether a plain undo with nothing at stake (no ask, no comment, no
      protected patch touched) still goes through a review, or applies at
      once as today; what `stacked undo` and `stacked redo` do on the
      command line (land for review, `--accept` to close at once); and
      whether accepting part of an undo makes sense.

14. **The trackpad's momentum scrolls what it was not turned over**
    (2026-11-25: "When we switch between UI elements (pane, menu), the
    scroll continues. I guess there is nothing to fix because this is how
    OSX sends the scrolling events from the trackpad?" then "Park it").
    - **Found:** after a swipe, macOS sends a second or two of momentum,
      flagged as such, but none of the front ends sees the flag: a terminal
      sends every scroll event as ↑ or ↓ (its alternate scroll mode),
      egui 0.33's `Event::MouseWheel` drops the phase winit reads, and a
      browser's `WheelEvent` has none. Each turn scrolls what is under the
      mouse then (`App::wheel`), so the momentum goes on into the pane the
      mouse drifts over, or a menu opened meanwhile; in a terminal, the ↓
      it sends move a menu's pick, which Enter then takes. Native macOS
      views and browsers latch a gesture to the view it began over, and
      what opens after it gets none of it.
    - **The proposal,** from timing alone, for StackED and the browser:
      turns less than about 200 ms apart are one burst, which scrolls the
      place it began over (latching); a key, a click, or a menu, pane or
      screen opened ends the burst, the turns after it dropped until a
      pause, or until they grow rather than fade, as a new swipe does and
      momentum never does.
    - **The terminal,** whose wheel is keys like any other: crossterm's
      mouse capture, for the wheel's own events and where the mouse is,
      the same code then as StackED's, at the cost of the terminal's own
      selection (Option- or Shift-drag) and of clicks; or left as it is.
      macOS can scroll without momentum (System Settings → Accessibility
      → Pointer Control → Trackpad Options).
    - **To settle:** mouse capture in the terminal, or not.
