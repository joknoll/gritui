use crate::fixture::{git, init_repo, stage_and_commit};
use crate::repository::{
    SessionTarget,
    files::{Content, LoadedFiles, Mode, Request, SOURCE_LIMIT, file_history, load, read_source},
};

#[test]
fn tracked_membership_and_dirty_source_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    std::fs::write(dir.path().join("tracked"), "original\n").unwrap();
    git(dir.path(), &["add", "--", "tracked"]);
    std::fs::write(dir.path().join("tracked"), "edited\n").unwrap();
    std::fs::write(dir.path().join("untracked"), "ignore").unwrap();
    let target = SessionTarget::discover(dir.path()).expect("discover fixture");
    let mut request = Request {
        revision: 1,
        path: None,
        mode: Mode::Source,
    };
    for path in [None, Some(b"untracked".to_vec())] {
        request.path = path;
        let loaded = load(&target, &request).unwrap();
        assert_eq!(loaded.paths, vec![b"tracked".to_vec()]);
        assert!(loaded.path.is_none());
        assert!(matches!(loaded.content, Content::Unavailable(_)));
    }
    request.path = Some(b"tracked".to_vec());
    let LoadedFiles { content, .. } = load(&target, &request).unwrap();
    assert!(matches!(content, Content::Source(source) if source.lines == ["edited"]));
    std::fs::remove_file(dir.path().join("tracked")).unwrap();
    let LoadedFiles { paths, content, .. } = load(&target, &request).unwrap();
    assert_eq!(paths.len(), 1);
    assert!(matches!(content, Content::Unavailable(_)));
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
    let committed = crate::repository::files::commit_source(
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
fn history_preserves_worktree_edits() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    std::fs::write(dir.path().join("a"), "old\n").unwrap();
    stage_and_commit(dir.path(), "a", "initial");
    let target = SessionTarget::discover(dir.path()).expect("discover fixture");
    let repo = target.open().expect("open fixture repository");
    std::fs::write(dir.path().join("a"), "edited\n").unwrap();
    assert_eq!(file_history(&repo, b"a").unwrap().len(), 1);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a")).unwrap(),
        "edited\n"
    );
}

#[test]
fn unavailable_sources_are_not_read_as_text() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("binary"), b"a\0b").unwrap();
    assert!(read_source(dir.path(), b"binary").is_err());
    std::fs::File::create(dir.path().join("large"))
        .unwrap()
        .set_len(SOURCE_LIMIT + 1)
        .unwrap();
    assert!(read_source(dir.path(), b"large").is_err());
    assert!(read_source(dir.path(), b"../outside").is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("binary", dir.path().join("link")).unwrap();
        assert!(read_source(dir.path(), b"link").is_err());
    }
}

#[test]
fn commit_source_uses_exact_revision_and_rejects_non_source_blobs() {
    use crate::repository::files::commit_source;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    init_repo(root);
    std::fs::write(root.join("code"), "parent text\n").unwrap();
    stage_and_commit(root, "code", "initial");
    let parent = git(root, &["rev-parse", "HEAD"]);
    std::fs::write(root.join("code"), "commit text\n").unwrap();
    std::fs::write(root.join("binary"), b"a\0b").unwrap();
    std::fs::write(root.join("invalid"), [0xff]).unwrap();
    std::fs::File::create(root.join("large"))
        .unwrap()
        .set_len(SOURCE_LIMIT + 1)
        .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("code", root.join("link")).unwrap();
    stage_and_commit(root, ".", "changed");
    let id = git(root, &["rev-parse", "HEAD"]);
    std::fs::write(root.join("code"), "worktree text").unwrap();
    let target = SessionTarget::discover(root).unwrap();
    let read = |path, parent| commit_source(&target, id.trim(), path, parent);
    let new = read("code", false).unwrap();
    assert_eq!(new.id, id.trim());
    assert_eq!(new.source.lines, ["commit text"]);
    let old = read("code", true).unwrap();
    assert_eq!(old.id, parent.trim());
    assert_eq!(old.source.lines, ["parent text"]);
    for path in ["binary", "invalid", "large", "../code", "/code", "missing"] {
        assert!(read(path, false).is_err(), "{path}");
    }
    #[cfg(unix)]
    assert!(read("link", false).is_err());
}
