//! The system's log, told which stacked opens the editor each time it
//! opens: its version and commit (`crate::VERSION`) and the program's path,
//! so that a build known to work can be found again and run instead.
//!
//! It is told with `syslog(3)`. On macOS, that call goes to the unified log
//! (Console, `log show --predicate 'process == "stacked"'`). On Linux, it
//! goes to `/dev/log`: journald's (`journalctl -t stacked`), else the
//! syslog daemon's. Nothing is said when no log listens.

use std::ffi::{CStr, CString};

/// Where the editor opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Front {
    /// `stacked`, `stacked open`.
    Terminal,
    /// `stacked web`.
    Browser,
    /// `stacked app`, or StackED opened as an app.
    Window,
}

/// What the log is told as the editor opens in `front`, from the program at
/// `exe`.
pub fn opening(front: Front, exe: Option<&std::path::Path>) -> String {
    let in_ = match front {
        Front::Terminal => "in a terminal",
        Front::Browser => "in a browser",
        Front::Window => "in a window of its own (StackED)",
    };
    match exe {
        Some(exe) => format!(
            "stacked {} opens {in_}, run from {}.",
            crate::VERSION,
            exe.display()
        ),
        None => format!("stacked {} opens {in_}.", crate::VERSION),
    }
}

/// Tells the system's log that the editor opens in `front`.
pub fn opens(front: Front) {
    let exe = std::env::current_exe().ok();
    notice(&opening(front, exe.as_deref()));
}

/// Tells the system's log `msg`, as a notice: a level macOS keeps on disk
/// (not `info` or `debug`, kept in memory only, or not at all).
pub fn notice(msg: &str) {
    static IDENT: &CStr = c"stacked";
    let Ok(msg) = CString::new(msg.replace('\0', "")) else {
        return;
    };
    // SAFETY: IDENT lives as long as the program, which openlog needs of
    // it; the message is passed to "%s", never read as a format.
    unsafe {
        libc::openlog(IDENT.as_ptr(), libc::LOG_PID, libc::LOG_USER);
        libc::syslog(libc::LOG_NOTICE, c"%s".as_ptr(), msg.as_ptr());
        libc::closelog();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_starts_with_cargos() {
        let cargo = env!("CARGO_PKG_VERSION");
        assert!(
            crate::VERSION == cargo || crate::VERSION.starts_with(&format!("{cargo} (")),
            "{}",
            crate::VERSION
        );
    }

    #[test]
    fn the_log_says_the_version_where_and_from_which_program() {
        let exe = std::path::Path::new("/opt/stacked/bin/stacked");
        assert_eq!(
            opening(Front::Terminal, Some(exe)),
            format!(
                "stacked {} opens in a terminal, run from /opt/stacked/bin/stacked.",
                crate::VERSION
            )
        );
        assert_eq!(
            opening(Front::Browser, None),
            format!("stacked {} opens in a browser.", crate::VERSION)
        );
        assert!(opening(Front::Window, None).contains("in a window of its own (StackED)."));
    }
}
