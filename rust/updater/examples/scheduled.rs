//! Runs one scheduled update now and prints how it went, for `parity/compare.mjs`.

use rakazo_core::environment::Environment;
use rakazo_core::logging::Logger;
use rakazo_updater::settings::Settings;
use rakazo_updater::{Updater, schedule};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let environment = Environment::process();
    let env = |name: &str| environment.get(name);
    let log = Logger::console("rakazo-updater", &env)?;
    let updater = Updater::new(Settings::load(&env)?, &env, log);
    let error = schedule::update(&updater).await.err();
    let error = error.map(|failure| failure.message);
    let state = updater.state().await;
    let state = state.unwrap_or_else(|failure| serde_json::json!({ "error": failure.message }));
    println!("{}", serde_json::json!({ "error": error, "state": state }));
    Ok(())
}
