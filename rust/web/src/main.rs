use std::path::PathBuf;
use std::process::ExitCode;

use rakazo_core::logging::Logger;
use rakazo_web::{config::Settings, server};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;

type StartError = Box<dyn std::error::Error + Send + Sync>;

async fn run() -> Result<(), StartError> {
    let env = |name: &str| std::env::var(name).ok();
    let root = match std::env::args_os().nth(1) {
        Some(root) => PathBuf::from(root),
        None => std::env::current_dir()?,
    };
    let settings = Settings::load(&env, Logger::console("rakazo-web", &env)?)?;
    let host = env("WEB_HOST")
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| "127.0.0.1".into());
    let port: u16 = match env("WEB_PORT").filter(|port| !port.is_empty()) {
        Some(port) => port
            .trim()
            .parse()
            .map_err(|_| format!("WEB_PORT is not a port: {port}"))?,
        None => 5173,
    };
    let stop = CancellationToken::new();
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let app = server::App::new(root, settings, &env)?;
    let listener = TcpListener::bind((host.as_str(), port)).await?;
    println!("Web listening on {host}:{}", listener.local_addr()?.port());
    let serving = server::serve(listener, app, stop.clone());
    tokio::pin!(serving);
    tokio::select! {
        () = &mut serving => {}
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
    stop.cancel();
    serving.await;
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    rakazo_core::serve::raise_file_limit();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("web startup failed: {error}");
            ExitCode::FAILURE
        }
    }
}
