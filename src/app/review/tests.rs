mod state {
    use crate::app::review::state::*;
    #[test]
    fn source_ranges_require_the_entire_excerpt_and_ignore_diff_refresh() {
        let mut review = Review::default();
        review.add(
            "note".into(),
            Target::Source {
                path: "a".into(),
                range: Some((1, 2)),
            },
            Some(Anchor {
                side: Side::New,
                start: 1,
                end: 2,
                excerpt: "one\ntwo".into(),
                excerpt_offset: 0,
                context_before: None,
                context_after: None,
                stale: false,
            }),
        );
        review.reconcile("a", &[]);
        assert!(!review.notes()[0].anchor.as_ref().unwrap().stale);
        review.reconcile_source("a", Some(&["prefix".into(), "one".into(), "two".into()]));
        assert!(matches!(
            review.notes()[0].target,
            Target::Source {
                range: Some((2, 3)),
                ..
            }
        ));
        review.reconcile_source("a", Some(&["one".into(), "edited".into()]));
        assert!(review.notes()[0].stale);
        assert_eq!(
            review.notes()[0].anchor.as_ref().unwrap().excerpt,
            "one\ntwo"
        );
        assert!(
            markdown(review.draft())
                .unwrap()
                .contains("(source) (stale)")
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
            review.add("note".into(), Target::File { path }, None);
        }
        let exported = markdown(review.draft()).unwrap();
        assert!(exported.contains("`bb9346cb:apps/gritui/Cargo.toml`"));
        assert!(exported.contains(&format!("`{id}:{path}`")));
        review.mark_commit_stale(id);
        assert!(review.notes()[0].stale);
        assert!(!review.notes()[1].stale);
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
    fn reconciliation_preserves_only_unique_excerpt() {
        let mut review = Review::default();
        review.add(
            "note".into(),
            Target::Lines {
                path: ReviewPath::Status("a".into()),
                side: Side::New,
                start: 2,
                end: 2,
            },
            Some(Anchor {
                side: Side::New,
                start: 2,
                end: 2,
                excerpt: "x".into(),
                excerpt_offset: 0,
                context_before: None,
                context_after: None,
                stale: false,
            }),
        );
        review.reconcile("a", &[(Side::New, 4, "x".into())]);
        assert!(matches!(
            review.notes()[0].target,
            Target::Lines {
                start: 4,
                end: 4,
                ..
            }
        ));
        review.reconcile(
            "a",
            &[(Side::New, 4, "x".into()), (Side::New, 5, "x".into())],
        );
        assert!(review.notes()[0].anchor.as_ref().unwrap().stale);
    }

    #[test]
    fn unavailable_content_stales_non_file_notes_only() {
        let mut review = Review::default();
        review.add(
            "file".into(),
            Target::File {
                path: ReviewPath::Status("a".into()),
            },
            None,
        );
        review.add(
            "lines".into(),
            Target::Lines {
                path: ReviewPath::Status("a".into()),
                side: Side::New,
                start: 1,
                end: 1,
            },
            None,
        );
        review.mark_content_unavailable("a");
        assert!(!review.notes()[0].stale);
        assert!(review.notes()[1].stale);
    }
}

mod update {
    use crate::app::View;
    use crate::app::review::source_line;
    use crate::app::status::Focus;
    use crate::app::tests::TestApp;
    use crate::repository::Completion;
    use crate::repository::DiffLine;
    use crate::repository::DiffLinePosition;
    use crate::repository::DiffLineType;
    use crate::repository::FileDiff;
    use crate::repository::Hunk;
    use crate::repository::StatusDiff;
    use crate::repository::files::Content;
    use crate::repository::files::Mode;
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
        FileDiff {
            hunks: vec![Hunk {
                header_hash: 42,
                lines: std::iter::once(DiffLine {
                    line_type: DiffLineType::Header,
                    content: "@@ -0,0 +1,5 @@".into(),
                    ..Default::default()
                })
                .chain(text.iter().enumerate().map(|(index, text)| DiffLine {
                    line_type: DiffLineType::Add,
                    content: (*text).into(),
                    position: DiffLinePosition {
                        old_lineno: None,
                        new_lineno: Some(source_line(index)),
                    },
                }))
                .collect(),
            }],
            lines: text.len() + 1,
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
        assert!(app.notes.editor.is_none());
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
        app.files.request.mode = Mode::Source;
        app.files.path = Some("notes.md".into());
        app.files.content = Content::Source(crate::repository::files::Source {
            lines: vec!["remaining".into()],
            text: "remaining".into(),
            snapshot: 2,
        });
        app.files.selected = 0;
        app.files.visual = Some(99);
        press(&mut app, "n");
        assert!(app.notes.editor.is_none());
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
            app.request_selected_diff();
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
