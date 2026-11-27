use super::{CommitId, RepoPath};
use crate::{error::Result, sync::repository::repo};
use git2::Signature;

#[derive(Debug, PartialEq, Eq, Default, Clone)]
pub struct CommitSignature {
    pub name: String,

    pub email: String,
    /// time in secs since Unix epoch
    pub time: i64,
}

impl CommitSignature {
    /// convert from git2-rs `Signature`
    pub fn from(s: &Signature<'_>) -> Self {
        Self {
            name: s.name().unwrap_or("").to_string(),
            email: s.email().unwrap_or("").to_string(),

            time: s.when().seconds(),
        }
    }
}

#[derive(Default, Clone)]
pub struct CommitMessage {
    /// first line
    pub subject: String,
    /// remaining lines if more than one
    pub body: Option<String>,
}

impl CommitMessage {
    pub fn from(s: &str) -> Self {
        let mut lines = s.lines();
        let subject = lines
            .next()
            .map_or_else(String::new, std::string::ToString::to_string);

        let body: Vec<String> = lines.map(std::string::ToString::to_string).collect();

        Self {
            subject,
            body: if body.is_empty() {
                None
            } else {
                Some(body.join("\n"))
            },
        }
    }

    pub fn combine(self) -> String {
        if let Some(body) = self.body {
            format!("{}\n{body}", self.subject)
        } else {
            self.subject
        }
    }
}

#[derive(Default, Clone)]
pub struct CommitDetails {
    pub author: CommitSignature,
    /// committer when differs to `author` otherwise None
    pub committer: Option<CommitSignature>,

    pub message: Option<CommitMessage>,
}

/// Get the author of a commit.
fn get_author_of_commit<'a>(
    commit: &'a git2::Commit<'a>,
    mailmap: &git2::Mailmap,
) -> git2::Signature<'a> {
    match commit.author_with_mailmap(mailmap) {
        Ok(author) => author,
        Err(e) => {
            log::error!(
                "Couldn't get author with mailmap for {} (message: {:?}): {e}",
                commit.id(),
                commit.message(),
            );
            commit.author()
        }
    }
}

/// Get the committer of a commit.
fn get_committer_of_commit<'a>(
    commit: &'a git2::Commit<'a>,
    mailmap: &git2::Mailmap,
) -> git2::Signature<'a> {
    match commit.committer_with_mailmap(mailmap) {
        Ok(committer) => committer,
        Err(e) => {
            log::error!(
                "Couldn't get committer with mailmap for {} (message: {:?}): {e}",
                commit.id(),
                commit.message(),
            );
            commit.committer()
        }
    }
}

pub fn get_commit_details(repo_path: &RepoPath, id: CommitId) -> Result<CommitDetails> {
    let repo = repo(repo_path)?;
    let mailmap = repo.mailmap()?;

    let commit = repo.find_commit(id.into())?;

    let author = CommitSignature::from(&get_author_of_commit(&commit, &mailmap));
    let committer = CommitSignature::from(&get_committer_of_commit(&commit, &mailmap));

    let committer = if author == committer {
        None
    } else {
        Some(committer)
    };

    let message = String::from_utf8_lossy(commit.message_bytes());
    let msg = CommitMessage::from(message.trim());

    let details = CommitDetails {
        author,
        committer,
        message: Some(msg),
    };

    Ok(details)
}

#[cfg(test)]
mod tests {
    use super::{get_commit_details, CommitMessage};
    use crate::{
        error::Result,
        sync::{tests::repo_init_empty, RepoPath},
    };

    #[test]
    fn test_msg_invalid_utf8() -> Result<()> {
        let (directory, repo) = repo_init_empty()?;
        let repo_path = RepoPath::from(directory.path().to_str().unwrap());
        let tree = repo.find_tree(repo.index()?.write_tree()?)?;
        let signature = repo.signature()?;
        let mut bytes = repo
            .commit_create_buffer(&signature, &signature, "test msg", &tree, &[])?
            .to_vec();
        bytes.truncate(bytes.trim_ascii_end().len());
        bytes.push(0xfe);
        let id = repo.odb()?.write(git2::ObjectType::Commit, &bytes)?;

        let details = get_commit_details(&repo_path, id.into())?;
        assert_eq!(details.message.unwrap().subject, "test msg\u{fffd}");

        Ok(())
    }

    #[test]
    fn test_msg_linefeeds() {
        let msg = CommitMessage::from("foo\nbar\r\ntest");

        assert_eq!(msg.subject, String::from("foo"),);
        assert_eq!(msg.body, Some(String::from("bar\ntest")),);
    }

    #[test]
    fn test_commit_message_combine() {
        let msg = CommitMessage::from("foo\nbar\r\ntest");

        assert_eq!(msg.combine(), String::from("foo\nbar\ntest"));
    }
}
