//! Reading what people and models link to: public addresses only, and only so much. Mirrors
//! `packages/adapters/src/web`.

pub mod html;
pub mod icons;
mod read;

pub use read::{Page, Reading, ask, read};
