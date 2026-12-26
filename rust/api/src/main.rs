use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use rakazo_api::config::Settings;
use rakazo_api::realtime::Signals;
use rakazo_api::rpc::Services;
use rakazo_api::rpc::labs::Deployment;
use rakazo_api::server::{App, answer};
use rakazo_api::{Apps, DeviceFlows, Files, Logins, Messaging, Outside, Providers};
use rakazo_contract::Contract;
use rakazo_core::environment::Environment;
use rakazo_core::js::{parse_number, safe_integer};
use rakazo_core::logging::Logger;
use rakazo_core::sealed::Sealer;
use rakazo_core::secrets::encryption_key;
use rakazo_core::serve::{OnStop, raise_file_limit, serve};
use rakazo_core::upstream;
use rakazo_db::outage::Outage;
use rakazo_db::{Database, Options};
use rakazo_malloc::return_large_buffers;
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

type StartError = Box<dyn std::error::Error + Send + Sync>;

/// How long requests may take to finish once the server is told to stop. Streams stay open until
/// then, and their clients connect again elsewhere.
const DRAIN: Duration = Duration::from_secs(20);
const POOL_SIZE: usize = 8;

fn whole(environment: &Environment, name: &str, fallback: i64) -> Result<i64, String> {
    let given = environment.get(name).unwrap_or_default();
    if given.trim().is_empty() {
        return Ok(fallback);
    }
    let number = parse_number(&given).and_then(safe_integer);
    number
        .filter(|number| *number >= 0)
        .ok_or_else(|| format!("{name} is not a whole number"))
}

async fn run() -> Result<(), StartError> {
    let mut environment = Environment::process();
    let root = std::env::current_dir()?;
    environment.load_root(&root)?;
    let env = |name: &str| environment.get(name);
    let (connector, ca_ignored) = upstream::connector(&env)?;
    let client = upstream::client(connector);
    let log = Logger::from_env("rakazo-api", &env, &client)?;
    if let Some(reason) = ca_ignored {
        log.warn("api.extra_ca_ignored", &[("reason", reason.into())]);
    }
    let contract = Contract::load()?;
    let settings = Settings::load(&env, &root, &contract, &log)?;
    let host = env("API_HOST").unwrap_or_else(|| "127.0.0.1".into());
    let port = u16::try_from(whole(&environment, "API_PORT", 3100)?)?;
    let outage = Arc::new(Outage::new(log.clone()));
    let heard = outage.clone();
    let idle = whole(&environment, "DB_POOL_IDLE_MS", 0)?;
    let pool = usize::try_from(whole(&environment, "DB_POOL_MAX", 0)?)?;
    let pool = Some(pool).filter(|size| *size > 0).unwrap_or(POOL_SIZE);
    let options = Options {
        pool_size: Some(pool),
        idle: Some(Duration::from_millis(idle.unsigned_abs())).filter(|idle| !idle.is_zero()),
        application_name: Some("rakazo-api".into()),
        on_success: Some(Arc::new(move || heard.query_succeeded())),
        ..Options::default()
    };
    let url = env("DATABASE_URL").ok_or("Missing DATABASE_URL")?;
    let db = Database::new(&url, &env, options, &log)?;
    let tasks = TaskTracker::new();
    let signals = Signals {
        db: db.clone(),
        outage: outage.clone(),
        log: log.clone(),
        tasks: tasks.clone(),
    };
    let key = encryption_key(&env)?;
    let outside = Outside::from_env(&env)?;
    let http = outside.plain.clone();
    let providers = Providers::from_env(&env, http, log.clone(), key.clone())?;
    let variables: Vec<&str> = environment.names().collect();
    let site = &settings.site;
    let (has_model, published) = (site.models.configured, site.inbound_origin.clone());
    let messaging = Messaging::from_env(&env, &variables, has_model, published, &log)?;
    let services = Services {
        contract,
        warned: Default::default(),
        labs: Deployment::from_env(&env),
        db: db.clone(),
        outage,
        log: log.clone(),
        signals,
        site: settings.site.clone(),
        files: Files::new(&settings.data, db.vault().ring().clone()),
        sealer: Arc::new(Sealer::new(key)),
        page_lists: Default::default(),
        portraits: Default::default(),
        markups: Default::default(),
        favicons: Default::default(),
        client: client.clone(),
        releases: Default::default(),
        outside,
        device_flows: DeviceFlows::new(&settings.auth_secret)?,
        marketplace: Default::default(),
        apps: Apps::new(providers, pool),
        logins: Logins::from_env(&env),
        messaging,
    };
    let services = Arc::new(services);
    let warmed = services.clone();
    tasks.spawn(async move {
        let marketplace = warmed.marketplace.warm(&warmed);
        warmed
            .log
            .best_effort("warm plugin marketplace", marketplace)
            .await;
    });
    let warmed = services.clone();
    tasks.spawn(async move { warmed.apps.providers.warm(&warmed).await });
    let app = App::new(settings, client, services, tasks.clone())?;
    let app = Arc::new(app);
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let listener = TcpListener::bind((host.as_str(), port)).await?;
    let port = listener.local_addr()?.port();
    let fields = [("http.host", host.into()), ("http.port", port.into())];
    log.info("api listening", &fields);
    let stop = CancellationToken::new();
    let answering = move |peer, request| answer(app.clone(), peer, request);
    let serving = serve(listener, &tasks, stop.clone(), OnStop::Drain, answering);
    tokio::pin!(serving);
    tokio::select! {
        () = &mut serving => {}
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
    stop.cancel();
    if tokio::time::timeout(DRAIN, serving).await.is_err() {
        log.info("api stopped with requests open", &[]);
    }
    db.close();
    log.flush().await;
    Ok(())
}

fn main() -> ExitCode {
    return_large_buffers();
    raise_file_limit();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("api startup failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let done = runtime.block_on(run());
    // Streams that outlived the drain end with the process.
    runtime.shutdown_background();
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("api startup failed: {error}");
            ExitCode::FAILURE
        }
    }
}
