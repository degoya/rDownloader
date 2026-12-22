//! The capture agent's program evaluates one Click'n'Load script when it is started for that
//! (RD-1620-14): before its command line, with the key as its only output, and with an end at
//! the script's deadline whatever the script is doing.

use std::{
    io::Write as _,
    process::{Command, Output, Stdio},
};

fn evaluate(script: &str, milliseconds: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rdownloader-capture"))
        .args([rd_cnl::evaluator::ARGUMENT, milliseconds])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the program");
    let mut input = child.stdin.take().expect("standard input");
    input.write_all(script.as_bytes()).expect("the script");
    drop(input);
    child.wait_with_output().expect("the program ends")
}

#[test]
fn the_program_answers_with_the_key_a_script_puts_together() {
    let output = evaluate(
        "function f(){ return ['abababab','abababab','abababab','abababab'].join(''); }",
        "60000",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "ab".repeat(16)
    );
}

/// The script stays in one built-in function for far longer than its time.
#[test]
fn the_program_ends_at_the_deadline_inside_a_long_built_in_function() {
    let output = evaluate(
        "function f(){ var part = 'a'.repeat(1000000); \
         return (part + part).indexOf(part + 'b'); }",
        "250",
    );
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}
