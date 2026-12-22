//! The HTTP crates wait for a loop's next round only in their helper (RD-1560-08).
//!
//! The service's background loops were written by hand at least nineteen times, in three
//! shapes, with uneven `MissedTickBehavior`, and nine of them without a shutdown token: they
//! kept going through the stop, and a backup could start in it. They now run through
//! `rd_api_core::background` (`periodic`, `Ticks`, `pause`), which never starts a round once
//! the stop began. This test reads every source of `crates/rd-api*/src` -- the helper, test
//! files and `#[cfg(test)]` modules aside -- and refuses `tokio::time::interval` (and
//! `interval_at`) and a `tokio::time::sleep` inside a `loop`, `while` or `for` body. Comments
//! and string literals do not count.
//!
//! A wait that is no background loop -- a request waiting a bounded while for something, one
//! stream's own check -- is in `EXCEPTIONS` with the number of findings its file holds and why;
//! the count may only go down, and an entry whose file has none left leaves the list.

use std::collections::BTreeMap;

use crate::{
    unsafe_only_in_win32::{code_only, rust_sources},
    workspace_root,
};

/// The helper itself, the one place the HTTP crates' loops wait.
const HELPER: &str = "crates/rd-api-core/src/background.rs";

/// Waits that are no background loop: the file, its findings, and why.
const EXCEPTIONS: &[(&str, usize, &str)] = &[
    (
        "crates/rd-api-admin/src/stats_retention_service.rs",
        1,
        "the breather between two batches of one pass, so the queue's writes get the writer",
    ),
    (
        "crates/rd-api-core/src/notify_service/events.rs",
        1,
        "the burst tick inside the event loop's select, which flushes what the events grouped",
    ),
    (
        "crates/rd-api-core/src/reconnect_ip.rs",
        1,
        "a reconnect waiting for the new address, bounded by the caller's timeout",
    ),
    (
        "crates/rd-api-core/src/reconnect_service.rs",
        1,
        "a reconnect waiting for the transfers it paused to stop, bounded by its deadline",
    ),
    (
        "crates/rd-api-mcp/src/tools_collector.rs",
        1,
        "an MCP call waiting for its link check, bounded by its deadline",
    ),
    (
        "crates/rd-api-queue/src/download_handlers/bulk_removal.rs",
        1,
        "a removal waiting for the transfers it cancelled, bounded by its rounds",
    ),
    (
        "crates/rd-api-queue/src/download_handlers/removal.rs",
        1,
        "a removal waiting for the transfer it cancelled, bounded by its rounds",
    ),
    (
        "crates/rd-api-queue/src/download_handlers/reresolve.rs",
        1,
        "a re-resolve waiting for the pause it asked for, bounded by its rounds",
    ),
    (
        "crates/rd-api-queue/src/torrent_handlers/actions.rs",
        1,
        "a recheck waiting for the torrent to stop, bounded by its deadline",
    ),
    (
        "crates/rd-api/src/stream_standing.rs",
        1,
        "the token check of one capture stream, which ends with its stream",
    ),
];

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `word` starts at `at` as a word of its own: no identifier character before it, and,
/// when `whole`, none after it either.
fn word_at(chars: &[char], at: usize, word: &[char], whole: bool) -> bool {
    chars.get(at..at + word.len()) == Some(word)
        && (at == 0 || !is_ident(chars[at - 1]))
        && (!whole
            || chars
                .get(at + word.len())
                .is_none_or(|&next| !is_ident(next)))
}

/// Every place `word` starts in `chars` as a word of its own ([`word_at`]).
fn word_starts(chars: &[char], word: &str, whole: bool) -> Vec<usize> {
    let word: Vec<char> = word.chars().collect();
    (0..chars.len())
        .filter(|&at| word_at(chars, at, &word, whole))
        .collect()
}

/// The index of the `}` that closes the `{` at `open`, or the end.
fn block_end(chars: &[char], open: usize) -> usize {
    let mut depth = 0_usize;
    for (index, &c) in chars.iter().enumerate().skip(open) {
        match c {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index;
                }
            }
            _ => {}
        }
    }
    chars.len()
}

/// `chars` with every `#[cfg(test)] mod name { … }` blanked; line breaks stay.
fn without_test_modules(mut chars: Vec<char>) -> Vec<char> {
    for start in word_starts(&chars, "#[cfg(test)]", false) {
        let mut at = start + "#[cfg(test)]".len();
        while chars.get(at).is_some_and(|c| c.is_whitespace()) {
            at += 1;
        }
        if !word_at(&chars, at, &['m', 'o', 'd'], true) {
            continue;
        }
        let Some(open) = chars[at..]
            .iter()
            .position(|&c| c == '{' || c == ';')
            .map(|offset| at + offset)
            .filter(|&found| chars[found] == '{')
        else {
            continue;
        };
        let end = block_end(&chars, open).min(chars.len() - 1);
        for c in &mut chars[start..=end] {
            if *c != '\n' {
                *c = ' ';
            }
        }
    }
    chars
}

