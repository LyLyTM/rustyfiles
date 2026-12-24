//! Integration test against a tiny in-process mock S3 HTTP server.
//! Verifies request signing headers and list/put/get/head/copy/delete flow.
use rf_cloud::{Client, Credentials, Profile, Provider};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

struct Mock {
    addr: String,
    requests: Arc<Mutex<Vec<String>>>,
}

fn start_mock() -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let reqs = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut s = match stream { Ok(s) => s, Err(_) => continue };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            // read headers
            let mut header_end = 0usize;
            loop {
                let n = s.read(&mut tmp).unwrap_or(0);
                if n == 0 { break; }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = pos + 4;
                    break;
                }
            }
            let head = String::from_utf8_lossy(&buf[..header_end.min(buf.len())]).to_string();
            let content_length: usize = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.eq_ignore_ascii_case("content-length") { v.trim().parse().ok() } else { None }
                })
                .unwrap_or(0);
            while buf.len() < header_end + content_length {
                let n = s.read(&mut tmp).unwrap_or(0);
                if n == 0 { break; }
                buf.extend_from_slice(&tmp[..n]);
            }
            reqs.lock().unwrap().push(head.clone());
            let first = head.lines().next().unwrap_or("").to_string();
            let (status, ctype, body, extra): (&str, &str, Vec<u8>, String) =
                if first.starts_with("GET /bkt?") || first.contains("list-type=2") {
                    ("200 OK", "application/xml", br#"<?xml version="1.0"?><ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>hello.txt</Key><Size>5</Size><ETag>"e1"</ETag></Contents></ListBucketResult>"#.to_vec(), String::new())
                } else if first.starts_with("GET /bkt/hello.txt") {
                    ("200 OK", "text/plain", b"hello".to_vec(), String::new())
                } else if first.starts_with("HEAD") {
                    ("200 OK", "text/plain", Vec::new(), "Content-Length: 5\r\nETag: \"e1\"\r\n".into())
                } else if first.starts_with("PUT") {
                    ("200 OK", "application/xml", Vec::new(), "ETag: \"e2\"\r\n".into())
                } else if first.starts_with("DELETE") {
                    ("204 No Content", "application/xml", Vec::new(), String::new())
                } else {
                    ("404 Not Found", "application/xml",
                     br#"<Error><Code>NoSuchKey</Code><Message>missing</Message><RequestId>R9</RequestId></Error>"#.to_vec(),
                     String::new())
                };
            let len_header = if extra.contains("Content-Length") {
                String::new()
            } else {
                format!("Content-Length: {}\r\n", body.len())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\n{len_header}{extra}Connection: close\r\n\r\n"
            );
            let _ = s.write_all(resp.as_bytes());
            let _ = s.write_all(&body);
        }
    });
    Mock { addr, requests }
}

fn client(addr: &str) -> Client {
    Client::with_credentials(
        Profile {
            name: "mock".into(),
            provider: Provider::Minio,
            endpoint: Some(addr.into()),
            region: Some("us-east-1".into()),
            bucket: Some("bkt".into()),
            path_style: Some(true),
            access_key_env: "X".into(),
            secret_key_env: "Y".into(),
            session_token_env: None,
        },
        Credentials { access_key: "AKTEST".into(), secret_key: "secret".into(), session_token: None },
    )
}

#[test]
fn full_flow_against_mock() {
    let mock = start_mock();
    let c = client(&mock.addr);

    let page = c.list_objects_page(None, "", None, None, 100).unwrap();
    assert_eq!(page.objects.len(), 1);
    assert_eq!(page.objects[0].key, "hello.txt");
    assert_eq!(page.objects[0].size, 5);

    let etag = c.put_object(None, "hello.txt", b"hello", Some("text/plain")).unwrap();
    assert_eq!(etag.as_deref(), Some("e2"));

    let mut out = Vec::new();
    let n = c.get_object(None, "hello.txt", &mut out).unwrap();
    assert_eq!(n, 5);
    assert_eq!(out, b"hello");

    let head = c.head_object(None, "hello.txt").unwrap();
    assert_eq!(head.size, 5);
    assert_eq!(head.etag.as_deref(), Some("e1"));

    c.copy_object(None, "hello.txt", None, "copy.txt").unwrap();
    c.move_object(None, "copy.txt", None, "moved.txt").unwrap();
    c.delete_object(None, "hello.txt").unwrap();

    // error path: unknown key -> structured S3 error
    let err = c.get_object(None, "nope.txt", &mut Vec::new()).unwrap_err();
    assert!(err.to_string().contains("NoSuchKey"), "{err}");

    // every request was SigV4-signed, secret never on the wire
    let reqs = mock.requests.lock().unwrap();
    assert!(reqs.len() >= 8, "requests: {}", reqs.len());
    for r in reqs.iter() {
        assert!(r.to_ascii_lowercase().contains("authorization: aws4-hmac-sha256 credential=aktest/"), "{r}");
        assert!(r.contains("SignedHeaders="), "{r}");
        assert!(!r.contains("secret"), "secret leaked: {r}");
    }
}
