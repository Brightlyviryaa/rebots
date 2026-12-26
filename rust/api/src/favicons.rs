//! The icons of sites that messages link to. The server looks them up, so that no client contacts a
//! linked site or a service for icons. Mirrors `packages/adapters/src/web/favicon.ts`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use indexmap::IndexMap;
use rakazo_core::fetch::REFUSED;
use rakazo_core::locks::hold;
use rakazo_core::web::icons::{declared, origin};
use rakazo_core::web::{Page, Reading, read};
use rakazo_images::icon::png;
use tokio::sync::{OnceCell, Semaphore, SemaphorePermit};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, timeout};

use crate::auth::audit;
use crate::rpc::Call;

const PORTS: &[u16] = &[80, 443];
const PAGE: Reading<'static> = Reading {
    accept: None,
    authorization: None,
    limit: Duration::from_millis(2_500),
    most_bytes: 256 * 1024,
    cut: true,
    hops: 3,
    ports: Some(PORTS),
};
/// Many sites declare only a large icon for phones.
const ICON: Reading<'static> = Reading {
    accept: Some("image/png,image/x-icon,image/*;q=0.8"),
    cut: false,
    ..PAGE
};
const MOST_ICONS: usize = 3;
/// How long one lookup may take, so that a slow site keeps no turn for the limits of all its reads.
const LOOKUP: Duration = Duration::from_secs(6);
const AT_ONCE: usize = 4;
const MOST_WAITING: usize = 32;
const WAIT: Duration = Duration::from_secs(2);
const KEPT: usize = 2_000;
/// Anyone who posts links decides how many icons are kept, and some are large.
const KEPT_BYTES: usize = 16 * 1024 * 1024;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// An icon as an address with the picture in it.
type Icon = Option<Arc<str>>;

#[derive(Clone)]
pub enum Answer {
    Found(Icon),
    /// Too many are looked up already. The site may have an icon.
    Busy,
}

/// The icons by origin, the one asked for longest ago first.
#[derive(Default)]
struct Kept {
    icons: IndexMap<String, (Icon, Instant)>,
    bytes: usize,
    looking: HashMap<String, Arc<OnceCell<Answer>>>,
}

impl Kept {
    fn forget(&mut self, origin: &str) -> Option<(Icon, Instant)> {
        let kept = self.icons.shift_remove(origin)?;
        self.bytes -= kept.0.as_deref().map_or(0, str::len);
        Some(kept)
    }

    fn keep(&mut self, origin: String, icon: Icon, until: Instant) {
        self.forget(&origin);
        self.bytes += icon.as_deref().map_or(0, str::len);
        self.icons.insert(origin, (icon, until));
        while self.icons.len() > KEPT || self.bytes > KEPT_BYTES {
            let Some((oldest, _)) = self.icons.first() else {
                return;
            };
            let oldest = oldest.clone();
            self.forget(&oldest);
        }
    }

    fn get(&mut self, origin: &str) -> Option<Icon> {
        let (icon, until) = self.forget(origin)?;
        if until <= Instant::now() {
            return None;
        }
        self.keep(origin.to_owned(), icon.clone(), until);
        Some(icon)
    }
}

pub struct Favicons {
    kept: Mutex<Kept>,
    turns: Semaphore,
    waiting: Semaphore,
}

impl Default for Favicons {
    fn default() -> Self {
        Self {
            kept: Mutex::default(),
            turns: Semaphore::new(AT_ONCE),
            waiting: Semaphore::new(MOST_WAITING),
        }
    }
}

/// Reads a public address. That one was refused for leading into a private network is recorded.
async fn fetched(call: &Call, address: &str, reading: &Reading<'_>) -> Option<Page> {
    let services = &call.services;
    match read(&services.outside.pages, address, reading).await {
        Ok(page) => Some(page),
        Err(failure) => {
            if failure.is(REFUSED) {
                audit::egress_refused(services, &call.actor, &call.caller, &failure).await;
            }
            None
        }
    }
}