/// The `{`…`}` bodies of the `loop`, `while` and `for` loops in `chars`.
fn loop_bodies(chars: &[char]) -> Vec<(usize, usize)> {
    let mut bodies = Vec::new();
    for keyword in ["loop", "while", "for"] {
        for start in word_starts(chars, keyword, true) {
            let after = start + keyword.len();
            let Some(open) = chars[after..]
                .iter()
                .position(|&c| c == '{' || c == ';')
                .map(|offset| after + offset)
                .filter(|&found| chars[found] == '{')
            else {
                continue;
            };
            let head: String = chars[after..open].iter().collect();
            let is_loop = match keyword {
                "loop" => head.trim().is_empty(),
                // Not `impl Trait for Type {` or `for<'a>`: a `for` loop has its `in`.
                "for" => head.split_whitespace().any(|word| word == "in"),
                _ => true,
            };
            if is_loop {
                bodies.push((open, block_end(chars, open)));
            }
        }
    }
    bodies
}

/// The lines (1-based) of `source` that wait for a loop's next round by hand: a
/// `time::interval…`, or a `time::sleep…` inside a loop's body.
pub(crate) fn hand_written_waits(source: &str) -> Vec<usize> {
    let chars = without_test_modules(code_only(source).chars().collect());
    let line_of = |at: usize| chars[..at].iter().filter(|&&c| c == '\n').count() + 1;
    let bodies = loop_bodies(&chars);
    let mut lines: Vec<usize> = word_starts(&chars, "time::interval", false)
        .into_iter()
        .chain(
            word_starts(&chars, "time::sleep", false)
                .into_iter()
                .filter(|&at| bodies.iter().any(|&(open, end)| open < at && at < end)),
        )
        .map(line_of)
        .collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

fn is_test_file(relative: &str) -> bool {
    relative.ends_with("_tests.rs")
        || relative.ends_with("/tests.rs")
        || relative.contains("/tests/")
}

#[test]
fn the_http_crates_wait_for_a_round_only_in_their_helper() {
    let root = workspace_root();
    assert!(
        root.join(HELPER).is_file(),
        "the helper {HELPER} was not found"
    );
    let mut files = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).expect("read crates") {
        let crate_dir = entry.expect("crate").path();
        let is_http = crate_dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("rd-api"));
        if is_http && crate_dir.join("src").is_dir() {
            rust_sources(&crate_dir.join("src"), &mut files);
        }
    }
    let mut found: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for path in files {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if relative == HELPER || is_test_file(&relative) {
            continue;
        }
        let lines = hand_written_waits(&std::fs::read_to_string(&path).expect("read source"));
        if !lines.is_empty() {
            found.insert(relative, lines);
        }
    }
    let mut problems = Vec::new();
    for (file, allowed, _) in EXCEPTIONS {
        let count = found.get(*file).map_or(0, Vec::len);
        if count < *allowed {
            problems.push(format!(
                "{file}: {count} waits, the exception allows {allowed} -- lower it (or remove the entry)"
            ));
        }
    }
    for (file, lines) in &found {
        let allowed = EXCEPTIONS
            .iter()
            .find(|(exception, _, _)| exception == file)
            .map_or(0, |(_, allowed, _)| *allowed);
        if lines.len() > allowed {
            let at: Vec<String> = lines.iter().map(|line| format!("{file}:{line}")).collect();
            problems.push(at.join("\n  "));
        }
    }
    assert!(
        problems.is_empty(),
        "a loop that waits by hand in the HTTP crates -- run it through \
         rd_api_core::background (periodic, Ticks, pause) with a shutdown token instead:\n  {}",
        problems.join("\n  ")
    );
}

#[test]
fn the_scan_finds_a_hand_written_loop_and_nothing_else() {
    let found = [
        (
            "tokio::spawn(async move {\n    loop {\n        tokio::time::sleep(TICK).await;\n        \
             work().await;\n    }\n});",
            vec![3],
        ),
        ("let mut ticker = tokio::time::interval(TICK);", vec![1]),
        (
            "let ticker = time::interval_at(Instant::now() + every, every);",
            vec![1],
        ),
        (
            "while running {\n    tokio::select! {\n        () = tokio::time::sleep(pause) => {}\n    \
             }\n}",
            vec![3],
        ),
        (
            "for round in 0..ROUNDS {\n    tokio::time::sleep_until(next).await;\n}",
            vec![2],
        ),
        (
            "'outer: loop {\n    let c = '{';\n    tokio::time::sleep(d).await;\n}",
            vec![3],
        ),
    ];
    for (source, lines) in found {
        assert_eq!(hand_written_waits(source), lines, "{source}");
    }
    let skipped = [
        "tokio::time::sleep(DELAY).await;\nwork().await;",
        "impl Drop for Thing {\n    fn drop(&mut self) {}\n}\ntokio::time::sleep(d).await;",
        "fn f() where for<'a> F: Fn(&'a str) {\n    tokio::time::sleep(d);\n}",
        "for item in items {\n    work(item);\n}\ntokio::time::sleep(d).await;",
        "// loop { tokio::time::sleep(d).await; }",
        "let text = \"loop { tokio::time::interval(d) }\";",
        "#[cfg(test)]\nmod tests {\n    loop {\n        tokio::time::sleep(d).await;\n    }\n}",
        "let ticks = background::Ticks::new(start, every, shutdown);\nwhile ticks.next().await {}",
        "let runtime_interval = 5; looping();",
    ];
    for source in skipped {
        assert!(hand_written_waits(source).is_empty(), "{source}");
    }
    assert_eq!(
        hand_written_waits("#[cfg(test)]\nmod tests;\nloop {\n    tokio::time::sleep(d).await;\n}"),
        vec![4],
        "a test module in a file of its own blanks nothing here"
    );
}
