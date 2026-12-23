//! Shared HTTP clients and a size-capped body reader for provider traffic.

use futures_util::TryStreamExt;
use std::sync::OnceLock;
use std::time::Duration;

/// The only place that builds HTTP clients. None follows a redirect, which would pass private text
/// or audio to an address nobody authorized; a loopback server is contacted without any proxy.
fn client(loopback: bool, total: u64, read: u64) -> reqwest::Client {
    super::install_tls_provider();
    let builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(total))
        .read_timeout(Duration::from_secs(read))
        .pool_max_idle_per_host(2)
        .pool_idle_timeout(Duration::from_secs(90))
        .redirect(reqwest::redirect::Policy::none());
    let builder = if loopback {
        builder.no_proxy()
    } else {
        builder
    };
    builder.build().expect("HTTP client settings are valid")
}

/// Both clients for one set of time limits: loopback first, then the rest.
type Pair = [OnceLock<reqwest::Client>; 2];

fn pick(pair: &Pair, url: &str, total: u64, read: u64) -> reqwest::Client {
    let loopback = loopback_url(url);
    pair[usize::from(!loopback)]
        .get_or_init(|| client(loopback, total, read))
        .clone()
}

/// The client for a chat request to `url`.
pub(crate) fn chat_client(url: &str) -> reqwest::Client {
    static CLIENTS: Pair = [const { OnceLock::new() }; 2];
    pick(&CLIENTS, url, 180, 30)
}

/// Loopback Ollama may spend minutes loading a cold model before its first byte.
pub(crate) fn loading_chat_client(url: &str) -> reqwest::Client {
    static CLIENTS: Pair = [const { OnceLock::new() }; 2];
    pick(&CLIENTS, url, 600, 300)
}

/// The client for a speech request to `url`.
pub(crate) fn speech_client(url: &str) -> reqwest::Client {
    static CLIENTS: Pair = [const { OnceLock::new() }; 2];
    pick(&CLIENTS, url, 120, 30)
}

