//! Lines on their way to a hosted collector. What waits is bounded: a collector that is down
//! costs its own lines, never this service's memory.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, watch};

use super::health::report_sink_error;
use crate::body::OwnedTask;
use crate::locks::hold;

const MAX_WAITING_BYTES: usize = 32 * 1024 * 1024;

pub struct Limits {
    /// The most lines one request carries.
    pub batch: usize,
    /// The most lines that wait.
    pub waiting: usize,
    /// How long the first line waits for others to join it.
    pub linger: Duration,
}

#[derive(Default)]
struct Queue {
    lines: VecDeque<String>,
    bytes: usize,
    /// Lines a request is carrying right now.
    sending: usize,
}

struct Shared {
    queue: Mutex<Queue>,
    limits: Limits,
    /// Something to send, or no reason left to wait for more.
    wake: Notify,
    hurry: Notify,
    empty: watch::Sender<bool>,
}

pub struct Outbox {
    shared: Arc<Shared>,
    _worker: OwnedTask,
}

impl Shared {
    fn take(&self) -> Vec<String> {
        let mut queue = hold(&self.queue);
        let count = queue.lines.len().min(self.limits.batch);
        let lines: Vec<String> = queue.lines.drain(..count).collect();
        queue.bytes -= lines.iter().map(String::len).sum::<usize>();
        queue.sending = lines.len();
        lines
    }

    fn sent(&self) {
        let mut queue = hold(&self.queue);
        queue.sending = 0;
        self.empty.send_replace(queue.lines.is_empty());
    }

    fn full_batch(&self) -> bool {
        hold(&self.queue).lines.len() >= self.limits.batch
    }
}

impl Outbox {
    /// `send` delivers one batch and reports its own failures.
    pub fn new<F>(limits: Limits, send: impl Fn(Vec<String>) -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            limits,
            wake: Notify::new(),
            hurry: Notify::new(),
            empty: watch::Sender::new(true),
        });
        let worker = shared.clone();
        let task = OwnedTask::spawn(async move {
            loop {
                worker.wake.notified().await;
                loop {
                    if !worker.full_batch() {
                        tokio::select! {
                            () = tokio::time::sleep(worker.limits.linger) => {}
                            () = worker.hurry.notified() => {}
                        }
                    }
                    let lines = worker.take();
                    if lines.is_empty() {
                        break;
                    }
                    send(lines).await;
                    worker.sent();
                }
            }
        });
        Self {
            shared,
            _worker: task,
        }
    }

    pub fn push(&self, line: String) {
        let full_batch = {
            let mut queue = hold(&self.shared.queue);
            if queue.lines.len() >= self.shared.limits.waiting
                || queue.bytes + line.len() > MAX_WAITING_BYTES
            {
                drop(queue);
                report_sink_error("the collector is not keeping up; log lines were dropped");
                return;
            }
            queue.bytes += line.len();
            queue.lines.push_back(line);
            self.shared.empty.send_replace(false);
            queue.lines.len() >= self.shared.limits.batch
        };
        self.shared.wake.notify_one();
        if full_batch {
            self.shared.hurry.notify_one();
        }
    }

    pub async fn flush(&self) {
        let mut empty = self.shared.empty.subscribe();
        while !*empty.borrow_and_update() {
            self.shared.hurry.notify_one();
            if empty.changed().await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outbox(sent: Arc<Mutex<Vec<Vec<String>>>>, takes: Duration) -> Outbox {
        let limits = Limits {
            batch: 2,
            waiting: 4,
            linger: Duration::from_secs(1),
        };
        Outbox::new(limits, move |lines| {
            let sent = sent.clone();
            async move {
                tokio::time::sleep(takes).await;
                hold(&sent).push(lines);
            }
        })
    }

    #[tokio::test(start_paused = true)]
    async fn sends_in_batches_and_flushes_what_waits() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let outbox = outbox(sent.clone(), Duration::from_millis(10));
        outbox.push("a".into());
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(hold(&sent).is_empty());
        outbox.push("b".into());
        outbox.push("c".into());
        let started = tokio::time::Instant::now();
        outbox.flush().await;
        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(*hold(&sent), [vec!["a", "b"], vec!["c"]]);
        outbox.flush().await;
    }

    #[tokio::test(start_paused = true)]
    async fn drops_lines_instead_of_growing() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let outbox = outbox(sent.clone(), Duration::from_secs(60));
        for line in 0..100 {
            outbox.push(line.to_string());
        }
        outbox.flush().await;
        assert_eq!(hold(&sent).concat(), ["0", "1", "2", "3"]);
    }
}
