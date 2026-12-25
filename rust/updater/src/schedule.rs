//! Updates to the newest stable release by themselves, when the deployment asked for that.

use std::sync::Arc;
use std::time::Duration;

use rakazo_core::failure::Failure;
use tokio_util::sync::CancellationToken;

use crate::Updater;
use crate::command::truncate;
use crate::record::Record;

/// Everything a failed update says, for a log nobody asked for.
fn explain(record: &Record) -> String {
    let failed = record.steps.iter().filter(|step| !step.ok);
    let failed: Vec<String> = failed
        .map(|step| format!("{}: {}", step.label, step.output))
        .collect();
    let error = record.error.clone().filter(|error| !error.is_empty());
    let parts = [
        error.unwrap_or_else(|| "Scheduled update failed.".into()),
        format!("Recovery status: {}.", record.restart.name()),
        record.advice.clone(),
        truncate(&failed.join("\n")),
    ];
    let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    parts.join("\n")
}

/// One scheduled update.
pub async fn update(updater: &Updater) -> Result<(), Failure> {
    let record = updater.apply_scheduled().await?;
    if record.ok {
        return Ok(());
    }
    Err(Failure::new(explain(&record)))
}

/// Waits a whole interval before each round of work, so a restart never starts one and none
/// overlap. A round that runs is finished before this returns. No interval means no work.
async fn every<F>(interval: Duration, stop: CancellationToken, work: impl Fn() -> F)
where
    F: Future<Output = ()>,
{
    if interval.is_zero() {
        return;
    }
    while stop
        .run_until_cancelled(tokio::time::sleep(interval))
        .await
        .is_some()
    {
        work().await;
    }
}

pub async fn run(updater: Arc<Updater>, stop: CancellationToken) {
    let (updater, log) = (&updater, &updater.log);
    let round = || async move {
        match update(updater).await {
            Ok(()) => log.info("scheduled stable update check completed", &[]),
            Err(failure) => log.error("scheduled stable update failed", &failure, &[]),
        }
    };
    every(updater.settings.interval(), stop, round).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[tokio::test(start_paused = true)]
    async fn waits_a_whole_interval_and_finishes_what_runs() {
        const HOUR: Duration = Duration::from_secs(3_600);
        let stop = CancellationToken::new();
        let (begun, ended) = (Cell::new(0), Cell::new(0));
        let round = || async {
            begun.set(begun.get() + 1);
            tokio::time::sleep(HOUR * 3).await;
            ended.set(ended.get() + 1);
        };
        let watch = async {
            tokio::time::sleep(HOUR - Duration::from_secs(1)).await;
            assert_eq!(begun.get(), 0);
            tokio::time::sleep(HOUR * 4).await;
            assert_eq!((begun.get(), ended.get()), (1, 1));
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert_eq!((begun.get(), ended.get()), (2, 1));
            stop.cancel();
        };
        tokio::join!(every(HOUR, stop.clone(), round), watch);
        assert_eq!((begun.get(), ended.get()), (2, 2));
        every(Duration::ZERO, stop, || async { unreachable!() }).await;
    }
}
