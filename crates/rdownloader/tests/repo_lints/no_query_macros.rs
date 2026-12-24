//! No checked query macro of sqlx in a Rust source (RD-1650-02): `query!`, `query_as!`,
//! `query_scalar!`, their `query_file` forms and the `_unchecked` ones. They need a database or the
//! offline data under `.sqlx/` at build time, and `cargo sqlx prepare --check` to hold that data
//! to the schema. This project uses the functions (`sqlx::query(…)`, `sqlx::query_as(…)`), whose
//! statements the tests run against a real database, so neither `check.sh` nor CI has a step for
//! the data. `sqlx::migrate!` reads files alone and is no part of this.

use std::path::{Path, PathBuf};

use crate::workspace_root;

const ROOTS: &[&str] = &["crates", "plugins"];
/// This file names the macros in its own test.
const SELF: &str = "crates/rdownloader/tests/repo_lints/no_query_macros.rs";
const MACROS: &[&str] = &[
    "query",
    "query_as",
    "query_scalar",
    "query_file",
    "query_file_as",
    "query_file_scalar",
];

/// The first query macro a line invokes, by its name; a line that is a comment invokes none.
fn query_macro(line: &str) -> Option<&str> {
    if line.trim_start().starts_with("//") {
        return None;
    }
    line.match_indices('!').find_map(|(bang, _)| {
        if !line[bang + 1..].trim_start().starts_with(['(', '[', '{']) {
            return None;
        }
        let before = &line[..bang];
        let start = before
            .rfind(|c: char| !c.is_alphanumeric() && c != '_')
            .map_or(0, |at| {
                at + before[at..].chars().next().map_or(1, char::len_utf8)
            });
        let name = &before[start..];
        let checked = name.strip_suffix("_unchecked").unwrap_or(name);
        MACROS.contains(&checked).then_some(name)
    })
}

fn rust_sources(directory: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("read dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == "target") {
                continue;
            }
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_source_uses_a_query_macro() {
    let root = workspace_root();
    let mut sources = Vec::new();
    for dir in ROOTS {
        rust_sources(&root.join(dir), &mut sources);
    }
    assert!(sources.len() > 50, "expected to scan the workspace sources");
    let mut offenders = Vec::new();
    for path in &sources {
        let relative = path.strip_prefix(&root).expect("relative");
        // `Path` equality compares components, so the `/` spelling matches a Windows `\`.
        if relative == Path::new(SELF) {
            continue;
        }
        let text = std::fs::read_to_string(path).expect("read a Rust source");
        for (number, line) in text.lines().enumerate() {
            if let Some(name) = query_macro(line) {
                offenders.push(format!("{}:{}: {name}!", relative.display(), number + 1));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "use the function of the same name; nothing checks the macro's offline data here:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn a_query_macro_is_told_from_the_function_and_from_migrate() {
    assert_eq!(
        query_macro("let row = sqlx::query!(\"SELECT 1\")"),
        Some("query")
    );
    assert_eq!(
        query_macro("    query_as!(Row, \"SELECT 1\")"),
        Some("query_as")
    );
    assert_eq!(
        query_macro("sqlx::query_file_scalar_unchecked!(\"a.sql\")"),
        Some("query_file_scalar_unchecked")
    );
    assert_eq!(query_macro("sqlx::query(\"SELECT 1\")"), None);
    assert_eq!(query_macro("sqlx::migrate!()"), None);
    assert_eq!(query_macro("if query != (1) {"), None);
    assert_eq!(query_macro("my_query!(1)"), None);
    assert_eq!(query_macro("//! never `sqlx::query!(…)`"), None);
}
