use lcov_explorer::config::{Inputs, Run};
use lcov_explorer::model::Model;
use serde_json::json;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::thread;
use tempfile::tempdir;

fn inputs(root: &Path, seed: u64) -> Inputs {
    Inputs {
        model: root.join("model.toml"),
        toolchain: root.join("tools.toml"),
        source: root.to_owned(),
        coverage: root.to_owned(),
        target: "用户设置".into(),
        seed: Some(seed),
    }
}

#[test]
fn validates_configs_and_isolates_run_directories() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("with spaces");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("model.toml"),
        "[llm]\nurl='http://localhost'\napi-key='testing'\nmodel-name='test'",
    )
    .unwrap();
    fs::write(
        root.join("tools.toml"),
        "[tools]\ncoverage='tools/coverage'",
    )
    .unwrap();
    let (a, _) = Run::load(inputs(&root, 1)).unwrap();
    let (b, _) = Run::load(inputs(&root, 2)).unwrap();
    assert_ne!(a.work.path(), b.work.path());
    assert_ne!(a.seed, b.seed);
    assert_eq!(a.target, "用户设置");
    assert_eq!(a.tools.tools["coverage"], root.join("tools/coverage"));
    let mut bad = inputs(&root, 1);
    bad.source = root.join("missing");
    assert!(Run::load(bad).is_err());
    fs::write(root.join("model.toml"), "api-key = secret%%%").unwrap();
    let error = Run::load(inputs(&root, 1)).err().unwrap().to_string();
    assert!(error.contains("model.toml") && !error.contains("secret"));
}

#[test]
fn transport_handles_success_and_authentication_failure() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let dir = tempdir().unwrap();
    let config = dir.path().join("model.toml");
    fs::write(
        &config,
        format!(
            "[llm]\nurl='http://{}'\napi-key='test-secret'\nmodel-name='model'",
            server.local_addr().unwrap()
        ),
    )
    .unwrap();
    let worker = thread::spawn(move || {
        for status in ["200 OK", "401 Unauthorized"] {
            let (mut socket, _) = server.accept().unwrap();
            let mut request = [0; 8192];
            let _ = socket.read(&mut request).unwrap();
            let body = r#"{"choices":[{"message":{"content":"known reply"}}]}"#;
            write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let client = lcov_explorer::model::Client::load(&config).unwrap();
    assert_eq!(client.ask("test", &json!({})).unwrap(), "known reply");
    let error = client.ask("test", &json!({})).unwrap_err().to_string();
    assert!(error.contains("401") && !error.contains("test-secret"));
    worker.join().unwrap();
}
