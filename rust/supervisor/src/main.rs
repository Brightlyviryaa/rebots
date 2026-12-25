use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use rakazo_core::environment::Environment;
use rakazo_core::js::{parse_number, safe_integer};
use rakazo_core::logging::Logger;
use rakazo_core::serve::{OnStop, raise_file_limit, serve};
use rakazo_core::upstream;
use rakazo_supervisor::app::App;
use rakazo_supervisor::docker::{Docker, Target};
use rakazo_supervisor::settings::Settings;
use rakazo_supervisor::{print_egress_report, routes};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

type StartError = Box<dyn std::error::Error + Send + Sync>;

fn port(env: &Environment) -> Result<u16, String> {
    let Some(given) = env.get("SUPERVISOR_PORT") else {
        return Ok(7091);
    };
    let port = parse_number(&given).and_then(safe_integer);
    port.and_then(|port| u16::try_from(port).ok())
        .ok_or_else(|| format!("SUPERVISOR_PORT is not a port: {given}"))
}

/// The longest Docker may stay silent.
fn silence(env: &Environment) -> Option<Duration> {
    let limit = env.get("DOCKER_CLIENT_TIMEOUT")?.trim().parse().ok()?;
    (limit > 0).then(|| Duration::from_millis(limit))
}

async fn run() -> Result<(), StartError> {
    let mut environment = Environment::process();
    environment.load_root(&std::env::current_dir()?)?;
    let env = |name: &str| environment.get(name);
    let argument = std::env::args_os().nth(1);
    if argument
        .as_ref()
        .is_some_and(|argument| argument == "egress")
    {
        return Ok(print_egress_report(&env, port(&environment)?).await?);
    }
    let root = match argument {
        Some(root) => std::path::absolute(PathBuf::from(root))?,
        None => std::env::current_dir()?,
    };
    let root = root
        .to_str()
        .ok_or("the repository's folder has a name that is not text")?;
    let docker = Docker::new(Target::from_env(&env)?, silence(&environment));
    let settings = Settings::load(&env, root)?;
    let (connector, ca_ignored) = upstream::connector(&env)?;
    let client = upstream::client(connector);
    let log = Logger::from_env("rakazo-sandbox-supervisor", &env, &client)?;
    if let Some(reason) = ca_ignored {
        log.warn("supervisor.extra_ca_ignored", &[("reason", reason.into())]);
    }
    let host = env("SUPERVISOR_HOST").unwrap_or_else(|| "127.0.0.1".into());
    let port = port(&environment)?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let listener = TcpListener::bind((host.as_str(), port)).await?;
    let port = listener.local_addr()?.port();
    let app = App::new(settings, docker, log.clone());
    app.start_background_work();
    let fields = [("http.host", host.into()), ("http.port", port.into())];
    log.info("supervisor listening", &fields);
    let stop = CancellationToken::new();
    let connections = TaskTracker::new();
    let answer = move |_, request| routes::answer(app.clone(), request);
    let serving = serve(listener, &connections, stop.clone(), OnStop::Drain, answer);
    tokio::pin!(serving);
    tokio::select! {
        () = &mut serving => {}
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
    stop.cancel();
    serving.await;
    log.flush().await;
    Ok(())
}

fn main() -> ExitCode {
    raise_file_limit();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("supervisor startup failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let done = runtime.block_on(run());
    // Commands whose caller left end with the process.
    runtime.shutdown_background();
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("supervisor startup failed: {error}");
            ExitCode::FAILURE
        }
    }
}
