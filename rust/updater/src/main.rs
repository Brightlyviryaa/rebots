use std::process::ExitCode;

use rakazo_core::environment::Environment;
use rakazo_core::logging::Logger;
use rakazo_core::serve::{OnStop, raise_file_limit, serve};
use rakazo_core::upstream;
use rakazo_updater::settings::Settings;
use rakazo_updater::{Updater, routes, schedule};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

type StartError = Box<dyn std::error::Error + Send + Sync>;

async fn run() -> Result<(), StartError> {
    let environment = Environment::process();
    let env = |name: &str| environment.get(name);
    let (connector, ca_ignored) = upstream::connector(&env)?;
    let client = upstream::client(connector);
    let log = Logger::from_env("rakazo-updater", &env, &client)?;
    if let Some(reason) = ca_ignored {
        log.warn("updater.extra_ca_ignored", &[("reason", reason.into())]);
    }
    let settings = Settings::load(&env)?;
    if let Some(reason) = settings.schedule_refusal {
        log.warn(reason, &[]);
    }
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let listener = TcpListener::bind((settings.host.as_str(), settings.port)).await?;
    let fields = [
        ("http.host", settings.host.as_str().into()),
        ("http.port", settings.port.into()),
        ("updater.deploy_dir", settings.folder.as_str().into()),
    ];
    let updater = Updater::new(settings, &env, log.clone());
    log.info("updater listening", &fields);
    let stop = CancellationToken::new();
    let scheduled = tokio::spawn(schedule::run(updater.clone(), stop.clone()));
    let (connections, closing) = (TaskTracker::new(), CancellationToken::new());
    let own = updater.clone();
    let answer = move |_, request| routes::answer(own.clone(), request);
    let serving = serve(
        listener,
        &connections,
        closing.clone(),
        OnStop::Drain,
        answer,
    );
    // The API can still ask how an update went while the last one is waited for.
    let stopping = async {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        stop.cancel();
        let _ = scheduled.await;
        updater.settled().await;
        closing.cancel();
    };
    tokio::join!(serving, stopping);
    updater.settled().await;
    log.flush().await;
    Ok(())
}

fn main() -> ExitCode {
    raise_file_limit();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("updater startup failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let done = runtime.block_on(run());
    runtime.shutdown_background();
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("updater startup failed: {error}");
            ExitCode::FAILURE
        }
    }
}
