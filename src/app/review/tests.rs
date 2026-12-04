mod state {
    use crate::app::review::state::*;
    #[test]
    fn undo_retains_the_latest_hundred_changes() {
        let mut review = Review::default();
        review
            .add("0".into(), Target::File { path: "a".into() }, None)
            .unwrap();
        for value in 1..=110 {
            review.edit(0, value.to_string()).unwrap();
        }
        review.undo();
        assert_eq!(review.draft.notes[0].text, "109");
        for _ in 0..99 {
            review.undo();
        }
        assert_eq!(review.draft.notes[0].text, "10");
        review.undo();
        assert_eq!(review.draft.notes[0].text, "10");
        review.redo();
        assert_eq!(review.draft.notes[0].text, "11");
    }

    #[test]
    fn source_ranges_require_the_entire_excerpt_and_ignore_diff_refresh() {
        let mut review = Review::default();
        review
            .add(
                "note".into(),
                Target::Source {
                    path: "a".into(),
                    range: Some((1, 2)),
                },
                Some(Anchor {
                    path: "a".into(),
                    side: Side::New,
                    start: 1,
                    end: 2,
                    excerpt: "one\ntwo".into(),
                    excerpt_offset: 0,
                    context_before: None,
                    context_after: None,
                    snapshot: 1,
                    stale: false,
                }),
            )
            .unwrap();
        review.reconcile("a", 2, &[]);
        assert!(!review.draft.notes[0].anchor.as_ref().unwrap().stale);
        review.reconcile_source(
            "a",
            Some((&["prefix".into(), "one".into(), "two".into()], 3)),
        );
        assert!(matches!(
            review.draft.notes[0].target,
            Target::Source {
                range: Some((2, 3)),
                ..
            }
        ));
        review.reconcile_source("a", Some((&["one".into(), "edited".into()], 4)));
        assert!(review.draft.notes[0].stale);
        assert_eq!(
            review.draft.notes[0].anchor.as_ref().unwrap().excerpt,
            "one\ntwo"
        );
        assert!(
            markdown(&review.draft)
                .unwrap()
                .contains("(source) (stale)")
        );
    }

    #[test]
    fn history_paths_keep_full_identity_but_render_short_hashes() {
        let path = "bb9346cb9f52e8ff950c630745cb9e69394fc8c2:apps/gritui/Cargo.toml";
        assert_eq!(display_path(path), "bb9346cb:apps/gritui/Cargo.toml");
        assert_eq!(
            display_path("apps/gritui/Cargo.toml"),
            "apps/gritui/Cargo.toml"
        );
    }

    #[test]
    fn reconciliation_preserves_only_unique_excerpt() {
        let mut review = Review::default();
        review
            .add(
                "note".into(),
                Target::Lines {
                    path: "a".into(),
                    side: Side::New,
                    start: 2,
                    end: 2,
                },
                Some(Anchor {
                    path: "a".into(),
                    side: Side::New,
                    start: 2,
                    end: 2,
                    excerpt: "x".into(),
                    excerpt_offset: 0,
                    context_before: None,
                    context_after: None,
                    snapshot: 1,
                    stale: false,
                }),
            )
            .unwrap();
        review.reconcile("a", 2, &[(Side::New, 4, "x".into())]);
        assert!(matches!(
            review.draft.notes[0].target,
            Target::Lines {
                start: 4,
                end: 4,
                ..
            }
        ));
        review.reconcile(
            "a",
            3,
            &[(Side::New, 4, "x".into()), (Side::New, 5, "x".into())],
        );
        assert!(review.draft.notes[0].anchor.as_ref().unwrap().stale);
    }

    #[test]
    fn unique_rename_retargets_note_and_anchor() {
        let mut review = Review::default();
        review
            .add(
                "note".into(),
                Target::Lines {
                    path: "old".into(),
                    side: Side::New,
                    start: 1,
                    end: 1,
                },
                Some(Anchor {
                    path: "old".into(),
                    side: Side::New,
                    start: 1,
                    end: 1,
                    excerpt: "x".into(),
                    excerpt_offset: 0,
                    context_before: None,
                    context_after: None,
                    snapshot: 1,
                    stale: false,
                }),
            )
            .unwrap();
        review.reconcile_renames(&[("old".into(), "new".into())]);
        assert!(
            matches!(&review.draft.notes[0].target, Target::Lines { path, .. } if path == "new")
        );
        assert_eq!(review.draft.notes[0].anchor.as_ref().unwrap().path, "new");
    }

    #[test]
    fn unavailable_content_stales_non_file_notes_only() {
        let mut review = Review::default();
        review
            .add("file".into(), Target::File { path: "a".into() }, None)
            .unwrap();
        review
            .add(
                "hunk".into(),
                Target::Hunk {
                    path: "a".into(),
                    header: 1,
                },
                None,
            )
            .unwrap();
        review.mark_content_unavailable("a");
        assert!(!review.draft.notes[0].stale);
        assert!(review.draft.notes[1].stale);
    }
}

