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

#[test]
fn config_conflicts_with_every_analysis_flag_before_opening_the_file() {
    let dir = tempfile::tempdir().unwrap();
    for flags in [
        vec!["--source", "."],
        vec!["--coverage", "."],
        vec!["--target", "component"],
        vec!["--seed", "42"],
        vec!["--model-url", "http://localhost"],
        vec!["--model-name", "test"],
        vec!["--api-key", "example-credential"],
        vec!["--effort", "medium"],
        vec!["--max-retries", "0"],
        vec!["--tool", "gcov=/usr/bin/gcov"],
        vec!["--build-directory", "."],
        vec!["--binary", "app"],
        vec!["--source-map", "/build=."],
    ] {
        for config_first in [true, false] {
            let mut command = Command::new(env!("CARGO_BIN_EXE_lcov-explorer"));
            command.current_dir(dir.path()).arg("analyze");
            let config = ["--config", "missing.toml"];
            if config_first {
                command.args(config).args(&flags);
            } else {
                command.args(&flags).args(config);
            }
            let output = command.output().unwrap();
            let error = String::from_utf8(output.stderr).unwrap();
            assert_eq!(output.status.code(), Some(2), "{flags:?}: {error}");
            assert!(error.contains("cannot be used with"), "{error}");
            assert!(!error.contains("example-credential"));
            assert!(output.stdout.is_empty());
        }
    }
}

#[test]
fn rejects_the_removed_file_flags() {
    for flag in ["--model", "--toolchain"] {
        let output = Command::new(env!("CARGO_BIN_EXE_lcov-explorer"))
            .args(["analyze", flag, "old.toml"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("unexpected argument")
        );
    }
}
