//! Counts what one caller asked for within a window of time. Mirrors
//! `apps/api/src/http/window-counter.ts`.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rakazo_core::locks::hold;

const KEYS_MAX: usize = 10_000;

struct Window {
    start: Instant,
    count: u32,
}

impl Window {
    fn counted(&mut self) -> u32 {
        self.count = self.count.saturating_add(1);
        self.count
    }
}

#[derive(Default)]
struct Windows {
    open: HashMap<String, Window>,
    /// Their names, the first to open first.
    order: VecDeque<String>,
    /// Shared by every caller while the table is full, so a flood of names cannot reset anyone's
    /// window or take up more memory.
    overflow: Option<Window>,
}

pub struct WindowCounter {
    length: Duration,
    windows: Mutex<Windows>,
}

impl WindowCounter {
    pub fn new(length: Duration) -> Self {
        Self {
            length,
            windows: Mutex::default(),
        }
    }

    /// How often `key` asked in the window open now, this time included.
    pub fn count(&self, key: String) -> u32 {
        self.count_at(key, Instant::now())
    }

    fn count_at(&self, key: String, now: Instant) -> u32 {
        let over = |window: &Window| now.duration_since(window.start) >= self.length;
        let mut windows = hold(&self.windows);
        while let Some(oldest) = windows.order.front() {
            if windows.open.get(oldest).is_some_and(|window| !over(window)) {
                break;
            }
            if let Some(oldest) = windows.order.pop_front() {
                windows.open.remove(&oldest);
            }
        }
        if let Some(window) = windows.open.get_mut(&key) {
            return window.counted();
        }
        let new = Window {
            start: now,
            count: 0,
        };
        if windows.open.len() < KEYS_MAX {
            windows.order.push_back(key.clone());
            return windows.open.entry(key).or_insert(new).counted();
        }
        if windows.overflow.as_ref().is_some_and(over) {
            windows.overflow = None;
        }
        windows.overflow.get_or_insert(new).counted()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_ends_and_a_flood_shares_one() {
        let minute = Duration::from_secs(60);
        let counter = WindowCounter::new(minute);
        let now = Instant::now();
        let count = |key: &str, at| counter.count_at(key.into(), at);
        assert_eq!((count("a", now), count("a", now)), (1, 2));
        for index in 1..KEYS_MAX {
            assert_eq!(count(&index.to_string(), now), 1);
        }
        assert_eq!((count("late", now), count("later", now)), (1, 2));
        assert_eq!(count("a", now), 3);
        assert_eq!(count("a", now + minute), 1);
        assert_eq!(hold(&counter.windows).open.len(), 1);
    }
}
