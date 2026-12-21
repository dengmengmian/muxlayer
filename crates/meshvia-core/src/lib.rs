//! Portable MeshVia core: instance lifecycle, Host wiring and the P0 packet
//! boundary. P1 peer connectivity, P2 forwarding and P3 multi-hop routing are
//! deliberately not implemented here yet.

mod config;
mod manager;
mod metrics;
pub mod packet;
mod runtime;
mod transport;

pub use config::InstanceConfig;
pub use manager::InstanceManager;
pub use metrics::{MetricsSnapshot, RuntimeMetrics, RuntimeSnapshot};
pub use runtime::{MeshRuntime, DEFAULT_EVENT_CAPACITY};
pub use transport::{ForwardingScope, PacketPolicy, PacketTransport};
