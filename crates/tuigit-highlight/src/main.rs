use rootcause::{Report, prelude::ResultExt};
use std::process::ExitCode;
use thiserror::Error;

use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};
use tuigit_highlight::{StyledSpan, SyntaxHighlighter};

#[derive(Deserialize)]
struct Request {
    id: u64,
    path: String,
    source: String,
}

#[derive(Serialize)]
struct Response {
    id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    lines: Option<Vec<Vec<StyledSpan>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Error)]
#[error("{0}")]
struct OutputError(&'static str);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Report<OutputError>> {
    let highlighter = SyntaxHighlighter::discover();
    let stdin = io::stdin();
    let mut stdout = io::BufWriter::new(io::stdout().lock());

    for input in stdin.lock().lines() {
        let response = match input {
            Ok(input) => respond(&input, &highlighter),
            Err(error) => Response {
                id: 0,
                lines: None,
                error: Some(error.to_string()),
            },
        };
        serde_json::to_writer(&mut stdout, &response)
            .context(OutputError("writing highlight response"))?;
        stdout
            .write_all(b"\n")
            .context(OutputError("ending highlight response"))?;
        stdout
            .flush()
            .context(OutputError("flushing highlight response"))?;
    }
    Ok(())
}

fn respond(input: &str, highlighter: &tuigit_highlight::Result<SyntaxHighlighter>) -> Response {
    let request: Request = match serde_json::from_str(input) {
        Ok(request) => request,
        Err(error) => {
            return Response {
                id: 0,
                lines: None,
                error: Some(format!("invalid request: {error}")),
            };
        }
    };
    let result = match highlighter {
        Ok(highlighter) => highlighter.highlight_file(request.path.as_ref(), &request.source),
        Err(error) => {
            return Response {
                id: request.id,
                lines: None,
                error: Some(error.format_current_context().to_string()),
            };
        }
    };
    match result {
        Ok(lines) => Response {
            id: request.id,
            lines,
            error: None,
        },
        Err(error) => Response {
            id: request.id,
            lines: None,
            error: Some(match error.children().iter().next() {
                Some(cause) => format!(
                    "{}: {:?}",
                    error.format_current_context(),
                    cause.format_current_context()
                ),
                None => error.format_current_context().to_string(),
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuigit_highlight::HighlightError;

    #[test]
    fn malformed_requests_return_protocol_errors() {
        let response = respond("not json", &Err(Report::new(HighlightError::NoRuntime)));
        assert_eq!(response.id, 0);
        assert!(response.error.unwrap().starts_with("invalid request:"));
    }

    #[test]
    fn unavailable_runtime_preserves_request_id() {
        let response = respond(
            r#"{"id":7,"path":"a.rs","source":"fn main() {}"}"#,
            &Err(Report::new(HighlightError::NoRuntime)),
        );
        assert_eq!(response.id, 7);
        assert_eq!(response.error.as_deref(), Some("no Helix runtime found"));
    }
}
