use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

/// A request received by a [`FakeHttp`] server.
#[derive(Clone, Debug)]
pub struct RecordedRequest {
    pub method: Method,
    /// Path and query.
    pub path: String,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("request body is JSON")
    }
}

/// A canned response from a [`FakeHttp`] server.
#[derive(Clone, Debug)]
pub struct FakeResponse {
    pub status: StatusCode,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
    /// Close the connection without answering, as a network failure.
    pub disconnect: bool,
}

impl FakeResponse {
    pub fn status(status: StatusCode) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Bytes::new(),
            disconnect: false,
        }
    }

    pub fn json(status: StatusCode, body: &serde_json::Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: Bytes::from(body.to_string()),
            disconnect: false,
        }
    }

    /// Close the connection after reading the request, without a response.
    pub fn disconnect() -> Self {
        Self {
            disconnect: true,
            ..Self::status(StatusCode::OK)
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

type Route = Box<dyn Fn(&RecordedRequest) -> FakeResponse + Send + Sync>;

struct Inner {
    requests: Vec<RecordedRequest>,
    queued: VecDeque<FakeResponse>,
    fallback: FakeResponse,
    route: Option<Route>,
}

/// A lightweight HTTP/1.1 server standing in for an upstream service such as
/// APNs or the Mattrax signing service. It records each request and answers
/// with queued responses in order, then with the fallback response (`200` with
/// an empty body unless changed). It supports `Content-Length` and chunked
/// request bodies and closes each connection after one response, which is all
/// the test clients need without pulling Hyper into the test harness.
///
/// The server stops when dropped.
pub struct FakeHttp {
    url: String,
    inner: Arc<Mutex<Inner>>,
    task: tokio::task::JoinHandle<()>,
}

impl FakeHttp {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake http server");
        let url = format!("http://{}", listener.local_addr().expect("local addr"));
        let inner = Arc::new(Mutex::new(Inner {
            requests: Vec::new(),
            queued: VecDeque::new(),
            fallback: FakeResponse::status(StatusCode::OK),
            route: None,
        }));
        let shared = Arc::clone(&inner);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let shared = Arc::clone(&shared);
                tokio::spawn(async move {
                    if let Err(error) = serve_connection(&mut socket, &shared).await {
                        eprintln!("fake http connection failed: {error}");
                    }
                });
            }
        });
        Self { url, inner, task }
    }

    /// The base URL, such as `http://127.0.0.1:53121`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Answer the next request with `response`. Queued responses are used in
    /// order.
    pub fn enqueue(&self, response: FakeResponse) {
        self.inner
            .lock()
            .expect("fake http lock")
            .queued
            .push_back(response);
    }

    /// Answer every request that has no queued response with `response`.
    pub fn set_fallback(&self, response: FakeResponse) {
        self.inner.lock().expect("fake http lock").fallback = response;
    }

    /// Answer every request with `handler`, in place of the queue and the
    /// fallback.
    pub fn route(
        &self,
        handler: impl Fn(&RecordedRequest) -> FakeResponse + Send + Sync + 'static,
    ) {
        self.inner.lock().expect("fake http lock").route = Some(Box::new(handler));
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.inner.lock().expect("fake http lock").requests.clone()
    }
}

impl Drop for FakeHttp {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve_connection(socket: &mut TcpStream, shared: &Mutex<Inner>) -> Result<(), String> {
    let Some((method, path, headers, body)) = read_request(socket).await? else {
        return Ok(());
    };
    let reply = {
        let mut inner = shared.lock().expect("fake http lock");
        let request = RecordedRequest {
            method: method.clone(),
            path,
            headers,
            body,
        };
        inner.requests.push(request.clone());
        if let Some(route) = inner.route.as_ref() {
            route(&request)
        } else {
            inner
                .queued
                .pop_front()
                .unwrap_or_else(|| inner.fallback.clone())
        }
    };
    if reply.disconnect {
        return Ok(());
    }

