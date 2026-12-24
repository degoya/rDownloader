//! What a tokio file was given is flushed before it is synced, resized or left (RD-1650-03).
//!
//! `tokio::fs::File` hands a write to another thread and reports its error with the next write or
//! with `flush`. `set_len`, `sync_all` and `sync_data` wait for the write and drop its error, and
//! so does the end of the file's life: on a full disk a file cut short counts as written. This
//! test reads every source of `crates/*/src` -- the vendored crates, test files and
//! `#[cfg(test)] mod name { … }` aside -- and refuses, function by function:
//!
//! - an awaited `set_len`, `sync_all` or `sync_data` on a file with no `flush` since its last
//!   write, or since it came into the function: a parameter or a field may have been written
//!   before. A file the function opened itself and did not write needs none.
//! - a file the function opened and wrote, and neither flushed nor handed on.
//!
//! std's files are not concerned: nothing awaits their calls. The scan reads from top to bottom
//! and knows no types, so a type of our own with an awaited `sync_data` is in `EXCEPTIONS`, with
//! the number of findings its file holds and why; the count may only go down.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    background_loops::is_test_file,
    unsafe_only_in_win32::{code_only, rust_sources},
    workspace_root,
};

const PART_FILE: &str =
    "rd_files::PartFile, over a std file: every write_at is awaited to its end and its error";

/// Calls that lose nothing: the file, its findings, and why.
const EXCEPTIONS: &[(&str, usize, &str)] = &[
    ("crates/rd-http/src/engine/write.rs", 1, PART_FILE),
    ("crates/rd-http/src/multisource.rs", 1, PART_FILE),
    ("crates/rd-http/src/range_source.rs", 1, PART_FILE),
    ("crates/rd-plugin-host/src/transfer/sink.rs", 1, PART_FILE),
    (
        "crates/rd-plugin-transfer/src/runner_resume.rs",
        1,
        "the file was opened two lines above to be emptied; nothing is written",
    ),
];

const WRITES: &[&str] = &[
    "write",
    "write_all",
    "write_all_buf",
    "write_buf",
    "write_vectored",
];
const SYNCS: &[&str] = &["set_len", "sync_all", "sync_data"];

/// One word or one other character of the code, with its line (1-based).
struct Token {
    text: String,
    line: usize,
}

fn is_word(text: &str) -> bool {
    text.chars().all(|c| c.is_alphanumeric() || c == '_') && !text.is_empty()
}

struct Tokens(Vec<Token>);

impl Tokens {
    fn of(source: &str) -> Self {
        let mut tokens = Vec::new();
        for (index, text) in code_only(source).lines().enumerate() {
            let line = index + 1;
            let mut word = String::new();
            for c in text.chars().chain([' ']) {
                if c.is_alphanumeric() || c == '_' {
                    word.push(c);
                    continue;
                }
                if !word.is_empty() {
                    tokens.push(Token {
                        text: std::mem::take(&mut word),
                        line,
                    });
                }
                if !c.is_whitespace() {
                    tokens.push(Token {
                        text: c.to_string(),
                        line,
                    });
                }
            }
        }
        Self(tokens).without_test_modules()
    }

    fn at(&self, index: usize) -> &str {
        self.0.get(index).map_or("", |token| token.text.as_str())
    }

    fn reads(&self, from: usize, expected: &[&str]) -> bool {
        expected
            .iter()
            .enumerate()
            .all(|(offset, text)| self.at(from + offset) == *text)
    }

    fn without_test_modules(mut self) -> Self {
        let mut index = 0;
        while index < self.0.len() {
            if self.reads(index, &["#", "[", "cfg", "(", "test", ")", "]", "mod"])
                && self.at(index + 9) == "{"
            {
                let end = self.closing(index + 9).min(self.0.len() - 1);
                self.0.drain(index..=end);
            } else {
                index += 1;
            }
        }
        self
    }