pub(crate) fn loopback_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| {
            h.eq_ignore_ascii_case("localhost")
                || h.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum BodyError {
    #[error("The provider's response was larger than the allowed size")]
    TooLarge,
    #[error("The provider's response failed: {0}")]
    Request(reqwest::Error),
}

/// Read a response body, refusing anything over `limit` bytes without buffering past it.
pub(crate) async fn read_body(
    response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, BodyError> {
    if response
        .content_length()
        .is_some_and(|declared| declared > limit as u64)
    {
        return Err(BodyError::TooLarge);
    }
    response
        .bytes_stream()
        .map_err(|e| BodyError::Request(e.without_url()))
        .try_fold(Vec::new(), |mut acc, piece| async move {
            if piece.len() > limit - acc.len() {
                return Err(BodyError::TooLarge);
            }
            acc.extend_from_slice(&piece);
            Ok(acc)
        })
        .await
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A loopback server that gives every request the same status and counts the requests.
    pub(crate) struct Counter {
        pub url: String,
        hits: Arc<AtomicUsize>,
    }

    impl Counter {
        pub(crate) fn new(status: u16, headers: &str) -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let hits = Arc::new(AtomicUsize::new(0));
            let reply = format!(
                "HTTP/1.1 {status} Test\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let count = hits.clone();
            std::thread::spawn(move || {
                for socket in listener.incoming() {
                    let Ok(mut socket) = socket else { return };
                    // Read the whole request first: closing with unread data would reset the reply.
                    let _ = socket.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    let (mut raw, mut buf) = (Vec::new(), [0u8; 8192]);
                    let mut need = usize::MAX;
                    while raw.len() < need {
                        let Ok(n @ 1..) = socket.read(&mut buf) else {
                            break;
                        };
                        raw.extend_from_slice(&buf[..n]);
                        if need == usize::MAX
                            && let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let head = String::from_utf8_lossy(&raw[..end]).to_lowercase();
                            let length = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            need = end + 4 + length;
                        }
                    }
                    if !raw.is_empty() {
                        count.fetch_add(1, Ordering::SeqCst);
                    }
                    let _ = socket.write_all(reply.as_bytes());
                }
            });
            Self { url, hits }
        }

        pub(crate) fn hits(&self) -> usize {
            self.hits.load(Ordering::SeqCst)
        }
    }

    /// Run one ignored test of this binary again with every proxy variable pointing at a stub, and
    /// return how many requests the stub got. A new process, because clients are built once.
    pub(crate) fn behind_proxy(test: &str) -> usize {
        let proxy = Counter::new(502, "");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", test, "--ignored", "--nocapture"]);
        for name in ["NO_PROXY", "no_proxy", "REQUEST_METHOD"] {
            child.env_remove(name);
        }
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
            child.env(name, &proxy.url);
            child.env(name.to_lowercase(), &proxy.url);
        }
        let out = child.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        proxy.hits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Serve `body` once, optionally claiming a different Content-Length.
    async fn serve(body: &'static [u8], claimed: Option<usize>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut scratch = [0u8; 1024];
            let _ = socket.read(&mut scratch).await;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                claimed.unwrap_or(body.len())
            );
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(body).await;
        });
        url
    }

    /// Serve `chunks` once as a chunked response, so there is no Content-Length.
    async fn serve_chunked(chunks: &'static [&'static [u8]]) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut scratch = [0u8; 1024];
            let _ = socket.read(&mut scratch).await;
            let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            let _ = socket.write_all(head.as_bytes()).await;
            for chunk in chunks {
                let _ = socket
                    .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                    .await;
                let _ = socket.write_all(chunk).await;
                let _ = socket.write_all(b"\r\n").await;
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        });
        url
    }

    async fn fetch(url: &str) -> reqwest::Response {
        chat_client(url).get(url).send().await.unwrap()
    }

    #[tokio::test]
    async fn body_at_the_limit_is_accepted() {
        let url = serve(b"seven!!", None).await;
        assert_eq!(read_body(fetch(&url).await, 7).await.unwrap(), b"seven!!");
    }

    #[tokio::test]
    #[ignore = "run by only_remote_addresses_use_the_proxy"]
    async fn proxy_child() {
        let server = test_support::Counter::new(200, "");
        for client in [chat_client, loading_chat_client, speech_client] {
            assert!(client(&server.url).get(&server.url).send().await.is_ok());
            // The stub proxy answers 502 for the remote address; without it the name fails.
            let remote = "http://remote.invalid/";
            assert_eq!(
                client(remote).get(remote).send().await.unwrap().status(),
                502
            );
        }
        assert_eq!(server.hits(), 3);
    }

    #[test]
    fn only_remote_addresses_use_the_proxy() {
        assert_eq!(
            test_support::behind_proxy("core::network::tests::proxy_child"),
            3
        );
    }

    #[tokio::test]
    async fn no_client_follows_a_redirect() {
        let other = test_support::Counter::new(200, "");
        let first = test_support::Counter::new(307, &format!("Location: {}/x\r\n", other.url));
        // The second address picks the client a remote server gets; the request is the same.
        for address in [first.url.as_str(), "https://remote.invalid"] {
            for client in [chat_client, loading_chat_client, speech_client] {
                let reply = client(address)
                    .post(&first.url)
                    .body("private")
                    .send()
                    .await;
                assert_eq!(reply.unwrap().status(), 307);
            }
        }
        assert_eq!((first.hits(), other.hits()), (6, 0));
    }

    #[tokio::test]
    async fn body_over_the_limit_is_refused() {
        let url = serve(b"seven!!", None).await;
        assert!(matches!(
            read_body(fetch(&url).await, 6).await,
            Err(BodyError::TooLarge)
        ));
    }

    #[tokio::test]
    async fn declared_length_over_the_limit_is_refused() {
        let url = serve(b"", Some(5_000_000)).await;
        assert!(matches!(
            read_body(fetch(&url).await, 1024).await,
            Err(BodyError::TooLarge)
        ));
    }

    #[tokio::test]
    async fn empty_body_is_empty() {
        let url = serve(b"", None).await;
        assert!(read_body(fetch(&url).await, 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn chunked_body_over_the_limit_is_refused() {
        let url = serve_chunked(&[b"abcd", b"efgh"]).await;
        let response = fetch(&url).await;
        assert!(response.content_length().is_none());
        assert!(matches!(
            read_body(response, 7).await,
            Err(BodyError::TooLarge)
        ));
    }

    #[tokio::test]
    async fn chunked_body_under_the_limit_is_accepted() {
        let url = serve_chunked(&[b"abcd", b"efg"]).await;
        let response = fetch(&url).await;
        assert!(response.content_length().is_none());
        assert_eq!(read_body(response, 8).await.unwrap(), b"abcdefg");
    }
}
