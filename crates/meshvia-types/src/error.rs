//! Stable, structured error codes.
//!
//! Business decisions, lifecycle transitions and UI state never depend on error
//! message text. Every failure maps to one code with a fixed category and
//! retryability. Context strings are for diagnostics only, are length-bounded,
//! have control characters removed and must never contain secrets.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    Lifecycle,
    Configuration,
    Capability,
    Permission,
    Platform,
    Packet,
    Protocol,
    Resource,
    Internal,
    NativeHost,
}

macro_rules! define_error_codes {
    ($(
        $variant:ident = $code:literal, $category:ident, $retryable:literal, $wire:literal;
    )*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ErrorCode {
            $($variant,)*
        }

        impl ErrorCode {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            pub const fn code(self) -> u16 {
                match self { $(Self::$variant => $code,)* }
            }

            pub const fn name(self) -> &'static str {
                match self { $(Self::$variant => $wire,)* }
            }

            pub const fn category(self) -> ErrorCategory {
                match self { $(Self::$variant => ErrorCategory::$category,)* }
            }

            pub const fn retryable(self) -> bool {
                match self { $(Self::$variant => $retryable,)* }
            }

            /// Translation key consumed by the UI. Never used for control flow.
            pub const fn message_key(self) -> &'static str {
                match self { $(Self::$variant => concat!("error.", $wire),)* }
            }

            pub fn from_code(code: u16) -> Option<Self> {
                match code {
                    $($code => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

define_error_codes! {
    InvalidStateTransition = 1001, Lifecycle, false, "invalid_state_transition";
    AlreadyRunning = 1002, Lifecycle, false, "already_running";
    NotRunning = 1003, Lifecycle, false, "not_running";
    StartTimeout = 1004, Lifecycle, true, "start_timeout";
    StopTimeout = 1005, Lifecycle, true, "stop_timeout";
    StaleGeneration = 1006, Lifecycle, false, "stale_generation";
    OperationCancelled = 1007, Lifecycle, false, "operation_cancelled";
    RestartFailed = 1008, Lifecycle, true, "restart_failed";
    LifecycleBusy = 1009, Lifecycle, true, "lifecycle_busy";

    InvalidConfiguration = 2001, Configuration, false, "invalid_configuration";
    InvalidInstanceId = 2002, Configuration, false, "invalid_instance_id";
    InvalidDeviceId = 2003, Configuration, false, "invalid_device_id";
    InvalidNetworkId = 2004, Configuration, false, "invalid_network_id";
    InvalidMtu = 2005, Configuration, false, "invalid_mtu";
    MissingTunnelAddress = 2006, Configuration, false, "missing_tunnel_address";
    InvalidRoute = 2007, Configuration, false, "invalid_route";
    InvalidQueueCapacity = 2008, Configuration, false, "invalid_queue_capacity";
    InvalidSecretKey = 2009, Configuration, false, "invalid_secret_key";

    TunUnsupported = 2101, Capability, false, "tun_unsupported";
    Ipv4Unsupported = 2102, Capability, false, "ipv4_unsupported";
    Ipv6Unsupported = 2103, Capability, false, "ipv6_unsupported";
    RouteConfigurationUnsupported = 2104, Capability, false, "route_configuration_unsupported";
    SystemDnsUnsupported = 2105, Capability, false, "system_dns_unsupported";
    NetworkEventsUnsupported = 2106, Capability, false, "network_events_unsupported";
    SecureStorageUnsupported = 2107, Capability, false, "secure_storage_unsupported";
    SocketProtectionUnsupported = 2108, Capability, false, "socket_protection_unsupported";

    PermissionDenied = 3001, Permission, false, "permission_denied";
    PermissionNotDetermined = 3002, Permission, true, "permission_not_determined";
    TunOpenFailed = 3005, Platform, false, "tun_open_failed";
    RouteApplyFailed = 3006, Platform, false, "route_apply_failed";
    RouteRevertFailed = 3007, Platform, false, "route_revert_failed";
    DnsApplyFailed = 3008, Platform, false, "dns_apply_failed";
    DnsRevertFailed = 3009, Platform, false, "dns_revert_failed";
    PlatformIo = 3010, Platform, false, "platform_io";
    PlatformTimeout = 3011, Platform, true, "platform_timeout";
    PlatformUnsupported = 3012, Platform, false, "platform_unsupported";
    PlatformClosed = 3013, Platform, true, "platform_closed";
    SocketFactoryFailed = 3014, Platform, false, "socket_factory_failed";
    SecretStoreFailed = 3015, Platform, false, "secret_store_failed";
    DnsResolutionFailed = 3016, Platform, true, "dns_resolution_failed";
    SystemProxyConflict = 3017, Platform, false, "system_proxy_conflict";
    SystemProxyApplyFailed = 3018, Platform, false, "system_proxy_apply_failed";
    SystemProxyRestoreFailed = 3019, Platform, false, "system_proxy_restore_failed";

    PacketTooShort = 4001, Packet, false, "packet_too_short";
    PacketTooLong = 4002, Packet, false, "packet_too_long";
    InvalidIpVersion = 4003, Packet, false, "invalid_ip_version";
    InvalidIpHeader = 4004, Packet, false, "invalid_ip_header";
    InvalidChecksum = 4005, Packet, false, "invalid_checksum";
    InvalidLength = 4006, Packet, false, "invalid_length";
    UnsupportedPacket = 4007, Packet, false, "unsupported_packet";
    Backpressure = 4008, Packet, true, "backpressure";
    SelfTestTimeout = 4009, Packet, true, "selftest_timeout";
    SelfTestMismatch = 4010, Packet, false, "selftest_mismatch";
    PacketSourceUnauthorized = 4011, Packet, false, "packet_source_unauthorized";
    PacketDestinationUnauthorized = 4012, Packet, false, "packet_destination_unauthorized";

    InvalidSignature = 4101, Protocol, false, "invalid_signature";
    UntrustedDevice = 4102, Permission, false, "untrusted_device";
    DeviceRevoked = 4103, Permission, false, "device_revoked";
    IdentityStoreFailed = 4104, Platform, false, "identity_store_failed";
    HandshakeFailed = 4105, Protocol, false, "handshake_failed";
    ReplayDetected = 4106, Protocol, false, "replay_detected";
    PairingInviteInvalid = 4107, Permission, false, "pairing_invite_invalid";
    PairingPending = 4108, Permission, true, "pairing_pending";
    PairingDenied = 4109, Permission, false, "pairing_denied";
    ControllerUnavailable = 4110, Protocol, true, "controller_unavailable";
    ControllerRejected = 4111, Protocol, false, "controller_rejected";
    RelayUnavailable = 4112, Protocol, true, "relay_unavailable";
    RelayRejected = 4113, Permission, false, "relay_rejected";
    CandidateInvalid = 4114, Protocol, false, "candidate_invalid";
    NetworkUnauthorized = 4115, Permission, false, "network_unauthorized";
    ConnectionTimeout = 4116, Protocol, true, "connection_timeout";
    PathCheckFailed = 4117, Protocol, true, "path_check_failed";
    SessionExpired = 4118, Protocol, false, "session_expired";
    TlsVerificationFailed = 4119, Protocol, false, "tls_verification_failed";

    ProtocolVersionMismatch = 5001, Protocol, false, "protocol_version_mismatch";
    InvalidFrame = 5002, Protocol, false, "invalid_frame";
    FrameTooLarge = 5003, Protocol, false, "frame_too_large";

    BufferPoolExhausted = 6001, Resource, true, "buffer_pool_exhausted";
    TaskJoinFailed = 6002, Resource, false, "task_join_failed";
    TaskAborted = 6003, Resource, true, "task_aborted";
    ChannelClosed = 6004, Resource, true, "channel_closed";

    InternalError = 7001, Internal, false, "internal_error";
    PanicIsolated = 7002, Internal, false, "panic_isolated";
    Unimplemented = 7003, Internal, false, "unimplemented";

    NativeHostUnavailable = 8001, NativeHost, true, "native_host_unavailable";
    NativeHostProtocolMismatch = 8002, NativeHost, false, "native_host_protocol_mismatch";
    ControlFrameTooLarge = 8003, NativeHost, false, "control_frame_too_large";
    ControlUnauthorized = 8004, NativeHost, false, "control_unauthorized";
    ControlHostError = 8005, NativeHost, false, "control_host_error";
    ControlDisconnected = 8006, NativeHost, true, "control_disconnected";
    ControlTimeout = 8007, NativeHost, true, "control_timeout";
}

impl Serialize for ErrorCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.code())
    }
}

impl<'de> Deserialize<'de> for ErrorCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = u16::deserialize(deserializer)?;
        Self::from_code(code)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown MeshVia error code {code}")))
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", self.name(), self.code())
    }
}

