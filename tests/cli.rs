//! Exercise the installed CLI protocol, including terminal input and concurrent requests.
use std::process::Command;

#[test]
fn end_to_end_outcomes() {
    let status = Command::new("python3")
        .args([
            "-B",
            "tests/cli_scenarios.py",
            env!("CARGO_BIN_EXE_lcov-explorer"),
        ])
        .status()
        .unwrap();
    assert!(status.success());
}