    let mut response = format!(
        "HTTP/1.1 {}\r\ncontent-length: {}\r\nconnection: close\r\n",
        reply.status,
        reply.body.len()
    )
    .into_bytes();
    for (name, value) in &reply.headers {
        let name = HeaderName::from_bytes(name.as_bytes()).expect("fake response header name");
        let value = HeaderValue::from_str(value).expect("fake response header value");
        response.extend_from_slice(name.as_str().as_bytes());
        response.extend_from_slice(b": ");
        response.extend_from_slice(value.as_bytes());
        response.extend_from_slice(b"\r\n");
    }
    response.extend_from_slice(b"\r\n");
    if method != Method::HEAD {
        response.extend_from_slice(&reply.body);
    }
    socket
        .write_all(&response)
        .await
        .map_err(|error| error.to_string())
}

async fn read_request(
    socket: &mut TcpStream,
) -> Result<Option<(Method, String, HeaderMap, Bytes)>, String> {
    let mut buffer = Vec::new();
    let head_end = loop {
        if let Some(index) = find(&buffer, b"\r\n\r\n") {
            break index;
        }
        read_more(socket, &mut buffer).await?;
    };

    let head = String::from_utf8_lossy(&buffer[..head_end]);
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .and_then(|method| Method::from_bytes(method.as_bytes()).ok())
        .ok_or_else(|| format!("invalid request line: {request_line}"))?;
    let path = parts
        .next()
        .ok_or_else(|| format!("missing request path: {request_line}"))?
        .to_owned();

    let mut headers = HeaderMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| format!("invalid request header: {line}"))?;
        let name = HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|error| format!("invalid request header name: {error}"))?;
        let value = HeaderValue::from_str(value.trim())
            .map_err(|error| format!("invalid request header value: {error}"))?;
        headers.append(name, value);
    }

    if headers
        .get(http::header::EXPECT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("100-continue"))
    {
        socket
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .await
            .map_err(|error| error.to_string())?;
    }

    let body_start = head_end + 4;
    let body = if headers
        .get_all(http::header::TRANSFER_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
        }) {
        read_chunked(socket, &mut buffer, body_start).await?
    } else {
        let length = headers
            .get(http::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let end = body_start
            .checked_add(length)
            .ok_or_else(|| "request body length overflow".to_owned())?;
        while buffer.len() < end {
            read_more(socket, &mut buffer).await?;
        }
        Bytes::copy_from_slice(&buffer[body_start..end])
    };

    Ok(Some((method, path, headers, body)))
}

async fn read_chunked(
    socket: &mut TcpStream,
    buffer: &mut Vec<u8>,
    mut position: usize,
) -> Result<Bytes, String> {
    let mut body = Vec::new();
    loop {
        let line_end = read_until(socket, buffer, position, b"\r\n").await?;
        let line = std::str::from_utf8(&buffer[position..line_end])
            .map_err(|error| format!("invalid chunk size line: {error}"))?;
        let size = usize::from_str_radix(line.split(';').next().unwrap_or_default().trim(), 16)
            .map_err(|error| format!("invalid chunk size: {error}"))?;
        position = line_end + 2;
        if size == 0 {
            loop {
                let line_end = read_until(socket, buffer, position, b"\r\n").await?;
                let empty = line_end == position;
                position = line_end + 2;
                if empty {
                    break;
                }
            }
            break;
        }
        let end = position
            .checked_add(size)
            .ok_or_else(|| "chunk size overflow".to_owned())?;
        while buffer.len() < end + 2 {
            read_more(socket, buffer).await?;
        }
        body.extend_from_slice(&buffer[position..end]);
        if &buffer[end..end + 2] != b"\r\n" {
            return Err("chunk is missing its trailing CRLF".to_owned());
        }
        position = end + 2;
    }
    Ok(Bytes::from(body))
}

async fn read_until(
    socket: &mut TcpStream,
    buffer: &mut Vec<u8>,
    start: usize,
    needle: &[u8],
) -> Result<usize, String> {
    loop {
        if let Some(index) = find(&buffer[start..], needle) {
            return Ok(start + index);
        }
        read_more(socket, buffer).await?;
    }
}

