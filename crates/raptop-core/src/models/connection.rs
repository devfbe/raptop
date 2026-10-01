//! # 🔌 Network Connection Models
//!
//! Data structures for active network connections parsed from
//! `/proc/net/tcp`, `/proc/net/tcp6`, `/proc/net/udp`, `/proc/net/udp6`.
//! Provides `ss`/`netstat`-like visibility into socket state.

use serde::{Deserialize, Serialize};

/// 🔌 A single active network connection (socket).
///
/// # Examples
///
/// ```
/// use raptop_core::models::{NetConnection, NetProtocol, NetState};
///
/// let conn = NetConnection::default();
/// assert_eq!(conn.protocol, NetProtocol::Tcp);
/// assert_eq!(conn.state, NetState::Unknown);
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetConnection {
    /// Transport protocol.
    pub protocol: NetProtocol,
    /// Local address (IP:port).
    pub local_addr: String,
    /// Local port number.
    pub local_port: u16,
    /// Remote address (IP:port).
    pub remote_addr: String,
    /// Remote port number.
    pub remote_port: u16,
    /// TCP connection state (or `Stateless` for UDP).
    pub state: NetState,
    /// Owning process ID (from `/proc/net/*` inode → `/proc/PID/fd` mapping).
    pub pid: Option<u32>,
    /// Owning process name (resolved from PID).
    pub process_name: Option<String>,
    /// Socket inode number.
    pub inode: u64,
    /// Receive queue size in bytes.
    pub rx_queue: u64,
    /// Send queue size in bytes.
    pub tx_queue: u64,
}

/// 🌐 Transport protocol.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum NetProtocol {
    /// TCP (Transmission Control Protocol).
    #[default]
    Tcp,
    /// TCP over IPv6.
    Tcp6,
    /// UDP (User Datagram Protocol).
    Udp,
    /// UDP over IPv6.
    Udp6,
}

impl std::fmt::Display for NetProtocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tcp => write!(f, "TCP"),
            Self::Tcp6 => write!(f, "TCP6"),
            Self::Udp => write!(f, "UDP"),
            Self::Udp6 => write!(f, "UDP6"),
        }
    }
}

/// 🔄 TCP connection state.
///
/// Matches the state values from `/proc/net/tcp` (hex encoded).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NetState {
    /// Connection established and data can flow.
    Established,
    /// Sent SYN, waiting for SYN-ACK.
    SynSent,
    /// Received SYN, sent SYN-ACK, waiting for ACK.
    SynRecv,
    /// FIN sent, waiting for ACK or FIN.
    FinWait1,
    /// Received ACK of FIN, waiting for remote FIN.
    FinWait2,
    /// Waiting for enough time to pass to be sure the remote peer
    /// received the ACK of its FIN.
    TimeWait,
    /// Connection closed.
    Close,
    /// Remote has shut down, waiting for close.
    CloseWait,
    /// Both sides have shut down but we haven't closed yet.
    LastAck,
    /// Socket is listening for incoming connections.
    Listen,
    /// Both sides have sent FIN, waiting for ACK.
    Closing,
    /// UDP sockets (stateless protocol).
    Stateless,
    /// Unknown or unrecognized state.
    #[default]
    Unknown,
}

impl NetState {
    /// Parse the hex-encoded TCP state from `/proc/net/tcp`.
    pub fn from_hex(hex: &str) -> Self {
        match hex.trim() {
            "01" => Self::Established,
            "02" => Self::SynSent,
            "03" => Self::SynRecv,
            "04" => Self::FinWait1,
            "05" => Self::FinWait2,
            "06" => Self::TimeWait,
            "07" => Self::Close,
            "08" => Self::CloseWait,
            "09" => Self::LastAck,
            "0A" => Self::Listen,
            "0B" => Self::Closing,
            _ => Self::Unknown,
        }
    }
}

