//! The calls of Conduit made by moz-phab's own Python, rather than by curl,
//! as `reviews.conduit = "moz-phab"` has them (`phab::Conduit`): each call
//! runs moz-phab's code for Conduit (`mozphab.conduit.ConduitAPI.call`), so
//! that Phabricator sees moz-phab's requests, its user agent and its
//! retries, where it turns curl's away. moz-phab works in a repository: the
//! calls run in a worktree of the stack's own, the first of its answer-only
//! worktrees (`.stacked/NAME/answer-only-agent`, `-2`…) that is free, taken
//! and locked for the fetch, the pull or the submit that makes them
//! (`take`), then given back. Nothing is written in it: moz-phab reads it.
//!
//! The token and the call's parameters are given on the standard input of
//! moz-phab's Python, never on its command line, as curl is given them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::db::{Db, RunState};
use crate::phab::Error;

/// What moz-phab's Python runs for one call, with `-I`, so that nothing of
/// the worktree it runs in (a checkout's own `.py` files) is imported in
/// the place of moz-phab's. It reads the call on its standard input,
/// `{"api", "token", "method", "params"}`, and writes on its standard
/// output what came of it: `{"result"}`; `{"conduit"}`, the error Conduit
/// gave; `{"status"}`, a status of HTTP that is an error; `{"json"}`, a
/// page that is not JSON; or `{"said"}`, anything else that went wrong.
/// The repository is moz-phab's Git of the worktree it runs in, its API
/// the one stacked found for the revision's link.
pub const HELPER: &str = r#"import json, os, re, sys
def answer(v):
    sys.stdout.write(json.dumps(v))
    sys.stdout.flush()
    sys.exit(0)
try:
    asked = json.load(sys.stdin)
    from mozphab.conduit import ConduitAPI, ConduitAPIError
    from mozphab.git import Git
except Exception as e:
    answer({"said": "moz-phab's code for Conduit could not be loaded: %s: %s" % (type(e).__name__, e)})
try:
    repo = Git(os.getcwd())
except Exception as e:
    answer({"said": "moz-phab finds no repository it can use in %s: %s" % (os.getcwd(), e)})
repo.api_url = asked["api"]
conduit = ConduitAPI()
conduit.set_repo(repo)
try:
    result = conduit.call(asked["method"], asked["params"], api_token=asked["token"])
except ConduitAPIError as e:
    answer({"conduit": str(e).removeprefix("Phabricator Error: ")})
except ValueError:
    answer({"json": True})
except Exception as e:
    m = re.match(r"HTTP (\d+) from ", str(e))
    answer({"status": int(m.group(1))} if m else {"said": "%s: %s" % (type(e).__name__, e)})
answer({"result": result})
"#;

/// Conduit's method `method` called at `api` with `params` and the token
/// `token`, by `python`, moz-phab's Python, in worktree `at` (`HELPER`).
/// Its `result`; or what went wrong, said as curl's calls say it
/// (`phab::request`): Phabricator turning this machine away (HTTP 429), as
/// such; another status, a page that is not JSON, or the error Conduit
/// gives; or moz-phab's Python failing, with what it said.
pub fn call(
    python: &Path,
    at: &Path,
    api: &str,
    token: &str,
    method: &str,
    params: Value,
) -> Result<Value, Error> {
    let mut c = Command::new(python);
    c.args(["-I", "-c", HELPER])
        .current_dir(at)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let failed = |e: std::io::Error| {
        Error::Said(format!(
            "{method}: moz-phab's Python, {}: {e}",
            python.display()
        ))
    };
    let mut child = c.spawn().map_err(failed)?;
    if let Some(mut input) = child.stdin.take() {
        let asked = json!({"api": api, "token": token, "method": method, "params": params});
        let _ = input.write_all(asked.to_string().as_bytes());
    }
    let out = child.wait_with_output().map_err(failed)?;
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        let said = String::from_utf8_lossy(&out.stderr);
        let last = said
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or("it said nothing");
        return Err(Error::Said(format!(
            "{method}: moz-phab's Python, {}, failed: {last}",
            python.display()
        )));
    };
    if let Some(r) = v.get("result") {
        return Ok(r.clone());
    }
    if let Some(s) = v.get("status").and_then(Value::as_u64) {
        return Err(match s {
            429 => Error::TurnedAway,
            s => Error::Said(format!("{method}: Phabricator answered HTTP {s}")),
        });
    }
    if v.get("json").is_some() {
        return Err(Error::Said(format!(
            "{method}: Phabricator answered with a page that is not JSON"
        )));
    }
    let said = v
        .get("conduit")
        .or(v.get("said"))
        .and_then(Value::as_str)
        .unwrap_or("moz-phab's Python said nothing of what went wrong");
    Err(Error::Said(format!("{method}: {said}")))
}

