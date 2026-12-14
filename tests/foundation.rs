use lcov_explorer::config::{Inputs, Run, read_toml};
use lcov_explorer::model::{Model, RetryExhausted};
use serde_json::json;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use tempfile::tempdir;

#[test]
fn validates_configs_and_isolates_run_directories() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("with spaces");
    fs::create_dir(&root).unwrap();
    let path = root.join("run.toml");
    let example = include_str!("../docs/design/examples/run.toml")
        .replace("/work/editor", ".")
        .replace("/data/editor-tests", ".")
        .replace("/usr/bin/lcov", "tools/lcov");
    fs::write(&path, &example).unwrap();
    let inputs = || read_toml::<Inputs>(&path).unwrap();
    let (a, _) = Run::load(inputs(), &root).unwrap();
    let mut second = inputs();
    second.seed = Some(2);
    let (b, _) = Run::load(second, &root).unwrap();
    assert_ne!(a.work.path(), b.work.path());
    assert_ne!(a.seed, b.seed);
    assert_eq!(a.target, "how the editor loads display settings");
    assert_eq!(a.tools.tools["lcov"], root.join("tools/lcov"));
    let mut bad = inputs();
    bad.source = root.join("missing");
    assert!(Run::load(bad, &root).is_err());
    for invalid in [
        String::from("api-key = secret%%%"),
        format!("unknown = 'secret'\n{example}"),
        example.replace("api-key", "typo-secret"),
    ] {
        fs::write(&path, invalid).unwrap();
        let error = read_toml::<Inputs>(&path).err().unwrap().to_string();
        assert!(error.contains("run.toml") && !error.contains("secret"));
    }
}

#[test]
fn transport_handles_success_and_authentication_failure() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = lcov_explorer::model::Client::new(lcov_explorer::model::Settings {
        url: format!("http://{}", server.local_addr().unwrap()),
        api_key: "test-secret".into(),
        model_name: "model".into(),
        effort: None,
        max_retries: 1,
    })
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
    assert_eq!(client.ask("test", &json!({})).unwrap(), "known reply");
    let error = client.ask("test", &json!({})).unwrap_err();
    assert!(!error.is::<RetryExhausted>());
    let cause = error.downcast_ref::<reqwest::Error>().unwrap();
    assert_eq!(cause.status(), Some(reqwest::StatusCode::UNAUTHORIZED));
    let message = format!("{error:#}");
    assert!(message.contains("401") && !message.contains("test-secret"));
    worker.join().unwrap();
}