impl NetState {
    /// Rank for "interesting first" sorting.
    ///
    /// Sockets a user actually looks for — listeners and live connections —
    /// rank before the churn of half-closed and `TIME_WAIT` sockets, which
    /// otherwise bury the list on a busy machine.
    ///
    /// # Examples
    ///
    /// ```
    /// use raptop_core::models::NetState;
    ///
    /// assert!(NetState::Listen.sort_rank() < NetState::TimeWait.sort_rank());
    /// assert!(NetState::Established.sort_rank() < NetState::Close.sort_rank());
    /// ```
    pub fn sort_rank(self) -> u8 {
        match self {
            Self::Listen => 0,
            Self::Established => 1,
            // Sockets mid-handshake or mid-teardown: still live, less common.
            Self::SynSent | Self::SynRecv | Self::FinWait1 | Self::FinWait2 | Self::Closing => 2,
            Self::Stateless => 3,
            // Residue: nothing flows through these any more.
            Self::TimeWait | Self::Close | Self::CloseWait | Self::LastAck => 4,
            Self::Unknown => 5,
        }
    }
}

impl std::fmt::Display for NetState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Established => write!(f, "ESTABLISHED"),
            Self::SynSent => write!(f, "SYN_SENT"),
            Self::SynRecv => write!(f, "SYN_RECV"),
            Self::FinWait1 => write!(f, "FIN_WAIT1"),
            Self::FinWait2 => write!(f, "FIN_WAIT2"),
            Self::TimeWait => write!(f, "TIME_WAIT"),
            Self::Close => write!(f, "CLOSE"),
            Self::CloseWait => write!(f, "CLOSE_WAIT"),
            Self::LastAck => write!(f, "LAST_ACK"),
            Self::Listen => write!(f, "LISTEN"),
            Self::Closing => write!(f, "CLOSING"),
            Self::Stateless => write!(f, "STATELESS"),
            Self::Unknown => write!(f, "UNKNOWN"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_net_state_from_hex() {
        assert_eq!(NetState::from_hex("01"), NetState::Established);
        assert_eq!(NetState::from_hex("0A"), NetState::Listen);
        assert_eq!(NetState::from_hex("06"), NetState::TimeWait);
        assert_eq!(NetState::from_hex("FF"), NetState::Unknown);
    }

    #[test]
    fn test_net_state_display() {
        assert_eq!(NetState::Established.to_string(), "ESTABLISHED");
        assert_eq!(NetState::Listen.to_string(), "LISTEN");
        assert_eq!(NetState::TimeWait.to_string(), "TIME_WAIT");
    }

    #[test]
    fn test_net_protocol_display() {
        assert_eq!(NetProtocol::Tcp.to_string(), "TCP");
        assert_eq!(NetProtocol::Tcp6.to_string(), "TCP6");
        assert_eq!(NetProtocol::Udp.to_string(), "UDP");
        assert_eq!(NetProtocol::Udp6.to_string(), "UDP6");
    }

    #[test]
    fn test_net_connection_default() {
        let conn = NetConnection::default();
        assert_eq!(conn.protocol, NetProtocol::Tcp);
        assert_eq!(conn.state, NetState::Unknown);
        assert!(conn.local_addr.is_empty());
        assert_eq!(conn.pid, None);
    }

    #[test]
    fn test_net_connection_serialization() {
        let conn = NetConnection {
            protocol: NetProtocol::Tcp,
            local_addr: "127.0.0.1".to_string(),
            local_port: 8080,
            remote_addr: "10.0.0.1".to_string(),
            remote_port: 443,
            state: NetState::Established,
            pid: Some(1234),
            process_name: Some("nginx".to_string()),
            inode: 12345,
            rx_queue: 0,
            tx_queue: 128,
        };
        let json = serde_json::to_string(&conn).expect("should serialize");
        assert!(json.contains("8080"));
        assert!(json.contains("nginx"));
        assert!(json.contains("Established"));
    }
}
