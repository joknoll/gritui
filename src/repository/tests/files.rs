use crate::fixture::{git, init_repo, stage_and_commit};
use crate::repository::{
    SessionTarget,
    files::{
        Content, FilesError, LoadedFiles, Mode, Request, SOURCE_LIMIT, commit_source, load,
        read_source,
    },
};

#[test]
fn files_lists_index_paths_with_worktree_content() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    init_repo(root);
    std::fs::write(root.join("tracked"), "original\n").unwrap();
    git(root, &["add", "--", "tracked"]);
    std::fs::write(root.join("tracked"), "edited\n").unwrap();
    std::fs::write(root.join("untracked"), "ignore").unwrap();
    let target = SessionTarget::discover(root).expect("discover fixture");
    let load_path = |path: Option<&[u8]>| {
        let request = Request {
            revision: 1,
            path: path.map(<[u8]>::to_vec),
            mode: Mode::Source,
        };
        load(&target, &request).unwrap()
    };

    for request in [None, Some(b"untracked".as_slice())] {
        let LoadedFiles {
            paths,
            path,
            content,
        } = load_path(request);
        assert_eq!(paths, [b"tracked"]);
        assert!(path.is_none());
        assert!(matches!(content, Content::Unavailable(_)));
    }

    let loaded = load_path(Some(b"tracked"));
    assert!(matches!(loaded.content, Content::Source(source) if source.lines == ["edited"]));

    std::fs::remove_file(root.join("tracked")).unwrap();
    let loaded = load_path(Some(b"tracked"));
    assert_eq!(loaded.paths, [b"tracked"]);
    assert!(matches!(loaded.content, Content::Unavailable(_)));
}

#[cfg(unix)]
#[test]
fn files_source_and_history_use_the_exact_index_path() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let dir = tempfile::tempdir().expect("fixture directory");
    let root = dir.path();
    init_repo(root);
    let raw = b"path-\xff";
    let utf8 = "path-�";
    std::fs::write(root.join(OsStr::from_bytes(raw)), "raw source\n").expect("write raw path");
    std::fs::write(root.join(utf8), "other source\n").expect("write UTF-8 path");
    stage_and_commit(root, ".", "initial");
    std::fs::write(root.join(utf8), "other edit\n").expect("edit UTF-8 path");
    stage_and_commit(root, utf8, "only the UTF-8 path changes");
    let mut request = Request {
        revision: 1,
        path: Some(raw.to_vec()),
        mode: Mode::Source,
    };
    let target = SessionTarget::discover(root).expect("discover fixture");
    let id = git(root, &["rev-parse", "HEAD"]);
    let committed = commit_source(
        &target,
        id.trim(),
        &crate::repository::path::storage_string(raw),
        false,
    )
    .expect("read exact committed path");
    assert_eq!(committed.source.lines, ["raw source"]);
    let loaded = load(&target, &request).expect("load exact source");
    assert_eq!(loaded.paths, [utf8.as_bytes().to_vec(), raw.to_vec()]);
    assert_eq!(loaded.path.as_deref(), Some(raw.as_slice()));
    assert!(matches!(loaded.content, Content::Source(source) if source.lines == ["raw source"]));
    request.mode = Mode::History;
    assert!(
        matches!(load(&target, &request).expect("load exact history").content,
        Content::History(rows) if rows.len() == 1 && rows.first().is_some_and(|row| row.subject == "initial"))
    );
}

#[test]
fn unavailable_sources_are_not_read_as_text() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("binary"), b"a\0b").unwrap();
    assert!(read_source(dir.path(), b"binary").is_err());
    assert!(read_source(dir.path(), b"../outside").is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("binary", dir.path().join("link")).unwrap();
        assert!(read_source(dir.path(), b"link").is_err());
    }
}

#[test]
fn sources_over_the_size_limit_are_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let limit = usize::try_from(SOURCE_LIMIT).unwrap();
    std::fs::write(dir.path().join("limit"), vec![b'a'; limit]).unwrap();
    assert!(read_source(dir.path(), b"limit").is_ok());
    std::fs::write(dir.path().join("over"), vec![b'a'; limit + 1]).unwrap();
    let error = read_source(dir.path(), b"over").err().expect("too large");
    assert!(matches!(error.current_context(), FilesError::TooLarge));
}

#[test]
fn commit_source_reads_the_commit_or_its_parent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    init_repo(root);
    std::fs::write(root.join("code"), "parent text\n").unwrap();
    stage_and_commit(root, "code", "initial");
    let parent = git(root, &["rev-parse", "HEAD"]);
    std::fs::write(root.join("code"), "commit text\n").unwrap();
    stage_and_commit(root, "code", "changed");
    let id = git(root, &["rev-parse", "HEAD"]);
    std::fs::write(root.join("code"), "worktree text").unwrap();
    let target = SessionTarget::discover(root).unwrap();

    let new = commit_source(&target, id.trim(), "code", false).unwrap();
    assert_eq!(new.id, id.trim());
    assert_eq!(new.source.lines, ["commit text"]);
    let old = commit_source(&target, id.trim(), "code", true).unwrap();
    assert_eq!(old.id, parent.trim());
    assert_eq!(old.source.lines, ["parent text"]);
}
