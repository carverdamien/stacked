//! The processes of the system, read live: each one's pid, its parent's
//! pid and its command line. On Linux they are read from /proc; elsewhere
//! (macOS) from `ps -A -o pid=,ppid=,stat=,command=`. Zombies are left out:
//! they have exited, and only wait for their parent to reap them. Used to
//! draw the tree of processes under an ask's claude (`ask::claude_tree`),
//! from which one may be killed.

/// A process: its pid, its parent's, and its command line, on one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub command: String,
}

/// Every process running now, zombies left out; none when they cannot be
/// read.
pub fn all() -> Vec<Proc> {
    #[cfg(target_os = "linux")]
    {
        from_proc()
    }
    #[cfg(not(target_os = "linux"))]
    {
        from_ps()
    }
}

/// `text` on one line: each run of control characters (the newlines of a
/// prompt given as an argument) a single space.
fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_control() {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out.trim().to_string()
}

#[cfg(target_os = "linux")]
fn from_proc() -> Vec<Proc> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return vec![];
    };
    let mut out: Vec<Proc> = dir
        .filter_map(|e| {
            let e = e.ok()?;
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            // `pid (comm) state ppid ...`: the name may hold spaces and
            // parentheses, so what follows is read after its last `)`.
            let close = stat.rfind(')')?;
            let comm = stat.get(stat.find('(')? + 1..close)?.to_string();
            let mut rest = stat[close + 1..].split_whitespace();
            let state = rest.next()?;
            if state == "Z" || state == "X" {
                return None;
            }
            let ppid: u32 = rest.next()?.parse().ok()?;
            let cmdline = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
            let words: Vec<String> = cmdline
                .split(|&b| b == 0)
                .filter(|w| !w.is_empty())
                .map(|w| String::from_utf8_lossy(w).into_owned())
                .collect();
            let command = if words.is_empty() {
                format!("[{comm}]")
            } else {
                one_line(&words.join(" "))
            };
            Some(Proc { pid, ppid, command })
        })
        .collect();
    out.sort_by_key(|p| p.pid);
    out
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn from_ps() -> Vec<Proc> {
    let Ok(out) = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,stat=,command="])
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return vec![];
    };
    parse_ps(&String::from_utf8_lossy(&out.stdout))
}

/// What `ps -A -o pid=,ppid=,stat=,command=` writes, read; zombies left out.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn parse_ps(text: &str) -> Vec<Proc> {
    let mut out: Vec<Proc> = text
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let pid: u32 = words.next()?.parse().ok()?;
            let ppid: u32 = words.next()?.parse().ok()?;
            let stat = words.next()?;
            if stat.starts_with('Z') {
                return None;
            }
            Some(Proc {
                pid,
                ppid,
                command: one_line(&words.collect::<Vec<_>>().join(" ")),
            })
        })
        .collect();
    out.sort_by_key(|p| p.pid);
    out
}

/// The tree of `all` rooted at `root`: the root first, then each process
/// under its parent, children by pid; each with its depth, the root's 0.
/// Empty when `root` is not among them.
pub fn tree(all: &[Proc], root: u32) -> Vec<(usize, Proc)> {
    let mut out = Vec::new();
    let Some(r) = all.iter().find(|p| p.pid == root) else {
        return out;
    };
    let mut stack = vec![(0usize, r.clone())];
    while let Some((depth, p)) = stack.pop() {
        // Pushed in reverse, so that the lowest pid comes out first.
        let mut kids: Vec<&Proc> = all
            .iter()
            .filter(|c| c.ppid == p.pid && c.pid != p.pid)
            .collect();
        kids.sort_by_key(|c| std::cmp::Reverse(c.pid));
        stack.extend(kids.into_iter().map(|c| (depth + 1, c.clone())));
        out.push((depth, p));
        // A loop cannot be, but a pid read twice would make one.
        if out.len() > all.len() {
            break;
        }
    }
    out
}

/// The children of `pid` among `all`, by pid.
pub fn children(all: &[Proc], pid: u32) -> Vec<&Proc> {
    all.iter()
        .filter(|p| p.ppid == pid && p.pid != pid)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, ppid: u32, command: &str) -> Proc {
        Proc {
            pid,
            ppid,
            command: command.into(),
        }
    }

    #[test]
    fn a_tree_has_each_process_under_its_parent_children_by_pid() {
        let all = [
            p(1, 0, "init"),
            p(10, 1, "claude"),
            p(30, 10, "mach"),
            p(20, 10, "node"),
            p(31, 30, "npm"),
            p(40, 1, "other"),
        ];
        let t: Vec<(usize, u32)> = tree(&all, 10)
            .into_iter()
            .map(|(d, p)| (d, p.pid))
            .collect();
        assert_eq!(t, [(0, 10), (1, 20), (1, 30), (2, 31)]);
        assert!(tree(&all, 99).is_empty());
    }

    #[test]
    fn ps_is_read_without_zombies_its_commands_on_one_line() {
        let all =
            parse_ps("  1     0 Ss   /sbin/launchd\n 12  1 S+ sh -c a  b\n 13 12 Z (sleep)\n");
        assert_eq!(all, [p(1, 0, "/sbin/launchd"), p(12, 1, "sh -c a b")]);
        assert_eq!(
            one_line("claude -p 'line one\nline two'"),
            "claude -p 'line one line two'"
        );
    }

    #[test]
    fn this_process_is_read_with_its_parent() {
        let me = std::process::id();
        let all = all();
        let mine = all
            .iter()
            .find(|p| p.pid == me)
            .expect("this process is read");
        assert_eq!(mine.ppid, std::os::unix::process::parent_id());
        assert!(!mine.command.is_empty());
    }
}
