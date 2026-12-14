//! Exercise model retries through a real HTTP connection.

use super::{Client, DEFAULT_MAX_RETRIES, Http, Model, RetryExhausted, Settings};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

const OK: &str = r#"{"choices":[{"message":{"content":"done"}}]}"#;

fn client(server: &TcpListener, timeout: Duration, max_retries: usize) -> Client {
    Client {
        http: Http::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .timeout(timeout)
            .build()
            .unwrap(),
        settings: Settings {
            url: format!("http://{}", server.local_addr().unwrap()),
            api_key: String::from("test"),
            model_name: String::from("test"),
            effort: None,
            max_retries,
        },
    }
}

fn receive(server: &TcpListener) -> (TcpStream, Vec<u8>) {
    let (mut stream, _) = server.accept().unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut length = 0;
    let mut header = String::new();
    loop {
        header.clear();
        assert!(reader.read_line(&mut header).unwrap() > 0);
        if header == "\r\n" {
            break;
        }
        if let Some(value) = header.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    assert!(length > 0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (stream, body)
}

fn respond(mut stream: TcpStream, status: &str, body: &str) {
    write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nRetry-After: 0\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

#[test]
fn resends_the_same_request_after_a_body_timeout() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = client(&server, Duration::from_millis(300), DEFAULT_MAX_RETRIES);
    let worker = thread::spawn(move || {
        let (mut first, body) = receive(&server);
        write!(first, "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n").unwrap();
        let (second, retried) = receive(&server);
        assert_eq!(body, retried);
        respond(second, "200 OK", OK);
    });
    assert_eq!(
        client.ask("report", &json!({"stage":"report"})).unwrap(),
        "done"
    );
    worker.join().unwrap();
}

#[test]
fn ten_retries_follow_the_initial_request() {
    assert_eq!(DEFAULT_MAX_RETRIES, 10);
    for recover in [true, false] {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = client(&server, Duration::from_secs(2), DEFAULT_MAX_RETRIES);
        let worker = thread::spawn(move || {
            for i in 0..=10 {
                let (stream, _) = receive(&server);
                if i == 10 && recover {
                    respond(stream, "200 OK", OK);
                } else {
                    respond(stream, "503 Service Unavailable", "");
                }
            }
        });
        let reply = client.ask("report", &json!({"stage": "report"}));
        if recover {
            assert_eq!(reply.unwrap(), "done");
        } else {
            let error = reply.unwrap_err();
            let exhausted = error.downcast_ref::<RetryExhausted>().unwrap();
            assert_eq!(exhausted.stage, "report");
            assert_eq!(exhausted.limit, 10);
            assert!(
                error
                    .to_string()
                    .contains("attempt 11: retry limit 10 exhausted")
            );
            let cause = error.downcast_ref::<reqwest::Error>().unwrap();
            assert_eq!(
                cause.status(),
                Some(reqwest::StatusCode::SERVICE_UNAVAILABLE)
            );
        }
        worker.join().unwrap();
    }
}

#[test]
fn one_configured_limit_covers_transport_envelope_and_output_failures() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = client(&server, Duration::from_secs(2), 4);
    let worker = thread::spawn(move || {
        for (status, body) in [
            ("503 Service Unavailable", ""),
            ("200 OK", "{"),
            ("200 OK", "{}"),
            (
                "200 OK",
                r#"{"choices":[{"message":{"content":"try again"}}]}"#,
            ),
            ("200 OK", OK),
        ] {
            let (stream, _) = receive(&server);
            respond(stream, status, body);
        }
    });
    let desired = String::from("done");
    let answer = client
        .ask_with_validator("report", &json!({}), Some(&|text| text == desired))
        .unwrap();
    assert_eq!(answer, desired);
    worker.join().unwrap();
}

#[test]
fn a_caller_can_handle_rejection_and_reuse_the_same_client() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = client(&server, Duration::from_secs(2), 1);
    let worker = thread::spawn(move || {
        for status in ["200 OK", "200 OK", "503 Service Unavailable", "200 OK"] {
            let (stream, _) = receive(&server);
            respond(stream, status, OK);
        }
    });
    let error = client
        .ask_with_validator("test", &json!({}), Some(&|_| false))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("attempt 2: retry limit 1 exhausted")
    );
    assert_eq!(error.root_cause().to_string(), "model output rejected");
    assert_eq!(client.ask("test", &json!({})).unwrap(), "done");
    worker.join().unwrap();
}
