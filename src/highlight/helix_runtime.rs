use std::path::{Path, PathBuf};

use super::{HighlightError, HighlightResult};
use rootcause::{Report, handlers::Debug as DebugContext, prelude::ResultExt};
use tree_house::tree_sitter::Grammar;

#[cfg(target_os = "macos")]
const DYLIB_EXT: &str = "dylib";
#[cfg(all(unix, not(target_os = "macos")))]
const DYLIB_EXT: &str = "so";
#[cfg(windows)]
const DYLIB_EXT: &str = "dll";

pub(crate) struct HelixRuntime {
    pub(super) roots: Vec<PathBuf>,
}

impl HelixRuntime {
    pub(super) fn new() -> Self {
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

    pub(super) fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub(super) fn find_file(&self, relative: &Path) -> Option<PathBuf> {
        self.roots
            .iter()
            .map(|root| root.join(relative))
            .find(|path| path.exists())
    }

    pub(super) fn languages_path(&self, user_languages: Option<&Path>) -> Option<PathBuf> {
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

    pub(super) fn load_grammar(&self, name: &str) -> HighlightResult<Grammar> {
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

    pub(super) fn read_query(&self, language: &str, filename: &str) -> String {
        tree_house::read_query(language, |inherited| {
            self.find_file(&PathBuf::from("queries").join(inherited).join(filename))
                .and_then(|path| std::fs::read_to_string(path).ok())
                .unwrap_or_default()
        })
    }
}

pub(super) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}