mod update {
    use crate::app::View;
    use crate::app::history::HistoryFocus;
    use crate::app::review::Side;
    use crate::app::review::Target;
    use crate::app::review::source_line;
    use crate::app::review::update::*;
    use crate::app::status::Focus;
    use crate::app::tests::TestApp;
    use crate::repository::Completion;
    use crate::repository::DiffKey;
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
        app.diff.key = Some(DiffKey {
            path: "notes.md".into(),
            staged: false,
        });
        app.diff.file = Some(diff(&["first", "paragraph", "", "second", ""]));
        app.diff.selected = 1;
        // Without a pending refresh, only the key handling keeps these tests from staging.
        app.refresh.status_in_flight = false;
        (dir, app)
    }

    #[test]
    fn paragraph_objects_select_code_then_open_the_correct_comment_in_every_preview() {
        let (_dir, mut app) = app();
        for (view, source) in [
            (View::Status, false),
            (View::History, false),
            (View::Files, false),
            (View::Files, true),
        ] {
            app.view = view;
            app.history.detail = true;
            app.history.focus = HistoryFocus::Diff;
            app.files.source_focus = true;
            app.files.path = Some("notes.md".into());
            app.files.history_selected = 0;
            app.files.selected = usize::from(!source);
            app.diff.selected = 1;
            app.files.request.mode = if source { Mode::Source } else { Mode::History };
            app.files.content = if source {
                Content::Source(crate::repository::files::Source {
                    lines: ["first", "paragraph", "", "second", ""]
                        .map(str::to_owned)
                        .to_vec(),
                    text: "first\nparagraph\n\nsecond\n".into(),
                    snapshot: 1,
                })
            } else {
                Content::History(vec![crate::repository::files::FileCommit {
                    id: "a".repeat(40),
                    author: "A".into(),
                    subject: "Subject".into(),
                }])
            };
            app.files.history_diff = app.diff.file.clone();
            press(&mut app, "map");
            assert_eq!(
                app.preview_selection(),
                Some(if source { (0, 2) } else { (1, 3) })
            );
            press(&mut app, "n");
            let editor = app.notes.editor.take().expect("paragraph comment editor");
            if source {
                assert!(matches!(
                    editor.target,
                    Target::Source {
                        range: Some((1, 3)),
                        ..
                    }
                ));
            } else {
                assert!(matches!(
                    &editor.target,
                    Target::Lines {
                        side: Side::New,
                        start: 1,
                        end: 3,
                        ..
                    }
                ));
                if view == View::Files {
                    assert!(
                        matches!(&editor.target, Target::Lines { path, .. } if path == &format!("{}:notes.md", "a".repeat(40)))
                    );
                    app.review
                        .add("paragraph comment".into(), editor.target, editor.anchor)
                        .unwrap();
                    let id = app.review.draft.notes.last().unwrap().id;
                    assert!(app.matching_note_ids().contains(&id));
                    press(&mut app, "e");
                    assert_eq!(app.notes.editor.take().unwrap().text, "paragraph comment");
                    app.review.delete(id);
                }
            }
            // On an empty separator, inner selects the following paragraph.
            press(&mut app, "mip");
            assert_eq!(
                app.preview_selection(),
                Some(if source { (3, 3) } else { (4, 4) })
            );
            press(&mut app, ";");
        }
    }

    #[test]
    fn paragraph_boundaries_keep_spaces_and_stop_at_diff_side_hunk_and_number_gaps() {
        let mut fixture = diff(&["first", "   ", "last", "", "", "next"]);
        let rows = diff_preview_lines(&fixture);
        assert_eq!(paragraph(&rows, 2, false), Some((1, 3)));
        assert_eq!(paragraph(&rows, 2, true), Some((1, 5)));
        assert_eq!(paragraph(&rows, 5, false), Some((6, 6)));
        assert_eq!(paragraph(&rows, 0, true), None);
        fixture.hunks[0].lines[2].line_type = DiffLineType::Delete;
        fixture.hunks[0].lines[2].position = DiffLinePosition {
            old_lineno: Some(2),
            new_lineno: None,
        };
        assert_eq!(
            paragraph(&diff_preview_lines(&fixture), 1, true),
            Some((1, 1))
        );
        assert_eq!(
            paragraph(&diff_preview_lines(&fixture), 2, true),
            Some((2, 2))
        );
        fixture.hunks[0].lines[2].line_type = DiffLineType::Add;
        fixture.hunks[0].lines[2].position.new_lineno = Some(20);
        assert_eq!(
            paragraph(&diff_preview_lines(&fixture), 1, true),
            Some((1, 1))
        );
        fixture.hunks.push(Hunk {
            header_hash: 43,
            lines: vec![DiffLine {
                line_type: DiffLineType::Add,
                content: "another hunk".into(),
                position: DiffLinePosition {
                    new_lineno: Some(7),
                    old_lineno: None,
                },
            }],
        });
        assert_eq!(
            paragraph(&diff_preview_lines(&fixture), 6, true),
            Some((6, 6))
        );
        let empty = diff(&[]);
        let rows = diff_preview_lines(&empty);
        assert_eq!(paragraph(&rows, 0, false), None);
    }

    #[test]
    fn prefixes_cannot_stage_or_push_and_escape_clears_selection_before_leaving() {
        let (_dir, mut app) = app();
        press(&mut app, "m");
        app.handle(key(KeyCode::Enter));
        assert_eq!(app.operations.queued_writes, 0);
        press(&mut app, "mp");
        assert!(app.operations.current.is_none());
        press(&mut app, "mO");
        assert!(app.notes.preview_prefix.is_none());
        app.review
            .add(
                "draft".into(),
                Target::File {
                    path: "notes.md".into(),
                },
                None,
            )
            .unwrap();
        app.review.undo();
        press(&mut app, "m");
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('r'),
            KeyModifiers::CONTROL,
        )));
        assert_eq!(app.review.draft.notes.len(), 0);
        press(&mut app, "ma");
        app.handle(key(KeyCode::Esc));
        assert!(app.notes.preview_prefix.is_none());
        assert_eq!(app.status.focus, Focus::Diff);
        press(&mut app, "[a");
        assert_eq!(app.operations.queued_writes, 0);
        press(&mut app, "mip");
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
        press(&mut app, "xx");
        assert_eq!(app.preview_selection(), Some((1, 2)));
        press(&mut app, ";]p");
        assert_eq!(app.diff.selected, 4);
        press(&mut app, "[p");
        assert_eq!(app.diff.selected, 1);
        press(&mut app, "ge");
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
            app.complete(Completion::Diff {
                generation: app.refresh.generation,
                key: app.diff.key.clone().unwrap(),
                result: Ok(StatusDiff {
                    diff: app.diff.file.clone().unwrap(),
                    stage_snapshot: None,
                    discard_snapshot: None,
                }),
            });
            assert_eq!(app.diff.selected, 0); // confirms the completion was accepted
        };
        press(&mut app, "ma");
        refresh(&mut app);
        press(&mut app, "p");
        assert!(app.operations.current.is_none());
        assert_eq!(app.operations.queued_writes, 0);
        assert!(app.notes.preview_prefix.is_none());
        press(&mut app, "[");
        refresh(&mut app);
        app.handle(key(KeyCode::Enter));
        assert_eq!(app.operations.queued_writes, 0);
        assert!(app.notes.pending_navigation.is_none());
        press(&mut app, "ma");
        app.status.focus = Focus::Unstaged;
        press(&mut app, "p");
        assert!(app.operations.current.is_none());
    }
}
