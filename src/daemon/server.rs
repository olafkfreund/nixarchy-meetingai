//! Unix socket server: many clients, one broadcast of events.

use std::{
    future::{Future, poll_fn},
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::Arc,
    task::Poll,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{broadcast::error::RecvError, mpsc},
};

use super::{
    protocol::{self, MAX_LINE, Request},
    session::Daemon,
};

/// Bind `path` (its directory becomes `0700`, a stale socket is replaced) and
/// serve until the daemon is told to shut down.
pub async fn serve(path: &Path, daemon: Arc<Daemon>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let accept = || async { listener.accept().await.map(|(stream, _)| stream) };
    accept_clients(accept, &daemon).await;
    let _ = std::fs::remove_file(path);
    Ok(())
}

/// Serve every accepted client until the daemon shuts down.
async fn accept_clients<F: Future<Output = std::io::Result<UnixStream>>>(
    mut accept: impl FnMut() -> F,
    daemon: &Arc<Daemon>,
) {
    loop {
        tokio::select! {
            accepted = accept() => match accepted {
                Ok(stream) => { tokio::spawn(client(stream, daemon.clone())); }
                // Too many open files, for example: ending here would end a running recording.
                Err(error) => {
                    tracing::warn!(%error, "could not accept a connection");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            },
            () = daemon.shutdown.notified() => break,
        }
    }
}

pub(super) async fn client(stream: UnixStream, daemon: Arc<Daemon>) {
    let (read, mut write) = stream.into_split();
    let (out, mut lines) = mpsc::channel::<String>(256);
    let writer = tokio::spawn(async move {
        while let Some(line) = lines.recv().await {
            if write.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let mut events = daemon.subscribe();
    let forward = {
        let out = out.clone();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(value) => {
                        if out.send(format!("{value}\n")).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break,
                }
            }
        })
    };

    let mut reader = BufReader::new(read);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let read = (&mut reader)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut buffer)
            .await;
        // EOF, an error, a line past the cap, or a final line without a newline.
        if !matches!(read, Ok(n) if n > 0)
            || buffer.len() > MAX_LINE
            || buffer.last() != Some(&b'\n')
        {
            break;
        }
        let request = match serde_json::from_slice::<Request>(&buffer) {
            Ok(request) => request,
            Err(error) => {
                let line = protocol::reply(&serde_json::Value::Null, Err(error.to_string()));
                let _ = out.send(line).await;
                continue;
            }
        };
        // Every command starts in order on this connection. A slow one runs up to its first wait
        // here, so what it reads first is in order too, and waits in its own task.
        let provider = (request.cmd == "models.list")
            .then(|| request.args.get("provider").cloned())
            .flatten();
        // Counted from here, so a start that follows on this connection knows of it.
        let calendar = (request.cmd == "calendar.refresh").then(|| daemon.calendar_running());
        let auto_epoch = (request.cmd == "autoshots.start").then(|| daemon.auto_start_received());
        let slow = matches!(
            request.cmd.as_str(),
            "chat.send"
                | "chat.catch_up"
                | "chat.ask_recent"
                | "recipes.run"
                | "autoshots.start"
                | "calendar.refresh"
                | "calendar.check"
                | "screenshot.capture"
                | "screenshots.delete"
                | "series.suggest"
                | "series.accept"
                | "gmail.draft"
                | "voice.enroll"
                | "questions.generate"
                | "providers.status"
                | "providers.test"
                | "dictate.stop"
                | "models.list"
                | "notes.regenerate"
                | "meetings.ask"
        );
        let mut run = Box::pin({
            let (daemon, out) = (daemon.clone(), out.clone());
            async move {
                let result = if let Some(epoch) = auto_epoch {
                    daemon.auto_start_at(epoch, request.origin.as_deref()).await
                } else {
                    daemon
                        .handle(&request.cmd, request.args, request.origin.as_deref())
                        .await
                };
                drop(calendar);
                let _ = out
                    .send(protocol::reply_for(&request.id, result, provider))
                    .await;
            }
        });
        if !slow {
            run.await;
        } else if poll_fn(|cx| Poll::Ready(run.as_mut().poll(cx)))
            .await
            .is_pending()
        {
            tokio::spawn(run);
        }
    }
    forward.abort();
    writer.abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_accept_does_not_end_the_daemon() {
        let root = std::env::temp_dir().join(format!("nm-accept-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let daemon = Daemon::new(super::super::session::Options {
            db_path: root.join("t.db"),
            vault_dir: root.clone(),
            capture: false,
        })
        .unwrap();
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        let mut results = vec![
            Ok(theirs),
            Err(std::io::Error::other("too many open files")),
            Err(std::io::Error::other("too many open files")),
        ];
        let accepting = accept_clients(
            || {
                let result = results.pop();
                async move {
                    match result {
                        Some(result) => result,
                        None => std::future::pending().await,
                    }
                }
            },
            &daemon,
        );
        let asking = async {
            ours.write_all(b"{\"id\":\"1\",\"cmd\":\"state.get\"}\n")
                .await
                .unwrap();
            let mut line = String::new();
            BufReader::new(&mut ours)
                .read_line(&mut line)
                .await
                .unwrap();
            daemon.shutdown.notify_one();
            line
        };
        let both = async { tokio::join!(accepting, asking).1 };
        let line = tokio::time::timeout(std::time::Duration::from_secs(20), both)
            .await
            .expect("a client is served after two failed accepts");
        assert!(!line.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
