//! Orderly retirement of the node (docs/spec/configuration.md#ritiro-ordinato-del-nodo,
//! ADR-0043).
//!
//! The first SIGTERM or SIGINT makes `/readyz` answer 503 while the node keeps serving,
//! new connections included, for the shutdown delay: the proxy in front notices and sends
//! new requests to another node. Then the node stops accepting connections and waits for
//! the requests in progress, streams included, with no limit of its own: whoever manages
//! the process decides how long. A second signal cuts every wait.

use std::future::IntoFuture;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Router;
use tokio::net::TcpListener;
use tokio::sync::watch;

/// Signals received so far: the first starts the retirement, the second cuts its waits.
pub type Signals = watch::Receiver<u32>;

/// Counts SIGTERM and SIGINT from now on.
pub fn listen() -> std::io::Result<Signals> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let (tx, rx) = watch::channel(0);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(()) = term.recv() => {}
                Some(()) = int.recv() => {}
                else => return,
            }
            tx.send_modify(|n| *n += 1);
        }
    });
    Ok(rx)
}

/// Resolves once `n` signals have arrived; never if no more can arrive.
pub async fn reached(mut signals: Signals, n: u32) {
    if signals.wait_for(|count| *count >= n).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// How serving ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Every request in progress finished.
    Drained,
    /// A second signal cut the requests still in progress.
    Cut,
}

/// Serves `router` until the node retires. `retiring` turns true at the first signal,
/// for `/readyz`.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    retiring: Arc<AtomicBool>,
    delay: Duration,
    signals: Signals,
) -> std::io::Result<Ended> {
    let notice = {
        let signals = signals.clone();
        async move {
            reached(signals.clone(), 1).await;
            retiring.store(true, Ordering::Relaxed);
            tracing::info!(
                delay_s = delay.as_secs_f64(),
                "retiring: not ready any more, still serving while the proxy notices"
            );
            tokio::select! {
                () = tokio::time::sleep(delay) => {}
                () = reached(signals, 2) => {}
            }
            tracing::info!("retiring: no new connections, finishing the requests in progress");
        }
    };
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(notice)
        .into_future();
    tokio::select! {
        served = server => served.map(|()| Ended::Drained),
        () = reached(signals, 2) => {
            tracing::warn!("second signal: the requests still in progress are cut");
            Ok(Ended::Cut)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use axum::body::Body;
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::routing::get;
    use futures::StreamExt;

    use super::*;

    /// A stream of `chunks` pieces, one every `every`.
    async fn slow(chunks: u32, every: Duration) -> Body {
        let pieces = futures::stream::iter(0..chunks).then(move |i| async move {
            tokio::time::sleep(every).await;
            Ok::<_, std::io::Error>(format!("{i};"))
        });
        Body::from_stream(pieces)
    }

    async fn ready(State(retiring): State<Arc<AtomicBool>>) -> StatusCode {
        if retiring.load(Ordering::Relaxed) {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::OK
        }
    }

    struct Node {
        url: String,
        signal: watch::Sender<u32>,
        ended: tokio::task::JoinHandle<std::io::Result<Ended>>,
    }

    async fn node(delay: Duration, chunks: u32, every: Duration) -> Node {
        let retiring = Arc::new(AtomicBool::new(false));
        let router = Router::new()
            .route("/slow", get(move || slow(chunks, every)))
            .route("/readyz", get(ready))
            .with_state(retiring.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (signal, signals) = watch::channel(0);
        let ended = tokio::spawn(serve(listener, router, retiring, delay, signals));
        Node { url, signal, ended }
    }

    /// A client that opens a new connection for every request, as a proxy checking
    /// readiness would.
    fn fresh() -> reqwest::Client {
        reqwest::Client::builder()
            .pool_max_idle_per_host(0)
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn the_node_retires_without_cutting_a_stream() {
        let n = node(Duration::from_millis(400), 8, Duration::from_millis(150)).await;
        assert_eq!(
            fresh()
                .get(format!("{}/readyz", n.url))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let mut stream = fresh()
            .get(format!("{}/slow", n.url))
            .send()
            .await
            .unwrap()
            .bytes_stream();
        let mut body = String::from_utf8(stream.next().await.unwrap().unwrap().to_vec()).unwrap();

        n.signal.send_modify(|c| *c += 1);
        let signalled = Instant::now();
        // Halfway through the notice: not ready, and new connections are still served.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let notice = fresh()
            .get(format!("{}/readyz", n.url))
            .send()
            .await
            .unwrap();
        assert_eq!(notice.status(), StatusCode::SERVICE_UNAVAILABLE);
        // After it: no new connections.
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(
            fresh()
                .get(format!("{}/readyz", n.url))
                .send()
                .await
                .is_err()
        );
        assert!(!n.ended.is_finished(), "the stream is still in progress");

        while let Some(chunk) = stream.next().await {
            body.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
        }
        assert_eq!(body, "0;1;2;3;4;5;6;7;");
        assert_eq!(n.ended.await.unwrap().unwrap(), Ended::Drained);
        assert!(signalled.elapsed() >= Duration::from_millis(400));
    }

    #[tokio::test]
    async fn a_second_signal_cuts_the_waits() {
        let n = node(Duration::from_secs(30), 100, Duration::from_millis(100)).await;
        let mut stream = fresh()
            .get(format!("{}/slow", n.url))
            .send()
            .await
            .unwrap()
            .bytes_stream();
        stream.next().await.unwrap().unwrap();
        n.signal.send_modify(|c| *c += 1);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let started = Instant::now();
        n.signal.send_modify(|c| *c += 1);
        assert_eq!(n.ended.await.unwrap().unwrap(), Ended::Cut);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn no_delay_stops_accepting_at_once() {
        let n = node(Duration::ZERO, 1, Duration::from_millis(1)).await;
        n.signal.send_modify(|c| *c += 1);
        assert_eq!(n.ended.await.unwrap().unwrap(), Ended::Drained);
        assert!(
            fresh()
                .get(format!("{}/readyz", n.url))
                .send()
                .await
                .is_err()
        );
    }
}