/// The Python that runs the moz-phab program `program` (a path, or a name
/// `PATH` finds), as its first lines say: the interpreter of a `#!` line
/// (the program `env` is given, when it is `env`); or, a `#!/bin/sh` line
/// followed by the line pip writes when the interpreter's path is too long
/// or holds a space (`'''exec' '/…/bin/python' "$0" "$@"`, as pipx installs
/// moz-phab), the one that line runs.
pub fn python(program: &Path) -> Result<PathBuf, String> {
    let found = match program.components().count() > 1 {
        true => Some(program.to_path_buf()),
        false => std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|d| d.join(program))
                .find(|p| p.is_file())
        }),
    };
    let Some(at) = found else {
        return Err(format!(
            "no {} on PATH: install moz-phab, or name it in reviews.moz_phab",
            program.display()
        ));
    };
    let mut head = vec![0; 4096];
    let n = std::fs::File::open(&at)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
        .map_err(|e| format!("{}: {e}", at.display()))?;
    let head = String::from_utf8_lossy(&head[..n]);
    interpreter(&head).ok_or(format!(
        "stacked cannot tell which Python runs {}: its first lines name none",
        at.display()
    ))
}

/// The interpreter the first lines of a script, `head`, name (`python`).
fn interpreter(head: &str) -> Option<PathBuf> {
    let mut lines = head.lines();
    let first = lines.next()?.strip_prefix("#!")?.trim();
    let mut words = first.split_whitespace();
    let program = words.next()?;
    if program == "/bin/sh" {
        let rest = lines.next()?.strip_prefix("'''exec' ")?;
        return match rest.strip_prefix('\'') {
            Some(quoted) => quoted.split_once('\'').map(|(p, _)| PathBuf::from(p)),
            None => rest.split_whitespace().next().map(PathBuf::from),
        };
    }
    if program.rsplit('/').next() == Some("env") {
        return words.find(|w| !w.starts_with('-')).map(PathBuf::from);
    }
    Some(PathBuf::from(program))
}

/// What holds a worktree taken for the calls of Conduit, in its lock: the
/// run of `stacked: run moz-phab, stack NAME, pid P started T`, as an edit
/// by hand's is `edit-by-hand`.
pub const HOLDER: &str = "moz-phab";

/// A worktree taken for the calls of Conduit (`take`), locked until it is
/// dropped.
pub struct Worktree {
    repo: PathBuf,
    pub at: PathBuf,
}

impl Drop for Worktree {
    fn drop(&mut self) {
        crate::worktree_lock::release(&self.repo, &self.at, HOLDER);
    }
}

