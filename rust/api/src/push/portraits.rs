//! How a bot looks where there is no page to draw it on. Mirrors
//! `packages/adapters/src/notifications/notification-identity.ts`.

use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use rakazo_core::failure::Failure;
use rakazo_core::js::{prefix, trim};
use rakazo_core::locks::hold;
use rakazo_core::logging::{Level, Logger, inherit};
use rakazo_core::sealed::digest;
use rakazo_images::avatars::drawing::{Appearance, Look};
use rakazo_images::thumbnail::{Thumbnails, thumbnails};
use tokio::sync::{OnceCell, Semaphore};

const KEPT: usize = 1_000;
/// A photo takes up to 64 MiB while it is read.
const DRAWN_AT_ONCE: usize = 2;

type Drawn = Arc<OnceCell<Option<Arc<Thumbnails>>>>;

/// A bot, as the devices that show it name and draw it.
pub struct Sender {
    pub id: String,
    pub name: String,
    pub color: String,
    pub set: Option<String>,
}

impl Sender {
    pub fn shown_name(&self) -> &str {
        match prefix(trim(&self.name), 100) {
            "" => "Bot",
            name => name,
        }
    }
}

/// The pictures drawn before, by the page and the bot. Each is kept with what it was drawn from,
/// so that an edited avatar is drawn again.
pub struct Portraits {
    drawn: Mutex<IndexMap<(Appearance, String), (String, Drawn)>>,
    drawing: Arc<Semaphore>,
}

impl Default for Portraits {
    fn default() -> Self {
        Self {
            drawn: Mutex::default(),
            drawing: Arc::new(Semaphore::new(DRAWN_AT_ONCE)),
        }
    }
}

async fn draw(
    drawing: Arc<Semaphore>,
    bot: &Sender,
    page: Appearance,
) -> Result<Thumbnails, Failure> {
    let turn = drawing.acquire_owned().await;
    let turn = turn.map_err(|error| Failure::of(&error))?;
    let (id, color, set) = (bot.id.clone(), bot.color.clone(), bot.set.clone());
    let drawn = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        let look = Look {
            id: &id,
            color: &color,
            set: set.as_deref(),
        };
        let portrait = look.portrait(page);
        let portrait = portrait.ok_or_else(|| Failure::new("The avatar is no picture"))?;
        thumbnails(&portrait)
    });
    drawn.await.map_err(|error| Failure::of(&error))?
}

impl Portraits {
    /// The bot's picture. Whoever asks for the same one meanwhile waits for it, and one that
    /// cannot be drawn is not tried again.
    pub async fn of(
        &self,
        log: &Logger,
        bot: &Sender,
        page: Appearance,
    ) -> Option<Arc<Thumbnails>> {
        let set = bot.set.as_deref().unwrap_or_default();
        let look = digest(format!("{set}\n{}", bot.color));
        let drawn = {
            let slot = (page, bot.id.clone());
            let mut kept = hold(&self.drawn);
            match kept.get(&slot) {
                Some((known, drawn)) if *known == look => drawn.clone(),
                _ => {
                    kept.shift_remove(&slot);
                    if kept.len() >= KEPT {
                        kept.shift_remove_index(0);
                    }
                    let drawn = Drawn::default();
                    kept.insert(slot, (look, drawn.clone()));
                    drawn
                }
            }
        };
        let picture = drawn.get_or_init(|| async {
            match inherit(draw(self.drawing.clone(), bot, page)).await {
                Ok(drawn) => Some(Arc::new(drawn)),
                Err(failure) => {
                    log.emit(Level::Error, "notification avatar", Some(&failure), &[]);
                    None
                }
            }
        });
        picture.await.clone()
    }
}
