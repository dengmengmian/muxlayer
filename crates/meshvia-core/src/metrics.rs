use meshvia_types::{MeshError, RuntimeState};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic counters for one instance. They are diagnostics, not authority for
/// lifecycle state; the state machine remains the single truth source.
#[derive(Debug, Default)]
pub struct RuntimeMetrics {
    packets_in: AtomicU64,
    packets_out: AtomicU64,
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
    packet_drops: AtomicU64,
    read_errors: AtomicU64,
    write_errors: AtomicU64,
    network_changes: AtomicU64,
    selftests_passed: AtomicU64,
    selftests_failed: AtomicU64,
    outbound_backpressure: AtomicU64,
}

macro_rules! counter {
    ($name:ident, $getter:ident) => {
        pub fn $name(&self) {
            self.$getter.fetch_add(1, Ordering::Relaxed);
        }
    };
}

impl RuntimeMetrics {
    counter!(record_packet_in, packets_in);
    counter!(record_packet_out, packets_out);
    counter!(record_drop, packet_drops);
    counter!(record_read_error, read_errors);
    counter!(record_write_error, write_errors);
    counter!(record_network_change, network_changes);
    counter!(record_selftest_passed, selftests_passed);
    counter!(record_selftest_failed, selftests_failed);
    counter!(record_backpressure, outbound_backpressure);

    pub fn add_bytes_in(&self, bytes: usize) {
        self.bytes_in
            .fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    pub fn add_bytes_out(&self, bytes: usize) {
        self.bytes_out
            .fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    pub fn packet_in_count(&self) -> u64 {
        self.packets_in.load(Ordering::Relaxed)
    }

    pub fn packet_out_count(&self) -> u64 {
        self.packets_out.load(Ordering::Relaxed)
    }

    pub fn drop_count(&self) -> u64 {
        self.packet_drops.load(Ordering::Relaxed)
    }

    pub fn network_change_count(&self) -> u64 {
        self.network_changes.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            packets_in: self.packets_in.load(Ordering::Relaxed),
            packets_out: self.packets_out.load(Ordering::Relaxed),
            bytes_in: self.bytes_in.load(Ordering::Relaxed),
            bytes_out: self.bytes_out.load(Ordering::Relaxed),
            packet_drops: self.packet_drops.load(Ordering::Relaxed),
            read_errors: self.read_errors.load(Ordering::Relaxed),
            write_errors: self.write_errors.load(Ordering::Relaxed),
            network_changes: self.network_changes.load(Ordering::Relaxed),
            selftests_passed: self.selftests_passed.load(Ordering::Relaxed),
            selftests_failed: self.selftests_failed.load(Ordering::Relaxed),
            outbound_backpressure: self.outbound_backpressure.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MetricsSnapshot {
    pub packets_in: u64,
    pub packets_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub packet_drops: u64,
    pub read_errors: u64,
    pub write_errors: u64,
    pub network_changes: u64,
    pub selftests_passed: u64,
    pub selftests_failed: u64,
    pub outbound_backpressure: u64,
}

/// Serialized state for UI/diagnostics. A snapshot never claims success beyond
/// the counters it observed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSnapshot {
    pub instance_id: meshvia_types::InstanceId,
    pub state: RuntimeState,
    pub generation: u64,
    pub event_sequence: u64,
    pub metrics: MetricsSnapshot,
    pub last_error: Option<MeshError>,
}
