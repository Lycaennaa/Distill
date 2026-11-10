#![cfg(windows)]

use std::process::Command;

#[test]
fn invalid_invocation_emits_wrapper_owned_usage_result() {
    let output = Command::new(env!("CARGO_BIN_EXE_distill"))
        .args(["cargo", "build", "--open"])
        .output()
        .expect("run Distill with an invalid invocation");

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).expect("Distill output should be UTF-8");
    assert!(stdout.contains("FAILURE: invalid command line"));
    assert!(stdout.contains("RESULT: failed (exit 2"));
    assert!(stdout.contains("class=usage owner=wrapper"));
    assert_eq!(stdout.lines().count(), 2);
}
