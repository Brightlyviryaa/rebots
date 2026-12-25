//! What must end does end: nothing a client, the API or a computer does leaves work, sockets or
//! buffers behind, and a screen closes when its access does.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rakazo_core::logging::Logger;
use rakazo_web::config::Settings;
use rakazo_web::server::{App, serve};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

struct World {
    app: Arc<App>,
    address: String,
    /// Streams the API and the screen currently hold open.
    open: Arc<AtomicUsize>,
    denied: Arc<AtomicBool>,
    log: Arc<Mutex<String>>,
    stop: CancellationToken,
    served: TaskTracker,
    _root: tempfile::TempDir,
}

async fn read_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => head.push(byte),
            Err(_) => return String::new(),
        }
    }
    String::from_utf8(head).unwrap()
}

/// An API and a computer in one: `/flood` paths send without end, `/quiet` ones send once.
async fn upstream(
    mut stream: TcpStream,
    port: u16,
    open: Arc<AtomicUsize>,
    denied: Arc<AtomicBool>,
) {
    let head = read_head(&mut stream).await;
    let url = head.split(' ').nth(1).unwrap_or_default().to_owned();
    if url == "/api/internal/screen-target" {
        let mut body = vec![0; 2_048];
        let read = stream.read(&mut body).await.unwrap_or_default();
        let asked = String::from_utf8_lossy(body.get(..read).unwrap()).into_owned();
        let kind = if asked.contains("flood") {
            "flood"
        } else {
            "quiet"
        };
        let answer = format!(
            r#"{{"protocol":"http:","hostname":"127.0.0.1","port":{port},"path":"/{kind}","interactive":false}}"#
        );
        let status = if denied.load(Ordering::SeqCst) {
            "403 Forbidden"
        } else {
            "200 OK"
        };
        let _ = stream
            .write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                )
                .as_bytes(),
            )
            .await;
        return;
    }
    open.fetch_add(1, Ordering::SeqCst);
    let started = if head.to_lowercase().contains("upgrade: websocket") {
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\nhi"
    } else if url.contains("cut") {
        "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npartial"
    } else {
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: 1\n\n"
    };
    if stream.write_all(started.as_bytes()).await.is_ok() && !url.contains("cut") {
        if url.contains("flood") {
            let chunk = vec![b'x'; 64 * 1024];
            while stream.write_all(&chunk).await.is_ok() {}
        } else {
            let mut sink = [0; 1_024];
            while matches!(stream.read(&mut sink).await, Ok(1..)) {}
        }
    }
    open.fetch_sub(1, Ordering::SeqCst);
}

async fn world() -> World {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (open, denied) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (opened, refusing) = (open.clone(), denied.clone());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(upstream(stream, port, opened.clone(), refusing.clone()));
        }
    });
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("dist/assets")).unwrap();
    std::fs::write(root.path().join("dist/index.html"), "<title>app</title>").unwrap();
    std::fs::write(root.path().join("dist/build-id"), "test").unwrap();
    std::fs::write(
        root.path().join("dist/large.bin"),
        vec![0; 32 * 1024 * 1024],
    )
    .unwrap();
    let env = move |name: &str| match name {
        "API_PROXY_TARGET" => Some(format!("http://127.0.0.1:{port}")),
        "SCREEN_PROXY_SECRET" => Some("test-screen-proxy-secret-0123456789abcdef".into()),
        _ => None,
    };
    let log = Arc::new(Mutex::new(String::new()));
    let lines = log.clone();
    let logger = Logger::to_sink("rakazo-web", move |line| {
        let mut lines = lines.lock().unwrap();
        lines.push_str(line);
        lines.push('\n');
    });
    let settings = Settings::load(&env, logger).unwrap();
    let app = App::new(root.path().to_owned(), settings, &env).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let stop = CancellationToken::new();
    let served = TaskTracker::new();
    served.spawn(serve(listener, app.clone(), stop.clone()));
    served.close();
    World {
        app,
        address,
        open,
        denied,
        log,
        stop,
        served,
        _root: root,
    }
}

impl World {
    async fn send(&self, url: &str, more: &str) -> TcpStream {
        let mut client = TcpStream::connect(&self.address).await.unwrap();
        client
            .write_all(format!("GET {url} HTTP/1.1\r\nHost: localhost\r\n{more}\r\n").as_bytes())
            .await
            .unwrap();
        client
    }

