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

fn main() -> io::Result<()> {
    let highlighter = SyntaxHighlighter::discover().map_err(|error| error.to_string());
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
        serde_json::to_writer(&mut stdout, &response)?;
        stdout.write_all(b"\n")?;
        stdout.flush()?;
    }
    Ok(())
}

fn respond(input: &str, highlighter: &Result<SyntaxHighlighter, String>) -> Response {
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
    let result = highlighter
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|highlighter| {
            highlighter
                .highlight_file(request.path.as_ref(), &request.source)
                .map_err(|error| error.to_string())
        });
    match result {
        Ok(lines) => Response {
            id: request.id,
            lines,
            error: None,
        },
        Err(error) => Response {
            id: request.id,
            lines: None,
            error: Some(error),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_requests_return_protocol_errors() {
        let response = respond("not json", &Err("unavailable".into()));
        assert_eq!(response.id, 0);
        assert!(response.error.unwrap().starts_with("invalid request:"));
    }

    #[test]
    fn unavailable_runtime_preserves_request_id() {
        let response = respond(
            r#"{"id":7,"path":"a.rs","source":"fn main() {}"}"#,
            &Err("no runtime".into()),
        );
        assert_eq!(response.id, 7);
        assert_eq!(response.error.as_deref(), Some("no runtime"));
    }
}
