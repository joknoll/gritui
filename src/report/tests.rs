use rootcause::{Report, prelude::ResultExt};
use thiserror::Error;

use super::error_summary;

#[derive(Debug, Error)]
enum FixtureError {
    #[error("{0}")]
    Operation(&'static str),
}

#[test]
fn summary_follows_causes_and_keeps_attached_text_on_one_line() {
    let cause = Report::<FixtureError>::new(FixtureError::Operation("signing commit"))
        .attach("gpg: no secret key\nfor this user".to_owned());
    let error = Err::<(), _>(cause)
        .context(FixtureError::Operation("recording staged commit"))
        .attach("the selected index entry changed")
        .unwrap_err();

    assert_eq!(
        error_summary(&error),
        "recording staged commit (the selected index entry changed): \
         signing commit (gpg: no secret key for this user)"
    );
}
