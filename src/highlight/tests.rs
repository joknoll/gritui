mod highlighter {
    use crate::highlight::highlighter::*;

    #[test]
    fn converts_byte_ranges_to_lines() {
        let style = SyntaxStyle {
            bold: true,
            ..SyntaxStyle::default()
        };
        for (source, range, expected) in [
            ("ab\ncd", (1, 4), vec![(0, 1, 2), (1, 0, 1)]),
            ("ab\r\ncd", (0, 6), vec![(0, 0, 2), (1, 0, 2)]),
            ("éx", (0, 3), vec![(0, 0, 3)]),
        ] {
            let lines = to_lines(source, vec![(range.0, range.1, style)]);
            let actual: Vec<_> = lines
                .iter()
                .enumerate()
                .flat_map(|(line, spans)| {
                    spans.iter().map(move |span| (line, span.start, span.end))
                })
                .collect();
            assert_eq!(actual, expected);
            assert!(lines.iter().flatten().all(|span| span.style.bold));
        }
    }
}

#[cfg(unix)]
mod helix_runtime {
    use crate::highlight::helix_runtime::*;
    use std::path::Path;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn ordered_lookup_and_symlinked_adjacent_languages() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let first = base.join("first/runtime");
        let real = base.join("real/runtime");
        fs::create_dir_all(first.join("queries")).unwrap();
        fs::create_dir_all(real.join("queries")).unwrap();
        fs::write(first.join("queries/hit"), "first").unwrap();
        fs::write(real.join("queries/hit"), "second").unwrap();
        fs::write(base.join("real/languages.toml"), "language = []").unwrap();
        let linked = base.join("linked-runtime");
        symlink(&real, &linked).unwrap();
        let runtime = HelixRuntime {
            roots: vec![first, linked],
        };
        assert_eq!(
            fs::read_to_string(runtime.find_file(Path::new("queries/hit")).unwrap()).unwrap(),
            "first"
        );
        assert_eq!(
            runtime.languages_path(None).unwrap(),
            base.join("real/languages.toml")
        );
    }

    #[test]
    fn user_overrides_do_not_shadow_the_full_registry() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home/helix");
        let installed = temp.path().join("installed");
        fs::create_dir_all(home.join("runtime/queries")).unwrap();
        fs::create_dir_all(installed.join("runtime")).unwrap();
        let user = home.join("languages.toml");
        let registry = installed.join("languages.toml");
        fs::write(&user, "[[language]]\nname = \"typescript\"\n").unwrap();
        fs::write(
            &registry,
            "[[language]]\nname = \"rust\"\nfile-types = [\"rs\"]\n",
        )
        .unwrap();
        fs::write(home.join("runtime/queries/hit"), "user query").unwrap();
        let runtime = HelixRuntime {
            roots: vec![home.join("runtime"), installed.join("runtime")],
        };

        assert_eq!(runtime.languages_path(Some(&user)), Some(registry));
        assert_eq!(
            runtime.find_file(Path::new("queries/hit")),
            Some(home.join("runtime/queries/hit"))
        );

        let user_link = temp.path().join("user-languages.toml");
        symlink(&user, &user_link).unwrap();
        assert_eq!(
            runtime.languages_path(Some(&user_link)),
            runtime.languages_path(Some(&user))
        );
    }

    #[test]
    fn user_overrides_alone_are_not_a_base_registry() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("runtime")).unwrap();
        let user = temp.path().join("languages.toml");
        fs::write(&user, "[[language]]\nname = \"typescript\"\n").unwrap();
        let runtime = HelixRuntime {
            roots: vec![temp.path().join("runtime")],
        };

        assert_eq!(runtime.languages_path(Some(&user)), None);
    }
}

mod languages {
    use crate::highlight::{helix_runtime::HelixRuntime, languages::*};
    use std::path::Path;

    #[test]
    fn glob_matching() {
        // Bare filename patterns, at any depth or as the whole path.
        assert!(glob_match("Makefile", "Makefile"));
        assert!(glob_match("Makefile", "src/Makefile"));
        assert!(!glob_match("Makefile", "makefile"));
        assert!(!glob_match("Makefile", "notMakefile"));
        // `*` anywhere, including patterns Helix ships.
        assert!(glob_match("*.toml", "dir/Cargo.toml"));
        assert!(glob_match(".*ignore", ".gitignore"));
        assert!(glob_match(".env.*", "repo/.env.local"));
        assert!(glob_match("_environment-*", "_environment-prod"));
        assert!(!glob_match("*.rs", "main.py"));
        // Path-qualified patterns match trailing components.
        assert!(glob_match(".git/config", "repo/.git/config"));
        assert!(glob_match(".git/config", ".git/config"));
        assert!(!glob_match(".git/config", "config"));
        assert!(glob_match(
            ".git/modules/*/config",
            ".git/modules/sub/config"
        ));
        // Absolute patterns anchor to the whole path.
        assert!(glob_match("/etc/hosts", "/etc/hosts"));
        assert!(!glob_match("/etc/hosts", "/home/x/etc/hosts"));
    }