/// The first of stack `stack`'s answer-only worktrees, in the database at
/// `db_path`, that git does not report as locked, whoever locked it (a
/// stale lock of stacked's given up), and that no running ask is in, taken
/// for the calls of Conduit: under the launch lock, as asks take theirs,
/// locked by this process (`HOLDER`) until it is dropped. One not there yet
/// is made, at the stack's base, as an answer's is. What it holds is left
/// as it is, an agent's work unfinished too: nothing is written in it.
pub fn take(db_path: &Path, stack: &str) -> Result<Worktree, String> {
    let db = Db::load(db_path).map_err(|e| e.0)?;
    let s = db.stack(stack).map_err(|e| e.0)?.clone();
    drop(db);
    let (repo, base) = crate::ops::base_of(&s).map_err(|e| e.0)?;
    let (cfg, _) = crate::config::of(&repo);
    let dir = crate::ask::agents_dir(&repo, cfg.agent.worktrees.as_deref()).map_err(|e| e.0)?;
    let _launching = crate::ask::launch_lock(db_path).map_err(|e| e.0)?;
    let listed = crate::ask::for_take(db_path, &repo, &|_| {}).map_err(|e| e.0)?;
    let db = Db::load(db_path).map_err(|e| e.0)?;
    let mut k = 1;
    loop {
        let at = crate::ask::slot(&dir, crate::ask::ANSWERING, k);
        k += 1;
        if !crate::worktree_lock::free(&listed, &repo, &at, &|_| {}) {
            continue;
        }
        // An ask a stacked of before started holds no lock of git's.
        let path = at.to_string_lossy();
        let busy = db
            .live_runs()
            .iter()
            .filter(|r| r.state == RunState::Started)
            .any(|r| crate::ask::info(r).and_then(|i| i.worktree).as_deref() == Some(&*path));
        if busy {
            continue;
        }
        if !at.join(".git").exists() {
            crate::git::ready(&repo, &at, &base, "", 0, &|_| {}).map_err(|e| e.0)?;
        }
        crate::worktree_lock::hold(&repo, &at, HOLDER, &s.name, std::process::id())
            .map_err(|e| e.0)?;
        return Ok(Worktree { repo, at });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_python_of_moz_phab_is_the_one_its_first_lines_name() {
        // As pipx installs it, its venv's path holding a space.
        let pipx = "#!/bin/sh\n'''exec' '/Users/u/Library/Application Support/pipx/venvs/mozphab/bin/python' \"$0\" \"$@\"\n' '''\n# -*- coding: utf-8 -*-\n";
        assert_eq!(
            interpreter(pipx),
            Some(PathBuf::from(
                "/Users/u/Library/Application Support/pipx/venvs/mozphab/bin/python"
            ))
        );
        assert_eq!(
            interpreter("#!/bin/sh\n'''exec' /opt/venv/bin/python \"$0\" \"$@\"\n"),
            Some(PathBuf::from("/opt/venv/bin/python"))
        );
        assert_eq!(
            interpreter("#!/home/u/.venv/bin/python3\nimport sys\n"),
            Some(PathBuf::from("/home/u/.venv/bin/python3"))
        );
        assert_eq!(
            interpreter("#!/usr/bin/env -S python3 -u\n"),
            Some(PathBuf::from("python3"))
        );
        assert_eq!(interpreter("#!/bin/sh\necho not python\n"), None);
        assert_eq!(interpreter("not a script"), None);
    }

    #[test]
    fn a_moz_phab_not_found_or_naming_no_python_is_said() {
        let tmp = tempfile::tempdir().unwrap();
        let e = python(&tmp.path().join("moz-phab")).unwrap_err();
        assert!(e.contains("moz-phab"), "{e}");
        let script = tmp.path().join("moz-phab");
        std::fs::write(&script, "echo hi\n").unwrap();
        assert_eq!(
            python(&script).unwrap_err(),
            format!(
                "stacked cannot tell which Python runs {}: its first lines name none",
                script.display()
            )
        );
        std::fs::write(&script, "#!/opt/mozphab/bin/python\n").unwrap();
        assert_eq!(
            python(&script),
            Ok(PathBuf::from("/opt/mozphab/bin/python"))
        );
    }

    /// An executable script at `path` saying `text`, written by a process
    /// of its own: a file this process held open for writing, a fork of
    /// another test could still hold as it is run (ETXTBSY).
    fn executable(path: &Path, text: &str) {
        let mut c = Command::new("sh");
        c.args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(path)
            .stdin(Stdio::piped());
        let mut child = c.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }

    /// The token of the tests' calls: no one's.
    const TOKEN: &str = "api-scratchtokenofthetests";

    /// A stand-in for moz-phab's Python, a script `sh` runs: it writes its
    /// arguments to `args` beside it, one a line, where it runs to `cwd`,
    /// and what it reads to `read`; then `answer`, else exits 1 saying
    /// `Traceback` on its standard error.
    fn python_answering(dir: &Path, answer: Option<&str>) -> PathBuf {
        let here = "\"$(dirname \"$0\")\"";
        let tail = match answer {
            Some(a) => {
                std::fs::write(dir.join("answer"), a).unwrap();
                format!("cat {here}/answer\n")
            }
            None => "echo 'Traceback (most recent call last):' >&2\necho 'ModuleNotFoundError: no mozphab' >&2\nexit 1\n".into(),
        };
        let script = dir.join("python");
        executable(
            &script,
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > {here}/args\npwd > {here}/cwd\ncat > {here}/read\n{tail}"
            ),
        );
        script
    }

    fn answer_of(dir: &Path, at: &Path, answer: Option<&str>) -> Result<Value, Error> {
        let python = python_answering(dir, answer);
        call(
            &python,
            at,
            "https://p.example/api/",
            TOKEN,
            "differential.revision.search",
            json!({"constraints": {"ids": [11]}}),
        )
    }

    #[test]
    fn moz_phabs_python_is_given_the_token_and_the_parameters_on_its_standard_input_in_the_worktree()
     {
        let tmp = tempfile::tempdir().unwrap();
        let at = tempfile::tempdir().unwrap();
        assert_eq!(
            answer_of(tmp.path(), at.path(), Some("{\"result\": {\"data\": []}}")),
            Ok(json!({"data": []}))
        );
        let args = std::fs::read_to_string(tmp.path().join("args")).unwrap();
        assert_eq!(
            args,
            format!("-I\n-c\n{HELPER}\n"),
            "the helper alone on its command line, isolated"
        );
        assert!(!args.contains(TOKEN));
        let read: Value =
            serde_json::from_str(&std::fs::read_to_string(tmp.path().join("read")).unwrap())
                .unwrap();
        assert_eq!(
            read,
            json!({"api": "https://p.example/api/", "token": TOKEN, "method": "differential.revision.search", "params": {"constraints": {"ids": [11]}}})
        );
        let cwd = std::fs::read_to_string(tmp.path().join("cwd")).unwrap();
        assert_eq!(
            Path::new(cwd.trim()).canonicalize().unwrap(),
            at.path().canonicalize().unwrap()
        );
    }

    #[test]
    fn what_went_wrong_in_moz_phabs_python_is_said_as_curls_calls_say_it() {
        let tmp = tempfile::tempdir().unwrap();
        let at = tmp.path();
        let m = "differential.revision.search";
        assert_eq!(
            answer_of(tmp.path(), at, Some("{\"status\": 429}")),
            Err(Error::TurnedAway)
        );
        assert_eq!(
            answer_of(tmp.path(), at, Some("{\"status\": 502}")),
            Err(Error::Said(format!("{m}: Phabricator answered HTTP 502")))
        );
        assert_eq!(
            answer_of(tmp.path(), at, Some("{\"json\": true}")),
            Err(Error::Said(format!(
                "{m}: Phabricator answered with a page that is not JSON"
            )))
        );
        assert_eq!(
            answer_of(tmp.path(), at, Some("{\"conduit\": \"No such revision.\"}")),
            Err(Error::Said(format!("{m}: No such revision.")))
        );
        assert_eq!(
            answer_of(
                tmp.path(),
                at,
                Some("{\"said\": \"MaxRetryError: no route\"}")
            ),
            Err(Error::Said(format!("{m}: MaxRetryError: no route")))
        );
        let python = tmp.path().join("python");
        assert_eq!(
            answer_of(tmp.path(), at, None),
            Err(Error::Said(format!(
                "{m}: moz-phab's Python, {}, failed: ModuleNotFoundError: no mozphab",
                python.display()
            )))
        );
    }

    /// A repository in `dir`, its first commit made, its id.
    fn repo(dir: &Path) -> String {
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(dir)
                .env("GIT_AUTHOR_NAME", "A")
                .env("GIT_AUTHOR_EMAIL", "a@example.com")
                .env("GIT_COMMITTER_NAME", "C")
                .env("GIT_COMMITTER_EMAIL", "c@example.com")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "base",
        ]);
        git(&["rev-parse", "HEAD"])
    }

    #[test]
    fn the_calls_take_the_first_free_answer_only_worktree_of_the_stack_locked_until_they_are_done()
    {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        let base = repo(&dir);
        let db = tmp.path().join("db.jsonl");
        Db::edit(&db, |d| {
            d.new_stack("s", &base, &dir.to_string_lossy()).map(|_| ())
        })
        .unwrap();
        use crate::worktree_lock::Lock;
        let held = |at: &Path| crate::worktree_lock::list(&dir).unwrap().lock(at);
        let ours = |l: Option<Lock>| matches!(l, Some(Lock::Job { run, stack, pid, .. }) if run == HOLDER && stack == "s" && pid == std::process::id());
        // Made the first time, at the stack's base, and locked.
        let first = take(&db, "s").unwrap();
        let top = dir
            .canonicalize()
            .unwrap()
            .join(".stacked")
            .join("workspaces");
        assert_eq!(
            first.at.canonicalize().unwrap(),
            top.join("answer-only-agent")
        );
        assert_eq!(
            crate::git::git(&first.at, &["rev-parse", "HEAD"])
                .unwrap()
                .trim(),
            base
        );
        assert!(ours(held(&first.at)), "{:?}", held(&first.at));
        // Held, the next calls take the next one.
        let second = take(&db, "s").unwrap();
        assert_eq!(
            second.at.canonicalize().unwrap(),
            top.join("answer-only-agent-2")
        );
        // Done, each is given back, for the next calls or ask to take.
        let at = first.at.clone();
        drop(first);
        assert_eq!(held(&at), None);
        let again = take(&db, "s").unwrap();
        assert_eq!(again.at, at);
        // One kept for you, or locked by anyone, is passed over.
        drop(again);
        crate::worktree_lock::lock(&dir, &at, "mine").unwrap();
        let third = take(&db, "s").unwrap();
        assert_eq!(
            third.at.canonicalize().unwrap(),
            top.join("answer-only-agent-3"),
            "the second is held still"
        );
        drop((second, third));
        assert_eq!(
            held(&at),
            Some(Lock::Other("mine".into())),
            "a lock of anyone else's stays"
        );
    }

    /// A Python 3 of this machine, if it has one.
    fn python3() -> Option<PathBuf> {
        let out = Command::new("python3")
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
    }

    /// The helper run by a Python 3 of this machine, as moz-phab's would run
    /// it, against a stand-in for moz-phab's package (`mozphab`) whose
    /// `ConduitAPI.call` does what `call_body` says, in a git repository:
    /// what comes of a call.
    fn helper_against(call_body: &str) -> Option<(Result<Value, Error>, Value)> {
        let python3 = python3()?;
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg").join("mozphab");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("__init__.py"), "").unwrap();
        std::fs::write(
            pkg.join("git.py"),
            "import os\nclass Git:\n    def __init__(self, path):\n        if not os.path.exists(os.path.join(path, '.git')):\n            raise ValueError(path + ': not a git repository')\n        self.api_url = 'https://from-arcconfig/api/'\n",
        )
        .unwrap();
        std::fs::write(
            pkg.join("conduit.py"),
            format!(
                "import json\nclass ConduitAPIError(Exception):\n    def __init__(self, msg):\n        super().__init__('Phabricator Error: ' + msg)\nclass ConduitAPI:\n    def set_repo(self, repo):\n        self.repo = repo\n    def call(self, method, args, *, api_token=None):\n        seen = {{'url': self.repo.api_url + method, 'args': args, 'token': api_token}}\n{call_body}\n"
            ),
        )
        .unwrap();
        // moz-phab's Python, its package found where moz-phab's would be:
        // `-I` leaves PYTHONPATH out, so the stand-in drops it.
        let wrapper = tmp.path().join("python");
        executable(
            &wrapper,
            &format!(
                "#!/bin/sh\nPYTHONPATH='{}' exec '{}' \"$2\" \"$3\"\n",
                tmp.path().join("pkg").display(),
                python3.display()
            ),
        );
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let got = call(
            &wrapper,
            &repo,
            "https://p.example/api/",
            TOKEN,
            "conduit.ping",
            json!({"x": 1}),
        );
        Some((
            got,
            json!({"url": "https://p.example/api/conduit.ping", "args": {"x": 1}, "token": TOKEN}),
        ))
    }

    #[test]
    fn the_helper_calls_moz_phabs_conduit_with_stackeds_api_and_token() {
        let Some((got, seen)) = helper_against("        return seen") else {
            return;
        };
        assert_eq!(got, Ok(seen));
    }

    #[test]
    fn the_helper_says_what_moz_phabs_conduit_raised() {
        let m = "conduit.ping";
        let Some((got, _)) = helper_against("        raise ConduitAPIError('No such method.')")
        else {
            return;
        };
        assert_eq!(got, Err(Error::Said(format!("{m}: No such method."))));
        let (got, _) = helper_against(
            "        raise OSError('HTTP 429 from https://p.example/api/conduit.ping')",
        )
        .unwrap();
        assert_eq!(got, Err(Error::TurnedAway));
        let (got, _) = helper_against(
            "        raise OSError('HTTP 500 from https://p.example/api/conduit.ping')",
        )
        .unwrap();
        assert_eq!(
            got,
            Err(Error::Said(format!("{m}: Phabricator answered HTTP 500")))
        );
        let (got, _) = helper_against("        return json.loads('<html>')").unwrap();
        assert_eq!(
            got,
            Err(Error::Said(format!(
                "{m}: Phabricator answered with a page that is not JSON"
            )))
        );
        let (got, _) = helper_against("        raise TimeoutError('timed out')").unwrap();
        assert_eq!(
            got,
            Err(Error::Said(format!("{m}: TimeoutError: timed out")))
        );
    }
}
