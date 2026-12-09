mod state {
    use crate::app::review::state::{Review, ReviewPath, Side, Target, markdown};

    fn diff_target(path: &str, range: (u32, u32), excerpt_line: u32) -> Target {
        Target::diff_lines(
            ReviewPath::Status(path.into()),
            Side::New,
            range,
            excerpt_line,
            "x".into(),
            None,
            None,
        )
        .unwrap()
    }

    #[test]
    fn source_ranges_require_the_entire_excerpt_and_ignore_diff_refresh() {
        let mut review = Review::default();
        let source = ["one".into(), "two".into()];
        let target = Target::source_lines("a".into(), &source, 0, 1).unwrap();
        review.add("note".into(), target).unwrap();
        review.reconcile("a", &[]);
        assert!(!review.notes().first().unwrap().is_stale());
        review.reconcile_source("a", Some(&["prefix".into(), "one".into(), "two".into()]));
        let note = review.notes().first().unwrap();
        assert_eq!(
            note.target.source_location().unwrap().1.unwrap().bounds(),
            (2, 3)
        );
        review.reconcile_source("a", Some(&["one".into(), "edited".into()]));
        let note = review.notes().first().unwrap();
        assert!(note.is_stale());
        assert!(!note.marks_lines());
        assert_eq!(
            note.target.source_location().unwrap().1.unwrap().bounds(),
            (2, 3)
        );
        assert_eq!(
            markdown(review.draft()).unwrap(),
            "## Review notes\n\n1. **`a:2-3` (source) (stale)** note\n"
        );
        review.reconcile_source("a", Some(&source));
        let note = review.notes().first().unwrap();
        assert!(!note.is_stale());
        assert!(note.marks_lines());
        assert_eq!(
            note.target.source_location().unwrap().1.unwrap().bounds(),
            (1, 2)
        );
    }

    #[test]
    fn markdown_keeps_old_side_ranges_source_files_and_continuation_indent() {
        let mut review = Review::default();
        let target = Target::diff_lines(
            ReviewPath::Status("a".into()),
            Side::Old,
            (7, 9),
            8,
            "x".into(),
            None,
            None,
        )
        .unwrap();
        review.add(" first\nsecond ".into(), target).unwrap();
        review
            .add("file".into(), Target::SourceFile { path: "b".into() })
            .unwrap();
        assert_eq!(
            markdown(review.draft()).unwrap(),
            "## Review notes\n\n1. **`a:7-9 (old)`** first\n   second\n2. **`b` (source)** file\n"
        );
    }

    #[test]
    fn commit_paths_export_short_hashes() {
        let mut review = Review::default();
        let path = ReviewPath::Commit {
            id: "bb9346cb9f52e8ff950c630745cb9e69394fc8c2".into(),
            path: "src/main.rs".into(),
        };
        review.add("note".into(), Target::File { path }).unwrap();
        assert_eq!(
            markdown(review.draft()).unwrap(),
            "## Review notes\n\n1. **`bb9346cb:src/main.rs`** note\n"
        );
    }

    #[test]
    fn stale_commit_leaves_status_notes_current() {
        let id = "1".repeat(40);
        let mut review = Review::default();
        for path in [
            ReviewPath::Commit {
                id: id.clone(),
                path: "a".into(),
            },
            ReviewPath::Status("a".into()),
        ] {
            review.add("note".into(), Target::File { path }).unwrap();
        }
        review.mark_commit_stale(&id);
        let [commit, status] = review.notes() else {
            panic!("expected two notes")
        };
        assert!(commit.is_stale());
        assert!(!status.is_stale());
    }

    #[test]
    fn diff_relocation_requires_a_unique_match() {
        let mut review = Review::default();
        review
            .add("note".into(), diff_target("a", (9, 11), 10))
            .unwrap();
        review.reconcile("a", &[(Side::New, 5, "x".into())]);
        let note = review.notes().first().unwrap();
        assert_eq!(note.target, diff_target("a", (4, 6), 5));
        assert!(!note.is_stale());
        for invalid in [
            vec![(Side::New, 4, "x".into()), (Side::New, 5, "x".into())],
            Vec::new(),
        ] {
            review.reconcile("a", &invalid);
            let note = review.notes().first().unwrap();
            assert_eq!(note.target, diff_target("a", (4, 6), 5));
            assert!(note.is_stale());
            assert!(note.marks_lines());
        }
        let after_c = |line| {
            Target::diff_lines(
                ReviewPath::Status("b".into()),
                Side::New,
                (line, line),
                line,
                "x".into(),
                Some("c".into()),
                None,
            )
            .unwrap()
        };
        review.add("context".into(), after_c(1)).unwrap();
        review.reconcile(
            "b",
            &[
                (Side::New, 1, "x".into()),
                (Side::New, 3, "c".into()),
                (Side::New, 4, "x".into()),
            ],
        );
        assert_eq!(review.notes().last().unwrap().target, after_c(4));
    }

    #[test]
    fn relocation_near_the_top_starts_at_line_one() {
        let mut review = Review::default();
        review
            .add("note".into(), diff_target("f", (2, 5), 4))
            .unwrap();
        review.reconcile("f", &[(Side::New, 1, "x".into())]);
        assert!(!review.notes().first().unwrap().is_stale());
        assert_eq!(
            markdown(review.draft()).unwrap(),
            "## Review notes\n\n1. **`f:1-2`** note\n"
        );
    }

    #[test]
    fn unavailable_content_stales_non_file_notes_only_until_diff_relocates() {
        let mut review = Review::default();
        review
            .add(
                "file".into(),
                Target::File {
                    path: ReviewPath::Status("a".into()),
                },
            )
            .unwrap();
        review
            .add("lines".into(), diff_target("a", (1, 1), 1))
            .unwrap();
        review.mark_content_unavailable("a");
        review.reconcile("a", &[]);
        let [file, lines] = review.notes() else {
            panic!("expected two notes")
        };
        assert!(!file.is_stale());
        assert!(lines.is_stale());
        assert!(!lines.marks_lines());
        review.reconcile("a", &[(Side::New, 1, "x".into())]);
        assert!(review.notes().last().unwrap().marks_lines());
    }
}

