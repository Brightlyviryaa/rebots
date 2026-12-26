//! Tools that members connect.

mod capabilities;
mod connections;
mod marketplace;
mod servers;

use crate::rpc::Handler;

pub fn all() -> impl Iterator<Item = (&'static str, Handler)> {
    capabilities::PROCEDURES
        .into_iter()
        .chain(connections::PROCEDURES)
        .chain(marketplace::PROCEDURES)
        .chain(servers::PROCEDURES)
}