/// A typed error. `context` is diagnostic text only, never a control input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeshError {
    pub code: ErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

impl MeshError {
    pub const fn new(code: ErrorCode) -> Self {
        Self {
            code,
            context: None,
        }
    }

    pub fn with_context(code: ErrorCode, context: impl AsRef<str>) -> Self {
        Self {
            code,
            context: Some(sanitize_context(context.as_ref())),
        }
    }

    pub const fn retryable(&self) -> bool {
        self.code.retryable()
    }

    pub const fn category(&self) -> ErrorCategory {
        self.code.category()
    }
}

/// Bound diagnostic context and remove control characters so that a provider or
/// OS message cannot forge log lines or inflate an IPC frame.
fn sanitize_context(raw: &str) -> String {
    const MAX_CHARS: usize = 200;
    raw.chars()
        .filter(|c| !c.is_control())
        .take(MAX_CHARS)
        .collect()
}

impl fmt::Display for MeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.context {
            Some(context) => write!(f, "{} [{}]", self.code, context),
            None => write!(f, "{}", self.code),
        }
    }
}

impl std::error::Error for MeshError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn codes_and_names_are_unique() {
        let mut codes = HashSet::new();
        let mut names = HashSet::new();
        let mut keys = HashSet::new();
        for code in ErrorCode::ALL {
            assert!(codes.insert(code.code()), "duplicate code {}", code.code());
            assert!(names.insert(code.name()), "duplicate name {}", code.name());
            assert!(
                keys.insert(code.message_key()),
                "duplicate key {}",
                code.message_key()
            );
            assert_eq!(ErrorCode::from_code(code.code()), Some(*code));
        }
    }

    #[test]
    fn numeric_code_is_stable_and_json_typed() {
        let error = MeshError::new(ErrorCode::TunUnsupported);
        let json = serde_json::to_string(&error).unwrap();
        assert_eq!(json, "{\"code\":2101}");
        assert_eq!(serde_json::from_str::<MeshError>(&json).unwrap(), error);
        assert!(serde_json::from_str::<ErrorCode>("9999").is_err());
    }

    #[test]
    fn context_cannot_inject_log_lines_and_is_bounded() {
        let error = MeshError::with_context(
            ErrorCode::TunOpenFailed,
            format!("line1\nline2\u{0007}{}", "x".repeat(500)),
        );
        let context = error.context.as_ref().unwrap();
        assert!(!context.contains('\n'));
        assert!(!context.contains('\u{0007}'));
        assert_eq!(context.chars().count(), 200);
    }

    /// P1 reserves 4101..=4118 for identity, trust, controller, relay and
    /// connection errors. They are not packet-processing failures, so their
    /// categories are listed explicitly instead of inheriting the 4xxx Packet
    /// range. Any new P1 code must be added here; otherwise the range test
    /// below fails closed.
    fn p1_category(code: ErrorCode) -> Option<ErrorCategory> {
        use ErrorCode::*;
        Some(match code {
            InvalidSignature
            | HandshakeFailed
            | ReplayDetected
            | ControllerUnavailable
            | ControllerRejected
            | RelayUnavailable
            | CandidateInvalid
            | ConnectionTimeout
            | PathCheckFailed
            | SessionExpired
            | TlsVerificationFailed => ErrorCategory::Protocol,
            UntrustedDevice | DeviceRevoked | PairingInviteInvalid | PairingPending
            | PairingDenied | RelayRejected | NetworkUnauthorized => ErrorCategory::Permission,
            IdentityStoreFailed => ErrorCategory::Platform,
            _ => return None,
        })
    }

    #[test]
    fn categories_follow_fixed_ranges() {
        for code in ErrorCode::ALL {
            if let Some(expected) = p1_category(*code) {
                assert_eq!(code.category(), expected, "{code}");
                continue;
            }
            let expected = match code.code() / 1000 {
                1 => ErrorCategory::Lifecycle,
                2 => match code.code() / 100 {
                    20 => ErrorCategory::Configuration,
                    _ => ErrorCategory::Capability,
                },
                3 => match code.code() {
                    3001 | 3002 => ErrorCategory::Permission,
                    8001..=8007 => ErrorCategory::NativeHost,
                    _ => ErrorCategory::Platform,
                },
                4 => ErrorCategory::Packet,
                5 => ErrorCategory::Protocol,
                6 => ErrorCategory::Resource,
                7 => ErrorCategory::Internal,
                8 => ErrorCategory::NativeHost,
                _ => panic!("unexpected code range"),
            };
            assert_eq!(code.category(), expected, "{code}");
        }
    }
}
