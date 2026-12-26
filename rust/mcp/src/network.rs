//! What a connection needs of the process it is made in.

use std::sync::Arc;

use rakazo_core::egress::Proxies;
use rakazo_core::failure::Failure;
use rakazo_core::logging::Logger;
use rakazo_core::upstream::Trust;

/// Records that a host was not asked.
pub type Record = Arc<dyn Fn(&Failure) + Send + Sync>;

#[derive(Clone)]
pub struct Network {
    pub trust: Trust,
    /// The operator's proxies.
    pub proxies: Arc<Proxies>,
    /// Whether the operator lets tool servers be on this machine and its network.
    pub allow_private: bool,
    pub log: Logger,
    pub refused: Record,
}
