use std::path::{Path, PathBuf};

use super::{HighlightError, Result};
use rootcause::{Report, handlers::Debug as DebugContext, prelude::ResultExt};
use tree_house::tree_sitter::Grammar;

#[cfg(target_os = "macos")]
const DYLIB_EXT: &str = "dylib";
#[cfg(all(unix, not(target_os = "macos")))]
const DYLIB_EXT: &str = "so";
#[cfg(windows)]
const DYLIB_EXT: &str = "dll";

pub struct Runtime {
    roots: Vec<PathBuf>,
}

impl Runtime {
    pub fn new() -> Self {
        let mut roots = Vec::new();
        // `just runtime` installs GritUI's own copy; Helix installs remain fallbacks.
        if let Some(data) = dirs::data_dir() {
            let root = data.join("gritui/helix/runtime");
            if root.is_dir() {
                roots.push(root);
            }
        }
        if let Some(home) = home_dir() {
            let root = home.join(".config/helix/runtime");
            if root.is_dir() {
                roots.push(root);
            }
        }
        if let Some(path) = std::env::var_os("HELIX_RUNTIME") {
            let root = PathBuf::from(path);
            if root.is_dir() {
                roots.push(root);
            }
        }
        Self { roots }
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    fn find_file(&self, relative: &Path) -> Option<PathBuf> {
        self.roots
            .iter()
            .map(|root| root.join(relative))
            .find(|path| path.exists())
    }

    pub fn languages_path(&self, user_languages: Option<&Path>) -> Option<PathBuf> {
        let user_languages = user_languages.and_then(|path| path.canonicalize().ok());
        self.roots
            .iter()
            .filter_map(|root| {
                root.canonicalize()
                    .ok()?
                    .parent()
                    .map(|parent| parent.join("languages.toml"))
            })
            // User overrides are not a standalone language registry.
            .find(|path| {
                path.is_file()
                    && user_languages
                        .as_ref()
                        .is_none_or(|user| path.canonicalize().ok().as_ref() != Some(user))
            })
    }

    pub fn load_grammar(&self, name: &str) -> Result<Grammar> {
        let mut relative = PathBuf::from("grammars").join(name);
        relative.set_extension(DYLIB_EXT);
        let path = self.find_file(&relative).ok_or_else(|| {
            Report::<HighlightError>::new(HighlightError::MissingGrammar(name.into()))
                .attach(relative.display().to_string())
        })?;
        // SAFETY: The selected Helix runtime supplies trusted native grammar libraries with the tree-sitter constructor ABI.
        unsafe { Grammar::new(name, &path) }
            .map_err(Report::<_>::new_custom::<DebugContext>)
            .context_with(|| HighlightError::GrammarLoad(name.into()))
            .attach_with(|| path.display().to_string())
    }

    pub fn read_query(&self, language: &str, filename: &str) -> String {
        tree_house::read_query(language, |inherited| {
            self.find_file(&PathBuf::from("queries").join(inherited).join(filename))
                .and_then(|path| std::fs::read_to_string(path).ok())
                .unwrap_or_default()
        })
    }
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn ordered_lookup_and_symlinked_adjacent_languages() {
        let temp = tempfile::Builder::new()
            .prefix("gritui-runtime-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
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
        let runtime = Runtime {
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
        drop(temp);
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
        let runtime = Runtime {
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
        let runtime = Runtime {
            roots: vec![temp.path().join("runtime")],
        };

        assert_eq!(runtime.languages_path(Some(&user)), None);
    }
}