mod update {
    use crate::app::View;
    use crate::app::review::source_line;
    use crate::app::status::Focus;
    use crate::app::tests::{TestApp, added_line, header_line, one_hunk, reducer};
    use crate::repository::FileDiff;
    use crate::repository::files::{Content, FileLoad, Source};
    use crossterm::event::KeyCode;

    fn diff(text: &[&str]) -> FileDiff {
        one_hunk(
            std::iter::once(header_line("@@ -0,0 +1,5 @@"))
                .chain(text.iter().enumerate().map(|(index, text)| {
                    added_line(source_line(index).expect("line number"), text)
                }))
                .collect(),
        )
    }

    fn app() -> (tempfile::TempDir, TestApp) {
        let (dir, mut app) = crate::app::tests::history_app(0);
        app.status.focus = Focus::Diff;
        app.diff.open(crate::app::tests::loaded_status_diff(
            "notes.md",
            diff(&["first", "paragraph", "", "second", ""]),
        ));
        app.diff.selected = 1;
        // Without a pending refresh, only the key handling keeps these tests from staging.
        app.refresh.status_in_flight = false;
        (dir, app)
    }

    #[test]
    fn brackets_cannot_stage_and_escape_clears_selection_before_leaving() {
        let (_dir, mut app) = app();
        app.type_text("[a");
        assert!(!app.operations.has_queued_writes());
        app.type_text("vj");
        assert_eq!(app.preview_selection(), Some((1, 2)));
        app.press(KeyCode::Esc);
        assert!(app.preview_selection().is_none());
        assert_eq!(app.status.focus, Focus::Diff);
        app.press(KeyCode::Esc);
        assert_eq!(app.status.focus, Focus::Unstaged);
    }

    #[test]
    fn rejected_ranges_keep_the_selection() {
        let (_dir, mut app) = app();
        app.diff.visual_anchor = Some(0);
        app.diff.selected = 2;
        app.type_text("n");
        assert!(app.foreground.note_editor().is_none());
        assert_eq!(app.diff.visual_anchor, Some(0));
        assert!(app.chrome.message().unwrap().contains("numbered lines"));
        app.view = View::Files;
        app.files.source_focus = true;
        let request = app.files.request.clone();
        assert!(reducer(&mut app, 0).complete_files(FileLoad::Loaded {
            request,
            paths: vec![b"notes.md".to_vec()],
            path: Some(b"notes.md".to_vec()),
            content: Content::Source(Source {
                lines: vec!["remaining".into()],
                text: "remaining".into(),
                snapshot: 2,
            }),
        }));
        app.files.visual = Some(99);
        app.type_text("n");
        assert!(app.foreground.note_editor().is_none());
        assert_eq!(app.files.visual, Some(99));
        assert!(
            app.chrome
                .message()
                .unwrap()
                .contains("no longer available")
        );
    }
}