async fn find(call: &Call, origin: &str) -> Icon {
    let page = fetched(call, &format!("{origin}/"), &PAGE).await;
    let (home, mut icons) = match page {
        Some(Page { url, body }) => {
            let home = url.origin().ascii_serialization();
            let icons = spawn_blocking(move || {
                let html = String::from_utf8_lossy(&body);
                declared(html.trim_start_matches('\u{feff}'), &url)
            });
            (home, icons.await.ok()?)
        }
        None => (origin.to_owned(), Vec::new()),
    };
    // The icon is where the page was found in the end, such as under `www`.
    let usual = format!("{home}/favicon.ico");
    if !icons.contains(&usual) {
        icons.push(usual);
    }
    for address in icons.iter().take(MOST_ICONS) {
        let Some(Page { body, .. }) = fetched(call, address, &ICON).await else {
            continue;
        };
        // The bytes say what it is, whatever the site says.
        let icon = spawn_blocking(move || png(&body).ok().flatten()).await;
        if let Ok(Some(icon)) = icon {
            let icon = STANDARD.encode(icon);
            return Some(format!("data:image/png;base64,{icon}").into());
        }
    }
    None
}

impl Favicons {
    async fn turn(&self) -> Option<SemaphorePermit<'_>> {
        if let Ok(turn) = self.turns.try_acquire() {
            return Some(turn);
        }
        let _place = self.waiting.try_acquire().ok()?;
        timeout(WAIT, self.turns.acquire()).await.ok()?.ok()
    }

    async fn look(&self, call: &Call, origin: &str) -> Answer {
        let Some(_turn) = self.turn().await else {
            return Answer::Busy;
        };
        Answer::Found(timeout(LOOKUP, find(call, origin)).await.ok().flatten())
    }

    /// The icon of the site an origin belongs to. Whoever asks for the same one meanwhile waits
    /// for it.
    pub async fn of(&self, call: &Call, asked: &str) -> Answer {
        let Some(origin) = origin(asked) else {
            return Answer::Found(None);
        };
        let looking = {
            let mut kept = hold(&self.kept);
            if let Some(icon) = kept.get(&origin) {
                return Answer::Found(icon);
            }
            kept.looking.entry(origin.clone()).or_default().clone()
        };
        let answer = looking.get_or_init(|| self.look(call, &origin)).await;
        let mut kept = hold(&self.kept);
        let is_own = |own: &Arc<_>| Arc::ptr_eq(own, &looking);
        if kept.looking.get(&origin).is_some_and(is_own) {
            kept.looking.remove(&origin);
            if let Answer::Found(icon) = answer {
                let days = if icon.is_some() { 7 } else { 1 };
                kept.keep(origin, icon.clone(), Instant::now() + DAY * days);
            }
        }
        answer.clone()
    }
}

#[cfg(test)]
mod tests {
    use futures_util::future::join_all;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_few_sites_are_looked_up_at_once_and_a_queue_has_an_end() {
        let icons = Favicons::default();
        let turns = join_all((0..AT_ONCE).map(|_| icons.turn())).await;
        assert!(turns.iter().all(Option::is_some));
        let asked = Instant::now();
        let left = async {
            let refused = icons.turn().await.is_none() && asked.elapsed().is_zero();
            tokio::time::sleep(WAIT / 2).await;
            drop(turns);
            refused
        };
        let waiting = join_all((0..MOST_WAITING).map(|_| icons.turn()));
        let (waited, refused) = tokio::join!(waiting, left);
        assert!(refused);
        assert_eq!(waited.iter().filter(|turn| turn.is_some()).count(), AT_ONCE);
        assert_eq!(asked.elapsed(), WAIT);
    }

    #[test]
    fn the_icons_asked_for_longest_ago_make_room() {
        let mut kept = Kept::default();
        let until = Instant::now() + DAY;
        let large: Icon = Some("x".repeat(KEPT_BYTES / 2).into());
        kept.keep("a".into(), large.clone(), until);
        kept.keep("b".into(), large.clone(), until);
        assert!(kept.get("a").is_some());
        kept.keep("c".into(), Some("x".into()), until);
        assert!(kept.get("b").is_none() && kept.get("a").is_some() && kept.get("c").is_some());
        assert_eq!(kept.bytes, KEPT_BYTES / 2 + 1);
        for site in 0..KEPT {
            kept.keep(site.to_string(), None, until);
        }
        assert_eq!((kept.icons.len(), kept.bytes), (KEPT, 0));
        kept.keep("old".into(), None, Instant::now());
        assert!(kept.get("old").is_none());
    }
}
