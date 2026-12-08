//! Exercise model retries through a real HTTP connection.

use super::{Client, Http, MAX_RETRIES, Model, Settings};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

const OK: &str = r#"{"choices":[{"message":{"content":"done"}}]}"#;

fn client(server: &TcpListener, timeout: Duration) -> Client {
    Client {
        http: Http::builder().no_proxy().timeout(timeout).build().unwrap(),
        settings: Settings {
            url: format!("http://{}", server.local_addr().unwrap()),
            api_key: String::from("test"),
            model_name: String::from("test"),
            effort: None,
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
    let client = client(&server, Duration::from_millis(300));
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
    assert_eq!(MAX_RETRIES, 10);
    for recover in [true, false] {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = client(&server, Duration::from_secs(2));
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
        let reply = client.ask("report", &json!({}));
        if recover {
            assert_eq!(reply.unwrap(), "done");
        } else {
            assert!(reply.unwrap_err().to_string().contains("attempt 11:"));
        }
        worker.join().unwrap();
    }
}
