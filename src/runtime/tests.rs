use std::{
    fmt::Write as _,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rootcause::prelude::ResultExt;

use super::clipboard::{ClipboardError, copy_review};
use crate::{app::ExternalError, report::error_summary};

/// Larger than a pipe buffer, so a write the reader ignores cannot finish.
const LARGE: usize = 1 << 20;

/// A clipboard command that neither reads its input nor exits.
#[test]
fn hung_clipboard_command_times_out() {
    let temp = tempfile::tempdir().unwrap();
    let pid = temp.path().join("pid");
    let command = script(
        temp.path(),
        "hang",
        &format!("echo $$ > '{}'\nexec sleep 30", pid.display()),
    );
    let text = "x".repeat(LARGE);

    let started = Instant::now();
    let error =
        copy_review(command.to_str().unwrap(), &text, Duration::from_millis(200)).unwrap_err();

    assert!(matches!(
        error.current_context(),
        ClipboardError::TimedOut(_)
    ));
    assert!(started.elapsed() < Duration::from_secs(5));
    // A zombie keeps its /proc entry, so this shows the command was killed and reaped.
    let pid = std::fs::read_to_string(pid).unwrap();
    assert!(!Path::new("/proc").join(pid.trim()).exists());
}

#[test]
fn clipboard_command_receives_the_review() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("copied");
    let args = temp.path().join("args");
    let command = script(
        temp.path(),
        "copy",
        &format!(
            "printf '%s\\n' \"$@\" > '{}'\ncat > '{}'",
            args.display(),
            output.display()
        ),
    );

    copy_review(command.to_str().unwrap(), "review", Duration::from_secs(5)).unwrap();

    assert_eq!(std::fs::read_to_string(output).unwrap(), "review");
    assert_eq!(
        std::fs::read_to_string(args).unwrap(),
        "--type\ntext/markdown\n"
    );
}

/// Like `wl-copy`, a command that reads the review and leaves a helper behind to
/// serve it. The whole review arrives across many partial writes, and the helper
/// outlives the copy.
#[test]
fn forking_clipboard_command_keeps_its_helper() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("copied");
    let go = temp.path().join("go");
    let alive = temp.path().join("alive");
    let command = script(
        temp.path(),
        "fork",
        &format!(
            "cat > '{output}'\n{{ {wait}; echo alive > '{alive}'; }} &\nexit 0",
            output = output.display(),
            wait = wait_for(&go),
            alive = alive.display(),
        ),
    );
    let mut text = String::with_capacity(LARGE);
    for line in 0..LARGE / 16 {
        writeln!(text, "line {line:>9}").unwrap();
    }

    copy_review(command.to_str().unwrap(), &text, Duration::from_secs(5)).unwrap();

    assert_eq!(std::fs::read_to_string(output).unwrap(), text);
    std::fs::write(&go, "").unwrap();
    assert_eq!(read_when_written(&alive), "alive\n");
}

#[test]
fn missing_clipboard_command_is_named_with_its_cause() {
    let error = copy_review("/nonexistent/wl-copy", "review", Duration::from_secs(5))
        .context(ExternalError::Clipboard)
        .unwrap_err();

    assert_eq!(
        error_summary(&error),
        "clipboard export failed: starting clipboard command (/nonexistent/wl-copy): \
         No such file or directory (os error 2)"
    );
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Shell loop that waits up to ten seconds for `path`, so a failed test does not
/// leave a helper running forever.
fn wait_for(path: &Path) -> String {
    format!(
        "i=0; while [ ! -e '{}' ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i + 1)); done",
        path.display()
    )
}

fn read_when_written(path: &Path) -> String {
    let started = Instant::now();
    while !path.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{} was not written",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::read_to_string(path).unwrap()
}
