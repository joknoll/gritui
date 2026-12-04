//! Which grammar highlights a file, and our additions to arborium's queries.
use std::{borrow::Cow, path::Path, sync::Arc};

use arborium::{
    GrammarStore,
    advanced::{CompiledGrammar, GrammarConfig},
};

/// Additions to arborium's stock queries, which name fewer scopes than the Dark+ theme uses.
/// Later patterns win, so `before` holds fallbacks and `after` holds overrides.
struct QueryAdditions {
    name: &'static str,
    language: fn() -> arborium::tree_sitter::Language,
    highlights: &'static str,
    injections: &'static str,
    before: &'static str,
    after: &'static str,
}

const QUERY_ADDITIONS: &[QueryAdditions] = &[
    QueryAdditions {
        name: "rust",
        language: || arborium::lang_rust::language().into(),
        highlights: arborium::lang_rust::HIGHLIGHTS_QUERY,
        injections: arborium::lang_rust::INJECTIONS_QUERY,
        before: "(identifier) @variable",
        after: r#"
["if" "else" "match"] @keyword.control.conditional
["while" "loop"] @keyword.control.repeat
(for_expression "for" @keyword.control.repeat)
(for_expression "in" @keyword.control.repeat)
["return" "break" "continue"] @keyword.control.return
"use" @keyword.control.import
[(integer_literal) (float_literal)] @constant.numeric
((identifier) @constructor (#match? @constructor "^[A-Z]"))
"#,
    },
    QueryAdditions {
        name: "python",
        language: || arborium::lang_python::language().into(),
        highlights: arborium::lang_python::HIGHLIGHTS_QUERY,
        injections: arborium::lang_python::INJECTIONS_QUERY,
        before: "",
        after: r#"
["if" "elif" "else" "match" "case"] @keyword.control.conditional
["for" "while"] @keyword.control.repeat
["try" "except" "finally" "raise"] @keyword.control.exception
["return" "break" "continue" "yield"] @keyword.control.return
["import" "from"] @keyword.control.import
(import_statement name: (dotted_name (identifier) @namespace))
(import_from_statement module_name: (dotted_name (identifier) @namespace))
"#,
    },
];

/// The grammars arborium ships, with our query additions compiled in.
pub(super) fn grammar_store() -> Arc<GrammarStore> {
    let store = Arc::new(GrammarStore::new());
    for additions in QUERY_ADDITIONS {
        let highlights = format!(
            "{}\n{}\n{}",
            additions.before, additions.highlights, additions.after
        );
        let grammar = CompiledGrammar::new(GrammarConfig {
            language: (additions.language)(),
            highlights_query: &highlights,
            injections_query: additions.injections,
            locals_query: "",
        })
        .expect("query additions compile; covered by tests");
        store.insert(additions.name, Arc::new(grammar));
    }
    store
}

/// Arborium's queries mostly use nvim-treesitter capture names; the Dark+ theme uses Helix's.
pub(super) fn theme_scope(capture: &str) -> Cow<'_, str> {
    let capture = capture.strip_prefix('@').unwrap_or(capture);
    let (head, rest) = capture
        .split_once('.')
        .map_or((capture, ""), |(head, rest)| (head, rest));
    let renamed = match (head, rest) {
        ("property" | "field", _) | ("variable", "member") => "variable.other.member",
        ("parameter", _) => "variable.parameter",
        ("number" | "float", _) => "constant.numeric",
        ("boolean", _) => "constant.builtin.boolean",
        ("character", "") => "constant.character",
        ("escape", _) | ("string", "escape") => "constant.character.escape",
        ("string", "regex") => "string.regexp",
        ("include", _) | ("keyword", "import") => "keyword.control.import",
        ("conditional", _) | ("keyword", "conditional") => "keyword.control.conditional",
        ("repeat", _) | ("keyword", "repeat") => "keyword.control.repeat",
        ("exception", _) | ("keyword", "exception") => "keyword.control.exception",
        ("keyword", "return") => "keyword.control.return",
        ("keyword", "modifier") | ("storageclass", _) => "keyword.storage.modifier",
        ("keyword", "type") => "keyword.storage.type",
        ("method", _) => "function.method",
        ("function", "call") => "function",
        ("preproc", _) => "keyword.directive",
        ("module", _) => "namespace",
        ("text", "title") => "markup.heading",
        ("text", "literal") | ("markup", "inline") => "markup.raw",
        ("text", "uri") => "markup.link.url",
        ("text", "reference") => "markup.link.text",
        ("text", "emphasis") => "markup.italic",
        ("text", "strong") => "markup.bold",
        ("text", "strikethrough") => "markup.strikethrough",
        ("diff", "addition") => "diff.plus",
        ("diff", "deletion") => "diff.minus",
        _ => return capture.into(),
    };
    renamed.into()
}

/// The arborium language for a path: its extension, a well-known file name, then a
/// shebang interpreter.
pub(super) fn language_for(path: &Path, source: &str) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
    let by_name = match name.to_ascii_lowercase().as_str() {
        "makefile" | "gnumakefile" => Some("make"),
        "justfile" | ".justfile" => Some("just"),
        "dockerfile" | "containerfile" => Some("dockerfile"),
        "cargo.lock" => Some("toml"),
        ".bashrc" | ".bash_profile" | ".profile" | "pkgbuild" => Some("bash"),
        ".zshrc" | ".zprofile" => Some("zsh"),
        ".gitattributes" => Some("gitattributes"),
        "cmakelists.txt" => Some("cmake"),
        _ => None,
    };
    by_name
        .or_else(|| {
            name.contains('.')
                .then(|| arborium::detect_language(name))
                .flatten()
        })
        .or_else(|| shebang(source.lines().next().unwrap_or_default()))
}

fn shebang(line: &str) -> Option<&'static str> {
    let rest = line.strip_prefix("#!")?.trim_start();
    let mut tokens = rest.split_whitespace();
    let first = tokens.next()?;
    let interpreter = if first.rsplit('/').next() == Some("env") {
        tokens.find(|token| !token.starts_with('-'))?
    } else {
        first
    };
    let name = interpreter.rsplit('/').next()?;
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    Some(match name {
        "sh" | "bash" | "dash" | "ksh" => "bash",
        "zsh" => "zsh",
        "fish" => "fish",
        "python" => "python",
        "ruby" => "ruby",
        "node" | "deno" | "bun" => "javascript",
        "perl" => "perl",
        "lua" | "luajit" => "lua",
        "awk" | "gawk" => "awk",
        _ => return None,
    })
}
