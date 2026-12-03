use std::{
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

use rootcause::prelude::ResultExt;

use super::clipboard::{ClipboardError, copy_review};
use crate::{app::ExternalError, error_summary::error_summary};

/// A clipboard command that neither reads its input nor exits.
#[test]
fn hung_clipboard_command_times_out() {
    let temp = tempfile::tempdir().unwrap();
    let command = temp.path().join("hang");
    std::fs::write(&command, "#!/bin/sh\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Larger than a pipe buffer, so the write alone would block forever.
    let text = "x".repeat(1 << 20);

    let started = Instant::now();
    let error =
        copy_review(command.to_str().unwrap(), &text, Duration::from_millis(200)).unwrap_err();

    assert!(matches!(
        error.current_context(),
        ClipboardError::TimedOut(_)
    ));
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// A clipboard command that exits at once but leaves a helper holding its input unread.
#[test]
fn clipboard_helper_holding_input_times_out() {
    let temp = tempfile::tempdir().unwrap();
    let command = temp.path().join("detach");
    // Without job control a background command reads /dev/null unless given stdin explicitly.
    std::fs::write(&command, "#!/bin/sh\nexec 3<&0\nsleep 3 <&3 &\nexit 0\n").unwrap();
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();
    let text = "x".repeat(1 << 20);

    let started = Instant::now();
    let error =
        copy_review(command.to_str().unwrap(), &text, Duration::from_millis(200)).unwrap_err();

    assert!(matches!(
        error.current_context(),
        ClipboardError::TimedOut(_)
    ));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn clipboard_command_receives_the_review() {
    let temp = tempfile::tempdir().unwrap();
    let command = temp.path().join("copy");
    let output = temp.path().join("copied");
    std::fs::write(
        &command,
        format!("#!/bin/sh\ncat > '{}'\n", output.display()),
    )
    .unwrap();
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();

    copy_review(command.to_str().unwrap(), "review", Duration::from_secs(5)).unwrap();

    assert_eq!(std::fs::read_to_string(output).unwrap(), "review");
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
