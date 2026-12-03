use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::Instant;

use crate::{
    app::{
        View,
        operations::{OperationState, update::OPERATION_OUTPUT_LIMIT},
        tests::TestApp,
    },
    git_fixture::init_repo,
    repository::OperationKind,
};

#[test]
fn operation_output_is_sanitized_and_bounded() {
    let temp = tempfile::tempdir().expect("temporary repository");
    init_repo(temp.path());
    let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
    app.operations.current = Some(OperationState {
        kind: OperationKind::Fetch,
        started: Instant::now(),
        output: Vec::new(),
        drawer_open: false,
        scroll: 0,
        active: true,
        ansi_escape: false,
    });

    app.append_operation_output(b"plain\x1b[31mred\x1b[0m\0\n");
    assert_eq!(
        app.operations.current.as_ref().expect("operation").output,
        b"plainred\n"
    );

    app.append_operation_output(&vec![b'x'; OPERATION_OUTPUT_LIMIT + 64]);
    assert_eq!(
        app.operations
            .current
            .as_ref()
            .expect("operation")
            .output
            .len(),
        OPERATION_OUTPUT_LIMIT,
    );
}

#[test]
fn fetch_waits_for_operations_but_not_for_a_refresh() {
    let temp = tempfile::tempdir().expect("temporary repository");
    init_repo(temp.path());
    let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
    assert!(
        app.refresh.status_in_flight,
        "start queues the first refresh"
    );
    let fetch = || KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE);

    // The repository worker runs the fetch after the refresh.
    assert!(app.handle_key(fetch()));
    let operation = app.operations.current.as_ref().expect("fetch started");
    assert!(operation.kind == OperationKind::Fetch);
    assert!(app.chrome.message.is_none());

    assert!(app.handle_key(fetch()));
    assert_eq!(
        app.chrome.message.as_deref(),
        Some("Wait for the current operation before fetching")
    );
}
