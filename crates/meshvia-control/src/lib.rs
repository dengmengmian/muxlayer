//! Typed local control channel between the Tauri client and the native VPN host.
//!
//! The WebView never receives VPN privileges. The Tauri Rust process connects to
//! a local socket owned by the same OS user (Network Extension host on macOS,
//! service pipe on Windows) and can only issue the commands defined here.
//!
//! Transport: one newline-delimited JSON request per connection, bounded to
//! 64 KiB. The server authenticates the peer using OS credentials; this layer
//! only validates protocol, framing and typed payloads.

mod client;
mod protocol;

pub use client::{default_endpoint_description, local_platform, ControlClient, CONTROL_PIPE_NAME};
pub use protocol::{
    decode_request, decode_response, encode_frame, validate_request_id, Command, HostProbe,
    NativeCapabilities, NativeStatus, Request, Response, ResponseBody, VpnStatus,
    CONTROL_PROTOCOL_VERSION, MAX_FRAME_BYTES,
};