    async fn idle(&self, within: Duration) {
        let deadline = Instant::now() + within;
        while !self.app.tasks.is_empty() || self.open.load(Ordering::SeqCst) > 0 {
            assert!(
                Instant::now() < deadline,
                "{} connections and {} upstream streams are still open",
                self.app.tasks.len(),
                self.open.load(Ordering::SeqCst)
            );
            sleep(Duration::from_millis(10)).await;
        }
    }

    async fn streaming(&self) {
        timeout(Duration::from_secs(5), async {
            while self.open.load(Ordering::SeqCst) == 0 {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the upstream was never asked");
    }
}

const SOCKET: &str = "Connection: Upgrade\r\nUpgrade: websocket\r\n";

fn screen(kind: &str, expires_in: Duration) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!(
        "/novnc/session/view/{}.{kind}/file.js",
        (now + expires_in).as_millis()
    )
}

const HOUR: Duration = Duration::from_secs(3_600);

#[tokio::test]
async fn a_client_that_leaves_takes_its_upstream_with_it() {
    let world = world().await;
    for (url, more) in [
        ("/rpc/quiet".to_owned(), ""),
        ("/rpc/flood".to_owned(), ""),
        ("/api/voice/live".to_owned(), SOCKET),
        (screen("quiet", HOUR), ""),
        (screen("flood", HOUR), ""),
        (screen("quiet", HOUR), SOCKET),
        (screen("flood", HOUR), SOCKET),
    ] {
        let mut client = world.send(&url, more).await;
        world.streaming().await;
        client.read_u8().await.unwrap();
        drop(client);
        world.idle(Duration::from_secs(5)).await;
    }
}

#[tokio::test]
async fn an_api_that_drops_mid_stream_closes_the_client() {
    let world = world().await;
    let mut client = world.send("/rpc/cut", "").await;
    let mut seen = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut seen))
        .await
        .unwrap()
        .unwrap();
    assert!(seen.ends_with(b"partial"));
}

/// The client never reads, so the only thing that can notice the refusal is the access check.
#[tokio::test]
async fn a_refusal_closes_a_screen_whose_client_reads_nothing() {
    for more in ["", SOCKET] {
        let world = world().await;
        let client = world.send(&screen("flood", HOUR), more).await;
        world.streaming().await;
        sleep(Duration::from_millis(200)).await;
        assert_eq!(world.open.load(Ordering::SeqCst), 1);
        world.denied.store(true, Ordering::SeqCst);
        world.idle(Duration::from_secs(4)).await;
        assert!(
            world
                .log
                .lock()
                .unwrap()
                .contains(r#""screen.revoke_reason":"denied""#)
        );
        drop(client);
    }
}

#[tokio::test]
async fn an_expired_capability_closes_an_open_screen() {
    let world = world().await;
    let _client = world
        .send(&screen("quiet", Duration::from_millis(500)), SOCKET)
        .await;
    world.streaming().await;
    world.idle(Duration::from_secs(4)).await;
    let log = world.log.lock().unwrap().clone();
    assert!(log.contains(r#""screen.revoke_reason":"expired""#));
    assert!(log.contains(r#""screen.closed_by":"revoked""#));
}

#[tokio::test]
async fn stopping_closes_everything_that_is_open() {
    let world = world().await;
    let _clients = [
        world.send("/rpc/quiet", "").await,
        world.send(&screen("flood", HOUR), SOCKET).await,
        world.send("/large.bin", "").await,
    ];
    world.streaming().await;
    world.stop.cancel();
    timeout(Duration::from_secs(5), world.served.wait())
        .await
        .expect("did not stop");
    world.idle(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn a_crowd_of_aborted_requests_leaves_nothing_open() {
    let descriptors = || std::fs::read_dir("/proc/self/fd").map_or(0, Iterator::count);
    let world = world().await;
    let before = descriptors();
    for _ in 0..10 {
        let mut clients = Vec::new();
        for url in ["/rpc/quiet", "/rpc/flood", "/large.bin", "/", "/api/cut"] {
            for _ in 0..10 {
                clients.push(world.send(url, "").await);
            }
        }
        sleep(Duration::from_millis(20)).await;
        drop(clients);
    }
    world.idle(Duration::from_secs(10)).await;
    sleep(Duration::from_millis(100)).await;
    // Other tests share the process, so allow for theirs; a leak here would be hundreds.
    assert!(descriptors() < before + 60, "{before} -> {}", descriptors());
}
