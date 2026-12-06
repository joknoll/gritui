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
    fn ranges_validate_coordinates_and_evidence() {
        let diff = |range, excerpt_line| {
            Target::diff_lines(
                ReviewPath::Status("a".into()),
                Side::New,
                range,
                excerpt_line,
                "x".into(),
                None,
                None,
            )
        };
        assert!(diff((0, 0), 0).is_none());
        assert!(diff((2, 1), 2).is_none());
        assert!(diff((1, 2), 3).is_none());
        assert!(diff((u32::MAX, u32::MAX), u32::MAX).is_some());
        let source = ["one".into(), "two".into()];
        assert!(Target::source_lines("a".into(), &source, 0, 2).is_none());
        assert!(Target::source_lines("a".into(), &source, 1, 0).is_none());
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
    fn history_paths_keep_full_identity_but_render_short_hashes() {
        use crate::app::{
            App, View,
            diff::{DiffPreview, DiffTarget},
            tests::{loaded_status_diff, unopened_settings},
        };
        use crate::repository::FileDiff;

        let id = "bb9346cb9f52e8ff950c630745cb9e69394fc8c2";
        let path = "apps/gritui/Cargo.toml";
        let commit = ReviewPath::Commit {
            id: id.into(),
            path: path.into(),
        };
        let status = ReviewPath::Status(format!("{id}:{path}"));
        let mut review = Review::default();
        for path in [commit, status] {
            review.add("note".into(), Target::File { path }).unwrap();
        }
        let exported = markdown(review.draft()).unwrap();
        assert!(exported.contains("`bb9346cb:apps/gritui/Cargo.toml`"));
        assert!(exported.contains(&format!("`{id}:{path}`")));
        review.mark_commit_stale(id);
        let [commit, status] = review.notes() else {
            panic!("expected two notes")
        };
        assert!(commit.is_stale());
        assert!(!status.is_stale());
        let mut app = App::new(unopened_settings(), View::Status, std::time::Instant::now());
        app.review = review;
        app.diff.open(loaded_status_diff(
            &format!("{id}:{path}"),
            FileDiff::default(),
        ));
        assert_eq!(app.note_positions(), [(0, 1)]);
        app.view = View::History;
        app.diff.open(DiffPreview::loaded(
            DiffTarget::Commit {
                revision: 0,
                id: id.into(),
                path: path.into(),
            },
            FileDiff::default(),
        ));
        assert_eq!(app.note_positions(), [(0, 0)]);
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
    }

    #[test]
    fn uniquely_relocated_diff_ranges_keep_the_legacy_boundaries() {
        let mut review = Review::default();
        let target = Target::diff_lines(
            ReviewPath::Status("f".into()),
            Side::New,
            (1, 4),
            4,
            "D".into(),
            Some("C".into()),
            None,
        )
        .unwrap();
        review.add("note".into(), target).unwrap();
        for (c, d, label) in [
            (1, 2, "f:0-3"),
            (u32::MAX - 1, u32::MAX, "f:4294967292-4294967295"),
        ] {
            review.reconcile(
                "f",
                &[(Side::New, c, "C".into()), (Side::New, d, "D".into())],
            );
            let note = review.notes().first().unwrap();
            assert!(!note.is_stale());
            assert!(note.marks_lines());
            assert!(markdown(review.draft()).unwrap().contains(label));
        }
    }

    #[test]
    fn dirty_compares_freshness_and_location_to_the_exported_snapshot() {
        let mut review = Review::default();
        review
            .add("note".into(), diff_target("a", (1, 1), 1))
            .unwrap();
        let exported = review.draft().clone();
        review.mark_exported(exported.clone());
        assert!(!review.dirty());
        review.reconcile("a", &[]);
        assert!(review.dirty());
        review.reconcile("a", &[(Side::New, 1, "x".into())]);
        assert!(!review.dirty());
        review.reconcile("a", &[(Side::New, 2, "x".into())]);
        review.mark_exported(exported); // completion acknowledges its own snapshot
        assert!(review.dirty());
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
    use crate::app::tests::{TestApp, reducer};
    use crate::repository::Completion;
    use crate::repository::DiffLine;
    use crate::repository::DiffLinePosition;
    use crate::repository::DiffLineType;
    use crate::repository::FileDiff;
    use crate::repository::Hunk;
    use crate::repository::StatusDiff;
    use crate::repository::files::{Content, FileLoad, Source};
    use crossterm::event::Event;
    use crossterm::event::KeyCode;
    use crossterm::event::KeyEvent;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn press(app: &mut TestApp, text: &str) {
        for ch in text.chars() {
            app.handle(key(KeyCode::Char(ch)));
        }
    }

    fn diff(text: &[&str]) -> FileDiff {
        let lines: Vec<_> = std::iter::once(DiffLine {
            line_type: DiffLineType::Header,
            content: "@@ -0,0 +1,5 @@".into(),
            ..Default::default()
        })
        .chain(text.iter().enumerate().map(|(index, text)| DiffLine {
            line_type: DiffLineType::Add,
            content: (*text).into(),
            position: DiffLinePosition {
                old_lineno: None,
                new_lineno: source_line(index),
            },
        }))
        .collect();
        FileDiff {
            lines: lines.len(),
            hunks: vec![Hunk {
                header_hash: 42,
                lines,
            }],
            ..Default::default()
        }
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
        press(&mut app, "[a");
        assert!(!app.operations.has_queued_writes());
        press(&mut app, "vj");
        assert_eq!(app.preview_selection(), Some((1, 2)));
        app.handle(key(KeyCode::Esc));
        assert!(app.preview_selection().is_none());
        assert_eq!(app.status.focus, Focus::Diff);
        app.handle(key(KeyCode::Esc));
        assert_eq!(app.status.focus, Focus::Unstaged);
    }

    #[test]
    fn line_selection_navigation_and_invalid_ranges_remain_predictable() {
        let (_dir, mut app) = app();
        press(&mut app, "vj");
        assert_eq!(app.preview_selection(), Some((1, 2)));
        press(&mut app, ";");
        assert!(app.preview_selection().is_none());
        press(&mut app, "G");
        assert_eq!(app.diff.selected, 5);
        press(&mut app, "gg");
        assert_eq!(app.diff.selected, 0);
        app.diff.visual_anchor = Some(0);
        app.diff.selected = 2;
        press(&mut app, "n");
        assert!(app.foreground.note_editor().is_none());
        assert_eq!(app.diff.visual_anchor, Some(0));
        assert!(
            app.chrome
                .message
                .as_ref()
                .unwrap()
                .contains("numbered lines")
        );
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
        app.files.set_selected(0);
        app.files.visual = Some(99);
        press(&mut app, "n");
        assert!(app.foreground.note_editor().is_none());
        assert_eq!(app.files.visual, Some(99));
        assert!(
            app.chrome
                .message
                .as_ref()
                .unwrap()
                .contains("no longer available")
        );
    }

    #[test]
    fn asynchronous_refresh_cannot_turn_pending_selection_keys_into_repository_actions() {
        let (_dir, mut app) = app();
        app.status.unstaged_tree.replace(
            [(
                b"notes.md".to_vec(),
                crate::repository::StatusItemType::Modified,
            )],
            crate::paths::Expansion::Expanded,
        );
        let refresh = |app: &mut TestApp| {
            reducer(app, 1).request_selected_diff();
            app.complete(Completion::Diff {
                request: app.diff.pending_status().unwrap().clone(),
                result: Ok(Box::new(StatusDiff {
                    diff: app.diff.file().unwrap().clone(),
                    stage_snapshot: None,
                    discard_snapshot: None,
                })),
            });
            assert_eq!(app.diff.selected, 0); // confirms the completion was accepted
        };
        press(&mut app, "[");
        refresh(&mut app);
        app.handle(key(KeyCode::Enter));
        assert!(!app.operations.has_queued_writes());
        assert!(app.notes.pending_navigation.is_none());
    }
}