    fn detection_loader() -> Loader {
        let config = r#"
    [[language]]
    name = "yaml"
    file-types = ["yml", "yaml"]

    [[language]]
    name = "docker-compose"
    grammar = "yaml"
    file-types = [{ glob = "docker-compose.yml" }, { glob = "docker-compose.yaml" }]

    [[language]]
    name = "gitignore"
    file-types = [{ glob = ".*ignore" }]

    [[language]]
    name = "git-config"
    file-types = [{ glob = ".git/config" }]
    "#;
        Loader::new(HelixRuntime::new(), toml::from_str(config).unwrap()).unwrap()
    }

    #[test]
    fn globs_take_precedence_over_extensions() {
        let loader = detection_loader();
        let lang = |name: &str| loader.language_for_name(name).unwrap();

        // The glob beats the `yml` extension, at any depth.
        assert_eq!(
            loader.language_for_filename(Path::new("docker-compose.yml")),
            Some(lang("docker-compose"))
        );
        assert_eq!(
            loader.language_for_filename(Path::new("deploy/docker-compose.yml")),
            Some(lang("docker-compose"))
        );
        // Extension fallback still works.
        assert_eq!(
            loader.language_for_filename(Path::new("ci.yml")),
            Some(lang("yaml"))
        );
        // Wildcard and path-qualified globs.
        assert_eq!(
            loader.language_for_filename(Path::new(".gitignore")),
            Some(lang("gitignore"))
        );
        assert_eq!(
            loader.language_for_filename(Path::new("repo/.git/config")),
            Some(lang("git-config"))
        );
        assert_eq!(loader.language_for_filename(Path::new("config")), None);
    }

    #[test]
    fn merge_overrides_by_name_and_appends() {
        let base = r#"
    [[language]]
    name = "rust"
    grammar = "rust"
    scope = "source.rust"
    file-types = ["rs"]
    "#;
        let user = r#"
    [[language]]
    name = "rust"
    grammar = "rust-custom"

    [[language]]
    name = "quipu"
    grammar = "quipu"
    "#;
        let merged = merge_configs(base, Some(user)).unwrap();
        let langs = merged["language"].as_array().unwrap();
        assert_eq!(langs.len(), 2, "override merges, new language appends");

        let rust = &langs[0];
        // overlay wins for overlapping keys...
        assert_eq!(rust["grammar"].as_str(), Some("rust-custom"));
        // ...but base-only keys are preserved.
        assert_eq!(rust["scope"].as_str(), Some("source.rust"));

        assert_eq!(langs[1]["name"].as_str(), Some("quipu"));

        let loader = Loader::new(HelixRuntime::new(), merged).unwrap();
        let rust = loader.language_for_name("rust").unwrap();
        assert_eq!(
            loader.language_for_filename(Path::new("main.rs")),
            Some(rust)
        );
        assert_eq!(loader.langs[rust.idx()].grammar, "rust-custom");
    }
}

mod theme {
    use crate::highlight::{SyntaxStyle, theme::*};
    use toml::Value;

    #[test]
    fn resolution_preserves_foreground_modifiers_and_ignores_background() {
        let value: Value = toml::from_str(r##"
    scope = { fg = "base", modifiers = ["italic"] }
    "scope.inner" = { fg = "#010203", bg = "#ffffff", modifiers = ["bold", "dim", "crossed_out", "underlined"] }
    [palette]
    base = "#040506"
    "##).unwrap();
        let theme = Theme::from_table(value.as_table().unwrap());
        assert_eq!(theme.resolve("scope.other").foreground, Some((4, 5, 6)));
        let inner = theme.resolve("scope.inner.deep");
        assert_eq!(inner.foreground, Some((1, 2, 3)));
        assert!(inner.bold && inner.dim && inner.crossed_out && inner.underline);
        assert_eq!(
            Theme::embedded_dark_plus().resolve("ui.background"),
            SyntaxStyle::default()
        );
    }
}