async fn read_more(socket: &mut TcpStream, buffer: &mut Vec<u8>) -> Result<(), String> {
    let mut scratch = [0u8; 8192];
    let read = socket
        .read(&mut scratch)
        .await
        .map_err(|error| error.to_string())?;
    if read == 0 {
        return Err("connection closed before the request was complete".to_owned());
    }
    buffer.extend_from_slice(&scratch[..read]);
    Ok(())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn parses_a_chunked_request_and_answers_from_the_queue() {
        let server = FakeHttp::start().await;
        server.enqueue(
            FakeResponse::json(StatusCode::CREATED, &serde_json::json!({ "ok": true }))
                .header("x-test", "1"),
        );
        let address = server.url().strip_prefix("http://").expect("http URL");
        let mut stream = TcpStream::connect(address).await.expect("connect");
        stream
            .write_all(
                concat!(
                    "POST /chunked?x=1 HTTP/1.1\r\n",
                    "Host: localhost\r\n",
                    "Transfer-Encoding: chunked\r\n",
                    "Content-Type: text/plain\r\n\r\n",
                    "5\r\nhello\r\n",
                    "6\r\n world\r\n",
                    "0\r\n\r\n",
                )
                .as_bytes(),
            )
            .await
            .expect("write request");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("read response");
        let response = String::from_utf8(response).expect("UTF-8 response");
        assert!(
            response.starts_with("HTTP/1.1 201 Created\r\n"),
            "{response}"
        );
        assert!(
            response.contains("content-type: application/json\r\n"),
            "{response}"
        );
        assert!(response.contains("x-test: 1\r\n"), "{response}");
        assert!(response.ends_with("\r\n\r\n{\"ok\":true}"), "{response}");

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, Method::POST);
        assert_eq!(requests[0].path, "/chunked?x=1");
        assert_eq!(requests[0].header("content-type"), Some("text/plain"));
        assert_eq!(&requests[0].body[..], b"hello world");
    }

    #[tokio::test]
    async fn sends_100_continue_before_reading_an_expected_body() {
        let server = FakeHttp::start().await;
        let address = server.url().strip_prefix("http://").expect("http URL");
        let mut stream = TcpStream::connect(address).await.expect("connect");
        stream
            .write_all(
                concat!(
                    "POST /continued HTTP/1.1\r\n",
                    "Host: localhost\r\n",
                    "Expect: 100-continue\r\n",
                    "Content-Length: 4\r\n\r\n",
                )
                .as_bytes(),
            )
            .await
            .expect("write headers");
        let mut interim = Vec::new();
        while find(&interim, b"\r\n\r\n").is_none() {
            read_more(&mut stream, &mut interim)
                .await
                .expect("read interim response");
        }
        assert_eq!(interim, b"HTTP/1.1 100 Continue\r\n\r\n");

        stream.write_all(b"body").await.expect("write body");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("read response");
        assert!(
            response.starts_with(b"HTTP/1.1 200 OK\r\n"),
            "{}",
            String::from_utf8_lossy(&response)
        );
        let requests = server.requests();
        assert_eq!(requests[0].body, Bytes::from_static(b"body"));
    }

    #[tokio::test]
    async fn reads_a_content_length_body_and_suppresses_head_bodies() {
        let server = FakeHttp::start().await;
        server.enqueue(FakeResponse {
            body: Bytes::from_static(b"first"),
            ..FakeResponse::status(StatusCode::OK)
        });
        server.enqueue(FakeResponse {
            body: Bytes::from_static(b"ignored"),
            ..FakeResponse::status(StatusCode::OK)
        });
        let address = server.url().strip_prefix("http://").expect("http URL");

        let mut stream = TcpStream::connect(address).await.expect("connect");
        stream
            .write_all(b"POST /plain HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n\r\ndata")
            .await
            .expect("write post");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("read post response");
        assert!(
            response.ends_with(b"\r\n\r\nfirst"),
            "{}",
            String::from_utf8_lossy(&response)
        );

        let mut stream = TcpStream::connect(address).await.expect("connect");
        stream
            .write_all(b"HEAD /plain HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .expect("write head");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("read head response");
        let response = String::from_utf8(response).expect("UTF-8 response");
        assert!(response.contains("content-length: 7\r\n"), "{response}");
        assert!(response.ends_with("\r\n\r\n"), "{response}");
        assert!(!response.contains("ignored"), "{response}");

        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].method, Method::POST);
        assert_eq!(requests[0].body, Bytes::from_static(b"data"));
        assert_eq!(requests[1].method, Method::HEAD);
        assert!(requests[1].body.is_empty());
    }
}
