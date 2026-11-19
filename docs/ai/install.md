# Install

```sh
rustup target add wasm32-unknown-unknown
cargo install --git https://github.com/carverdamien/stacked
```

or, in a clone of this repository, `cargo install --path .`; or run it in
place with `target/release/stacked` after `cargo build --release`. It needs
`git`, and an agent for asks (`claude`, unless the settings name another).

The four features below are on by default, so that a build has them all.
`--no-default-features` builds stacked with none of them, and `--features`
then names those to keep: `cargo install --path . --no-default-features
--features moz-phab`, for instance, builds stacked with Phabricator, but
without the editor in a browser, StackED or the try push.

The `web` feature adds the editor in a browser (`stacked web`, below). Its
browser half is compiled to wasm, with Rust's wasm32-unknown-unknown
target, which `rustup target add` installs (above). Without that target,
the build stops and says to add it, or to build stacked without `web`, as
`--no-default-features --features app,moz-phab,try-push` does.

The `moz-phab` feature adds Phabricator (below): a stack pulled from its
revisions, their new versions, parents and those stacked on top, and the
reviews, a new stack pulled from a revision, the latest of them fetched
and stored, and a patch submitted to it as work in progress, over Conduit with
the token moz-phab (or arc) keeps,
which `curl` calls, or moz-phab's own Python (`reviews.conduit`). With it, the reading mode
takes the trailer moz-phab writes in a message as an empty line, which
needs no reading (Reading). Built without it, stacked has none of it, but
reads a database that holds reviews pulled.

The `try-push` feature adds the try push of Firefox's CI (Try push,
below): a comment asked as a try push has the agent select the CI tasks it
asks for, each with why, and those tasks wait for your review, to accept,
reject or answer; those you accept are pushed to try with `./mach try
fuzzy`, its link a reply on the comment, and the push is followed on Lando
and Treeherder until its tasks are done, its summary a reply for your
review. Built without it, stacked has none
of it, but reads a database and a settings' file that a build with it
wrote: an ask of a try push is read as one to answer only, the try push's
list of tools is passed over, and so is what a push's run keeps (it reads
as a run of its own, `try-push`).

The `app` feature adds StackED, the editor in a window of its own
(`stacked app`, below). Its window is drawn by eframe (egui), on OpenGL,
its dialogs are rfd's, and its fonts are the system's, as fontdb finds
them: the build fetches them all, and on macOS and on Linux it needs
nothing more. `stacked app --bundle` then makes StackED an app of the
system's: StackED.app on macOS, for the Dock; elsewhere, a launcher among
the desktop's applications.

On Linux, StackED loads what it needs of the system only when it starts,
and a Linux desktop has all of it: X11's libraries or Wayland's,
xkbcommon's and OpenGL's (EGL or GLX), for its windows (eframe); D-Bus's
library and the desktop portal, for the Open and Save dialogs (rfd), else
zenity, which also shows the alerts; and DejaVu Sans Mono with DejaVu
Sans, for the text, else egui's own Hack. On a Debian or Ubuntu system
that lacks them, this installs them all:

```sh
sudo apt install libx11-xcb1 libxcursor1 libxi6 libxrandr2 libxkbcommon-x11-0 \
  libwayland-client0 libwayland-egl1 libegl1 libgl1 \
  libdbus-1-3 xdg-desktop-portal xdg-desktop-portal-gtk zenity fonts-dejavu-core
```

## Which build runs

`stacked --version` says the commit a build is built from, with its date,
e.g. `stacked 0.1.0 (f6494fe, 2026-11-10)`. The build reads both from git.
`+dirty` after the hash says that `src`, `web`, `build.rs`, `Cargo.toml`
or `Cargo.lock` had changes that were not committed. A build that git
cannot say anything about (from a tarball, or without git) says Cargo's
version alone.

Each time the editor opens, in a terminal, in a browser or in StackED,
stacked tells the system's log its version, where it opens, and the path
of the program that runs. A build that worked can then be found again, to
build and run it instead (`git checkout f6494fe`, then `cargo install
--path .`). stacked tells the log with `syslog(3)`, as a notice:

```sh
# macOS: the unified log (Console.app shows it too)
log show --last 7d --style compact --predicate 'process == "stacked" AND eventMessage BEGINSWITH "stacked "'
# Linux: journald, else the syslog daemon's files
journalctl -t stacked --since -7d
```

In zsh, `log` is a builtin of the shell, so type `/usr/bin/log` there.

## Completion in zsh

`stacked completions zsh` prints stacked's completion for zsh. Keep it
where zsh finds its functions:

```sh
mkdir -p ~/.zfunc && stacked completions zsh > ~/.zfunc/_stacked
# and in ~/.zshrc, before compinit runs: fpath=(~/.zfunc $fpath)
```

or have ~/.zshrc read it, once compinit has run: `source <(stacked
completions zsh)`. TAB then offers stacked's commands and their options,
each with what it does, the values an option lists (`--show`'s), files
where a file goes, and from the database (`-f`'s, else the one stacked
opens) its stacks, a stack's patches with their titles, its comments (to
reply to, or send) and the agent's runs. The function asks stacked each
time (`stacked __complete`), so it is never out of date with it.
