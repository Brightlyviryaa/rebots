//! Ends an open screen when its access ends.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::authority::Check;
use super::target::Target;
use super::{capability_expiry, with};
use crate::server::App;
use rakazo_core::body::OwnedTask;
use rakazo_core::logging::Bindings;

const RECHECK: Duration = Duration::from_secs(1);
/// An authority that cannot answer is ridden out for at most this long after the last check that
/// said yes was sent.
const UNCONFIRMED_MAX: Duration = Duration::from_secs(6);
/// About 24 days, the longest a Node timer waits; capabilities live far shorter than that.
const LONGEST_WAIT: Duration = Duration::from_millis((1 << 31) - 1);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Revoked {
    Denied,
    UnconfirmedWindow,
    Expired,
}

impl Revoked {
    fn reason(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::UnconfirmedWindow => "unconfirmed_window",
            Self::Expired => "expired",
        }
    }
}

/// Returns once the screen must close. Deadlines hold whatever a slow or stuck check is doing.
async fn until_revoked<C: Future<Output = Check>>(
    confirmed_at: Instant,
    expires_in: Option<Duration>,
    mut check: impl FnMut() -> C,
    mut on_unavailable: impl FnMut(u32),
) -> Revoked {
    let expired = async {
        match expires_in {
            Some(left) => tokio::time::sleep(left.min(LONGEST_WAIT)).await,
            None => std::future::pending().await,
        }
    };
    let mut confirmed_until = confirmed_at + UNCONFIRMED_MAX;
    let mut unavailable = 0;
    tokio::pin!(expired);
    loop {
        let mut sent_at = Instant::now();
        let recheck = async {
            tokio::time::sleep(RECHECK).await;
            sent_at = Instant::now();
            check().await
        };
        let result = tokio::select! {
            () = &mut expired => return Revoked::Expired,
            () = tokio::time::sleep_until(confirmed_until) => return Revoked::UnconfirmedWindow,
            result = recheck => result,
        };
        match result {
            Check::Denied => return Revoked::Denied,
            Check::Allowed => {
                confirmed_until = sent_at + UNCONFIRMED_MAX;
                unavailable = 0;
            }
            Check::Unavailable => {
                unavailable += 1;
                on_unavailable(unavailable);
            }
        }
    }
}

/// Watches an open screen for as long as the returned task is held; `kill` closes it.
pub fn watch(
    app: &Arc<App>,
    path: String,
    opened: Target,
    confirmed_at: Instant,
    transport: &'static str,
    bindings: Bindings,
    kill: CancellationToken,
) -> OwnedTask {
    let app = app.clone();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let expires_in =
        capability_expiry(&path).map(|at| Duration::from_millis(at).saturating_sub(now));
    OwnedTask::spawn(async move {
        let revoked = until_revoked(
            confirmed_at,
            expires_in,
            || app.authority.check(&path, &opened),
            |consecutive| {
                app.settings.log.warn(
                    "screen.proxy.recheck_unavailable",
                    &with(
                        &bindings,
                        [
                            ("screen.transport", transport.into()),
                            ("screen.consecutive", consecutive.into()),
                        ],
                    ),
                );
            },
        )
        .await;
        let event = if transport == "http" {
            "screen.proxy.http_revoked"
        } else {
            "screen.proxy.websocket_revoked"
        };
        let reason = [("screen.revoke_reason", revoked.reason().into())];
        app.settings.log.warn(event, &with(&bindings, reason));
        kill.cancel();
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    async fn run(answers: &[(Check, u64)], expires_in: Option<u64>) -> (Revoked, u128, Vec<u32>) {
        let start = Instant::now();
        let answers = RefCell::new(VecDeque::from(answers.to_vec()));
        let mut reported = Vec::new();
        let revoked = until_revoked(
            start,
            expires_in.map(Duration::from_millis),
            || {
                let (answer, takes) = answers
                    .borrow_mut()
                    .pop_front()
                    .unwrap_or((Check::Unavailable, 0));
                async move {
                    tokio::time::sleep(Duration::from_millis(takes)).await;
                    answer
                }
            },
            |consecutive| reported.push(consecutive),
        )
        .await;
        (revoked, start.elapsed().as_millis(), reported)
    }

    #[tokio::test(start_paused = true)]
    async fn ends_a_refused_screen_at_once() {
        let checks = [(Check::Allowed, 0), (Check::Denied, 0)];
        assert_eq!(run(&checks, None).await, (Revoked::Denied, 2_000, vec![]));
    }

    #[tokio::test(start_paused = true)]
    async fn rides_out_an_outage_only_for_the_window() {
        // The yes was asked for at 1 s, so the window ends at 7 s.
        let (revoked, at, reported) = run(&[(Check::Allowed, 500)], None).await;
        assert_eq!((revoked, at), (Revoked::UnconfirmedWindow, 7_000));
        assert_eq!(reported, [1, 2, 3, 4, 5]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stuck_check_cannot_stretch_a_deadline() {
        let stuck = [(Check::Allowed, 60_000)];
        assert_eq!(run(&stuck, None).await.0, Revoked::UnconfirmedWindow);
        assert_eq!(
            run(&stuck, Some(2_500)).await,
            (Revoked::Expired, 2_500, vec![])
        );
    }
}
