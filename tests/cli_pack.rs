//! `deemuk pack` and `deemuk unpack` as a user runs them.

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn run(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_deemuk"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary starts");
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn listing() -> String {
    (0..50)
        .map(|i| format!("/srv/application/releases/current/public/assets/chunk_{i}.js\n"))
        .collect()
}

#[test]
fn pack_then_unpack_gives_back_the_input() {
    let input = listing();
    let packed = run(&["pack"], input.as_bytes());
    assert!(packed.status.success());
    assert!(
        packed.stderr.is_empty(),
        "pack is quiet unless asked for --stats"
    );
    let text = String::from_utf8(packed.stdout).unwrap();
    assert!(text.starts_with("[steno:3 § sum="), "{text}");
    assert!(text.len() < input.len());

    let restored = run(&["unpack"], text.as_bytes());
    assert!(restored.status.success());
    assert_eq!(restored.stdout, input.as_bytes());
}

#[test]
fn options_shape_the_header() {
    let input = listing();
    let plain = run(&["pack", "--no-checksum", "--no-note"], input.as_bytes());
    let text = String::from_utf8(plain.stdout).unwrap();
    assert!(text.starts_with("[steno:3 §]\n§1="), "{text}");
    assert_eq!(run(&["unpack"], text.as_bytes()).stdout, input.as_bytes());
}

#[test]
fn text_that_would_not_get_smaller_comes_out_unchanged() {
    let input = "Nothing in this sentence repeats.\n";
    let packed = run(&["pack"], input.as_bytes());
    assert!(packed.status.success());
    assert_eq!(packed.stdout, input.as_bytes());
    assert_eq!(run(&["unpack"], &packed.stdout).stdout, input.as_bytes());
}

#[test]
fn stats_go_to_stderr_and_leave_the_output_alone() {
    let input = listing();
    let quiet = run(&["pack"], input.as_bytes());
    let loud = run(&["pack", "--stats"], input.as_bytes());
    assert_eq!(quiet.stdout, loud.stdout);
    let report = String::from_utf8(loud.stderr).unwrap();
    assert!(report.contains("o200k_base tokens:"), "{report}");
    assert!(
        report.contains("/srv/application/releases/current/public/assets"),
        "{report}"
    );

    let skipped = run(&["pack", "--stats"], b"short text\n");
    let report = String::from_utf8(skipped.stderr).unwrap();
    assert!(report.contains("left unchanged"), "{report}");
}

#[test]
fn unpack_refuses_damaged_text_with_a_clear_message() {
    let packed = run(&["pack"], listing().as_bytes());
    let text = String::from_utf8(packed.stdout).unwrap();
    let damaged = text.replace("chunk_7.js", "chunk_8.js");
    let result = run(&["unpack"], damaged.as_bytes());
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    let message = String::from_utf8(result.stderr).unwrap();
    assert!(message.contains("checksum"), "{message}");

    let broken = run(&["unpack"], "[steno:3 §]\n§1=a\n\n§5\n".as_bytes());
    assert!(!broken.status.success());
    assert!(String::from_utf8(broken.stderr)
        .unwrap()
        .contains("alias 5"));
}

#[test]
fn unpack_reads_packed_text_that_an_editor_saved_with_a_byte_order_mark() {
    let input = listing();
    let packed = run(&["pack"], input.as_bytes());
    let mut saved = "\u{feff}".as_bytes().to_vec();
    saved.extend_from_slice(&packed.stdout);
    let restored = run(&["unpack"], &saved);
    assert!(restored.status.success());
    assert_eq!(restored.stdout, input.as_bytes());
}

#[test]
fn unpack_warns_when_the_header_line_is_gone_and_strict_refuses() {
    let input = listing();
    let packed = String::from_utf8(run(&["pack"], input.as_bytes()).stdout).unwrap();
    let headless = packed.split_once('\n').unwrap().1;

    let passed = run(&["unpack"], headless.as_bytes());
    assert!(passed.status.success());
    assert_eq!(passed.stdout, headless.as_bytes());
    let warning = String::from_utf8(passed.stderr).unwrap();
    assert!(
        warning.contains("header line is missing or damaged"),
        "{warning}"
    );

    let strict = run(&["unpack", "--strict"], headless.as_bytes());
    assert!(!strict.status.success());
    assert!(strict.stdout.is_empty());

    let plain = run(&["unpack"], b"just some text\n");
    assert!(plain.status.success());
    assert!(plain.stderr.is_empty());
    assert!(!run(&["unpack", "--strict"], b"just some text\n")
        .status
        .success());
}