    /// The first token from `from` on that is one of `ends` outside every bracket opened since.
    fn find_outside(&self, from: usize, ends: &[&str]) -> usize {
        let mut depth = 0_usize;
        for index in from..self.0.len() {
            let text = self.at(index);
            if depth == 0 && ends.contains(&text) {
                return index;
            }
            match text {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        self.0.len()
    }

    /// The bracket that closes the one at `open`, or the end.
    fn closing(&self, open: usize) -> usize {
        self.find_outside(open + 1, &[")", "]", "}"])
    }

    /// What the method named at `method` is called on, when that is a plain `name` or
    /// `name.field`: `None` for a function, or for a call on another call's answer.
    fn receiver(&self, method: usize) -> Option<String> {
        let mut parts = Vec::new();
        let mut index = method;
        while index >= 2 && self.at(index - 1) == "." {
            if !is_word(self.at(index - 2)) {
                return None;
            }
            parts.push(self.at(index - 2));
            index -= 2;
        }
        parts.reverse();
        (!parts.is_empty()).then(|| parts.join("."))
    }

    /// The `name` or `name.field` that starts at `from`.
    fn path(&self, from: usize) -> String {
        let mut path = self.at(from).to_owned();
        let mut index = from + 1;
        while self.at(index) == "." && is_word(self.at(index + 1)) {
            path.push('.');
            path.push_str(self.at(index + 1));
            index += 2;
        }
        path
    }

    /// The name a `let` at `index` gives to a file opened in its own statement.
    fn opened(&self, index: usize) -> Option<&str> {
        let name = if self.at(index + 1) == "mut" {
            index + 2
        } else {
            index + 1
        };
        if !matches!(self.at(name + 1), "=" | ":") {
            return None;
        }
        let statement = name + 1..self.find_outside(name + 1, &[";"]);
        let opens = statement.clone().any(|at| {
            matches!(self.at(at), "open" | "create" | "create_new") && self.at(at + 1) == "("
        });
        let awaited = statement.clone().any(|at| self.at(at) == "await");
        (opens && awaited).then(|| self.at(name))
    }

    /// The bodies of the functions, as the indexes of their braces.
    fn bodies(&self) -> Vec<(usize, usize)> {
        (0..self.0.len())
            .filter(|&index| self.at(index) == "fn" && is_word(self.at(index + 1)))
            .map(|index| self.find_outside(index, &["{", ";"]))
            .filter(|&open| self.at(open) == "{")
            .map(|open| (open, self.closing(open)))
            .collect()
    }
}

/// What the function has done with one file so far.
#[derive(Default)]
struct Seen {
    /// Opened in this function, so its end is this function's to see to.
    opened: bool,
    /// Something may have been written since the last flush.
    unflushed: bool,
    /// The line of its last write, while nobody flushed the file or took it over.
    written: Option<usize>,
}

/// The lines of `source` that lose the error of a write.
fn lost_write_errors(source: &str) -> Vec<usize> {
    let tokens = Tokens::of(source);
    let mut lines = BTreeSet::new();
    for (open, close) in tokens.bodies() {
        // Only files opened here, or flushed here; any other may have been written before.
        let mut files: BTreeMap<String, Seen> = BTreeMap::new();
        for index in open..close {
            let word = tokens.at(index);
            if word == "let" {
                if let Some(name) = tokens.opened(index) {
                    let file = Seen {
                        opened: true,
                        ..Seen::default()
                    };
                    files.insert(name.to_owned(), file);
                }
            } else if word == "&" && tokens.at(index + 1) == "mut" {
                // Lent to a function that may write.
                if let Some(file) = files.get_mut(&tokens.path(index + 2)) {
                    file.unflushed = true;
                }
            } else if tokens.at(index + 1) == "(" {
                let end = tokens.closing(index + 1);
                if !tokens.reads(end + 1, &[".", "await"]) {
                    continue;
                }
                let Some(receiver) = tokens.receiver(index) else {
                    continue;
                };
                let line = tokens.0[index].line;
                if WRITES.contains(&word) {
                    if let Some(file) = files.get_mut(&receiver) {
                        file.unflushed = true;
                        file.written = Some(line);
                    }
                } else if matches!(word, "flush" | "shutdown") {
                    let file = files.entry(receiver).or_default();
                    file.unflushed = false;
                    file.written = None;
                } else if SYNCS.contains(&word)
                    && files.get(&receiver).is_none_or(|file| file.unflushed)
                {
                    lines.insert(line);
                }
            } else if matches!(tokens.at(index + 1), "," | ")" | "}")
                && !matches!(tokens.at(index - 1), "." | "&" | "mut")
                && tokens.at(index - 2) != "drop"
                && let Some(file) = files.get_mut(word)
            {
                // Handed on whole: whoever has it now flushes it.
                file.written = None;
            }
        }
        lines.extend(
            files
                .values()
                .filter(|file| file.opened)
                .filter_map(|file| file.written),
        );
    }
    lines.into_iter().collect()
}

#[test]
fn a_written_file_is_flushed_before_it_is_synced_resized_or_left() {
    let root = workspace_root();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).expect("read crates") {
        let sources = entry.expect("crate").path().join("src");
        if sources.is_dir() {
            rust_sources(&sources, &mut files);
        }
    }
    assert!(files.len() > 1000, "only {} sources found", files.len());
    let mut problems = Vec::new();
    let mut excused = 0;
    for path in files {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if is_test_file(&relative) {
            continue;
        }
        let lines = lost_write_errors(&std::fs::read_to_string(&path).expect("read source"));
        let exception = EXCEPTIONS.iter().find(|(file, _, _)| *file == relative);
        excused += usize::from(exception.is_some());
        let allowed = exception.map_or(0, |(_, allowed, _)| *allowed);
        if lines.len() < allowed {
            problems.push(format!(
                "{relative}: {} findings, the exception allows {allowed} -- lower it (or remove \
                 the entry)",
                lines.len()
            ));
        } else if lines.len() > allowed {
            problems.extend(lines.iter().map(|line| format!("{relative}:{line}")));
        }
    }
    assert_eq!(excused, EXCEPTIONS.len(), "an exception names no source");
    assert!(
        problems.is_empty(),
        "tokio reports a failed write with the next write or flush, and nothing else does -- put \
         `file.flush().await?` before set_len, sync_all, sync_data and the end of the file:\n  {}",
        problems.join("\n  ")
    );
}

#[test]
fn the_scan_finds_a_lost_write_and_nothing_else() {
    let found = [
        (
            "async fn f(path: &Path) -> Result<()> {\n    let mut file = File::create(path).await?;\n    \
             file.write_all(b\"x\").await?;\n    file.sync_all().await?;\n    Ok(())\n}",
            vec![3, 4],
        ),
        (
            "async fn f(path: &Path) -> Result<()> {\n    let mut file = options.open(path).await?;\n    \
             file.write_all(b\"x\").await?;\n    drop(file);\n    rename(path).await\n}",
            vec![3],
        ),
        (
            "async fn f(mut sink: File) -> Result<()> {\n    sink\n        .sync_data()\n        \
             .await\n        .context(\"sync\")?;\n    Ok(())\n}",
            vec![3],
        ),
        (
            "async fn f(&mut self) -> Result<()> {\n    self.output.flush().await?;\n    \
             fill(&mut self.output).await?;\n    self.output.set_len(9).await?;\n    Ok(())\n}",
            vec![4],
        ),
        (
            "async fn f(sink: &mut File) -> Result<()> {\n    sink.flush().await?;\n    Ok(())\n}\n\
             async fn g(sink: &mut File) -> Result<()> {\n    sink.sync_all().await\n}",
            vec![6],
        ),
        (
            "#[cfg(test)]\nmod tests {\n    async fn f(a: File) { a.sync_all().await; }\n}\n\
             async fn g(a: File) { a.sync_all().await; }",
            vec![5],
        ),
    ];
    for (source, lines) in found {
        assert_eq!(lost_write_errors(source), lines, "{source}");
    }
    let skipped = [
        "async fn f(path: &Path) -> Result<()> {\n    let mut file = File::create(path).await?;\n    \
         while let Some(chunk) = next().await {\n        file.write_all(&chunk).await?;\n    }\n    \
         file.flush().await?;\n    file.sync_all().await?;\n    Ok(())\n}",
        "async fn f(path: &Path) -> io::Result<()> {\n    let part = File::options().write(true)\
         .open(path).await?;\n    part.set_len(4).await?;\n    part.sync_all().await\n}",
        "async fn f(path: &Path) -> io::Result<()> {\n    \
         OpenOptions::new().write(true).open(path).await?.sync_all().await\n}",
        "async fn f(path: &Path) -> io::Result<File> {\n    let mut file = \
         File::create(path).await?;\n    file.write_all(b\"x\").await?;\n    Ok(file)\n}",
        "fn f(path: &Path) -> io::Result<()> {\n    let mut file = std::fs::File::create(path)?;\n    \
         file.write_all(b\"x\")?;\n    file.sync_all()\n}",
        "async fn f(output: &mut File) -> Result<()> {\n    output.flush().await?;\n    \
         output.set_len(9).await?;\n    output.write_all(b\"x\").await?;\n    Ok(())\n}",
        "async fn f(stream: &mut TcpStream) {\n    stream.write_all(b\"x\").await;\n}",
        "// file.sync_all().await",
    ];
    for source in skipped {
        assert!(lost_write_errors(source).is_empty(), "{source}");
    }
}
