use std::path::{Path, PathBuf};

use crate::Result;
use color_eyre::eyre::{WrapErr, eyre};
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

    pub fn find_file(&self, relative: &Path) -> Option<PathBuf> {
        self.roots
            .iter()
            .map(|root| root.join(relative))
            .find(|path| path.exists())
    }

    pub fn languages_path(&self) -> Option<PathBuf> {
        self.roots
            .iter()
            .filter_map(|root| {
                root.canonicalize()
                    .ok()?
                    .parent()
                    .map(|parent| parent.join("languages.toml"))
            })
            .find(|path| path.is_file())
    }

    pub fn load_grammar(&self, name: &str) -> Result<Grammar> {
        let mut relative = PathBuf::from("grammars").join(name);
        relative.set_extension(DYLIB_EXT);
        let path = self.find_file(&relative).ok_or_else(|| {
            eyre!("no compiled grammar for '{name}' (looked for grammars/{name}.{DYLIB_EXT})")
        })?;
        // SAFETY: Helix grammars export the expected constructor; Grammar::new checks the ABI.
        unsafe { Grammar::new(name, &path) }
            .wrap_err(format!("loading grammar '{name}' from {}", path.display()))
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
            .prefix("tuigit-runtime-")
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
            runtime.languages_path().unwrap(),
            base.join("real/languages.toml")
        );
        drop(temp);
    }
}
