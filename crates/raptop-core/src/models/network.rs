//! # 🌐 Network Models
//!
//! Data structures for per-interface network traffic metrics.

use serde::{Deserialize, Serialize};

/// 🌐 Network interface snapshot.
///
/// Contains both instantaneous rates (bytes/sec since last refresh)
/// and cumulative totals (since boot / interface up).
///
/// # Examples
///
/// ```
/// use raptop_core::models::NetworkSnapshot;
///
/// let net = NetworkSnapshot::default();
/// assert!(net.interface_name.is_empty());
/// assert_eq!(net.rx_bytes_per_sec, 0);
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetworkSnapshot {
    /// Interface name (e.g., "eth0", "wlan0", "lo").
    pub interface_name: String,

    // — Rates (bytes per second, computed between refreshes) —
    /// Received bytes per second.
    pub rx_bytes_per_sec: u64,
    /// Transmitted bytes per second.
    pub tx_bytes_per_sec: u64,

    // — Cumulative totals —
    /// Total bytes received since boot.
    pub total_rx_bytes: u64,
    /// Total bytes transmitted since boot.
    pub total_tx_bytes: u64,

    // — Packet counters —
    /// Total packets received.
    pub rx_packets: u64,
    /// Total packets transmitted.
    pub tx_packets: u64,

    // — Error counters —
    /// Total receive errors.
    pub rx_errors: u64,
    /// Total transmit errors.
    pub tx_errors: u64,

    // — Drop counters —
    /// Total receive drops (packets dropped by kernel/driver).
    pub rx_drops: u64,
    /// Total transmit drops.
    pub tx_drops: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_network_default() {
        let net = NetworkSnapshot::default();
        assert!(net.interface_name.is_empty());
        assert_eq!(net.rx_bytes_per_sec, 0);
        assert_eq!(net.tx_bytes_per_sec, 0);
    }

    #[test]
    fn test_network_snapshot_serialization() {
        let net = NetworkSnapshot {
            interface_name: "eth0".to_string(),
            rx_bytes_per_sec: 1_000_000,
            tx_bytes_per_sec: 500_000,
            total_rx_bytes: 10_000_000_000,
            total_tx_bytes: 5_000_000_000,
            rx_packets: 1000,
            tx_packets: 500,
            rx_errors: 0,
            tx_errors: 0,
            rx_drops: 0,
            tx_drops: 0,
        };
        let json = serde_json::to_string(&net).unwrap();
        assert!(json.contains("eth0"));
        assert!(json.contains("1000000"));
    }
}
