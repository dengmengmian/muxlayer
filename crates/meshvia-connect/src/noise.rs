//! Noise XX secure session between two authenticated P1 devices.
//!
//! Pattern: `Noise_XX_25519_ChaChaPoly_BLAKE2s`.
//! - XX provides mutual authentication, identity hiding and forward secrecy.
//! - The prologue binds the network, signaling session, shared connect token,
//!   both device IDs, the key epoch and the datagram frame version, so a
//!   handshake cannot be replayed into another session/network and a peer
//!   cannot silently downgrade to the sequential-nonce datagram format.
//! - After the handshake, the remote X25519 static key is compared with the
//!   pinned key from the peer's Ed25519-signed device certificate.
//!
//! Datagram transport uses `snow::StatelessTransportState` with an explicit
//! Noise nonce carried by every encrypted frame, plus a bounded sliding replay
//! window. Sequential nonces make one UDP loss desynchronize the receiver
//! forever; explicit nonces let datagrams arrive out of order and let later
//! legitimate packets decrypt. A nonce is committed to the replay window only
//! after AEAD authentication succeeds, so unauthenticated or forged nonces
//! cannot advance the window. Sending allocates a nonce before encryption and
//! never reuses it, even when the send fails: gaps are allowed.
//!
//! The implementation uses `snow`, a mature Noise implementation; no
//! cryptographic primitives or custom handshakes are implemented here.

use snow::params::NoiseParams;
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::time::{Duration, Instant};

use meshvia_types::{ErrorCode, MeshError, NetworkId};

use crate::identity::{DeviceId, DeviceIdentity, DeviceRecord};
use crate::wire::{
    token_bytes, InnerMessage, SessionId, MAX_FRAME_PAYLOAD, MAX_HANDSHAKE_PAYLOAD,
    P1_FRAME_VERSION, P1_WIRE_VERSION,
};

pub const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
pub const NOISE_PROLOGUE_DOMAIN: &[u8] = b"meshvia-p1-noise-prologue-v2";
pub const DEFAULT_REKEY_AGE: Duration = Duration::from_secs(3600);
pub const DEFAULT_REKEY_PACKETS: u64 = 1_000_000;
/// Bounded sliding replay window, in packets. At the measured 12k pps data
/// plane this covers roughly 340 ms of reordering, which is larger than the
/// observed direct, UDP-relay and WSS path skews, while the bitmap costs only
/// 512 bytes per live epoch. Mature VPNs use 1024–4096; 4096 is the upper end
/// of that range and is bounded independently of queue depth.
pub const REPLAY_WINDOW: u64 = 4096;
const REPLAY_WORDS: usize = (REPLAY_WINDOW / 64) as usize;
const _: () = assert!(REPLAY_WINDOW % 64 == 0);

#[derive(Debug, Clone)]
pub struct NoiseContext {
    pub network_id: NetworkId,
    pub session_id: SessionId,
    pub token: String,
    pub initiator: DeviceId,
    pub responder: DeviceId,
    /// Key epoch. The initial session is epoch 0. Every completed rekey uses a
    /// fresh Noise handshake and the next epoch number, which is bound into the
    /// prologue so handshake messages cannot be moved between epochs.
    pub epoch: u32,
}

impl NoiseContext {
    fn prologue(&self) -> Result<Vec<u8>, MeshError> {
        let token = token_bytes(&self.token)?;
        let mut bytes =
            Vec::with_capacity(NOISE_PROLOGUE_DOMAIN.len() + 2 + 16 + 16 + 32 + 32 + 32 + 4 + 1);
        bytes.extend_from_slice(NOISE_PROLOGUE_DOMAIN);
        bytes.extend_from_slice(&P1_WIRE_VERSION.to_be_bytes());
        bytes.extend_from_slice(self.network_id.as_bytes());
        bytes.extend_from_slice(self.session_id.as_bytes());
        bytes.extend_from_slice(&token);
        bytes.extend_from_slice(self.initiator.as_bytes());
        bytes.extend_from_slice(self.responder.as_bytes());
        bytes.extend_from_slice(&self.epoch.to_be_bytes());
        // Bind the datagram frame format to the handshake. A peer that still
        // uses sequential nonce frames (version 2) derives a different
        // prologue and cannot complete the handshake; there is no fallback to
        // the known-broken format.
        bytes.push(P1_FRAME_VERSION);
        Ok(bytes)
    }
}

/// Pure rekey policy so tests can evaluate time/packet boundaries without
/// sleeping and the runtime can pass its real elapsed time. A zero threshold
/// is treated as "due immediately" only when explicitly configured; the
/// defaults are one hour and one million packets.
#[derive(Debug, Clone, Copy)]
pub struct RekeyPolicy {
    pub max_age: Duration,
    pub max_packets: u64,
}

impl Default for RekeyPolicy {
    fn default() -> Self {
        Self {
            max_age: DEFAULT_REKEY_AGE,
            max_packets: DEFAULT_REKEY_PACKETS,
        }
    }
}

impl RekeyPolicy {
    pub fn due(&self, elapsed: Duration, packets: u64) -> bool {
        elapsed >= self.max_age || packets >= self.max_packets
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseRole {
    Initiator,
    Responder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    WriteOne,
    ReadOne,
    WriteTwo,
    ReadTwo,
    WriteThree,
    ReadThree,
    Done,
}

/// One Noise transport datagram plus the explicit nonce that authenticated it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedDatagram {
    pub nonce: u64,
    pub ciphertext: Vec<u8>,
}

/// Bounded sliding replay window.
///
/// `highest` is the largest authenticated nonce seen. Bit 0 of the bitmap
/// represents `highest`, bit k represents `highest - k`. `check` is pure;
/// `commit` may only be called after AEAD authentication succeeds. The owner
/// (`NoiseSession`) exposes check and commit only inside one `&mut self`
/// decrypt call with no await between them, so two receivers cannot both
/// commit the same nonce.
#[derive(Debug, Clone)]
struct ReplayWindow {
    highest: u64,
    bitmap: [u64; REPLAY_WORDS],
    initialized: bool,
    /// Number of nonce values skipped by authenticated datagrams. Under UDP
    /// loss this rises while decryption continues; it is diagnostic evidence
    /// that a gap was tolerated rather than treated as key failure.
    gap_packets: u64,
}

impl ReplayWindow {
    const fn new() -> Self {
        Self {
            highest: 0,
            bitmap: [0; REPLAY_WORDS],
            initialized: false,
            gap_packets: 0,
        }
    }

    fn check(&self, nonce: u64) -> bool {
        if nonce == u64::MAX {
            // Reserved by the Noise state machine and never a valid transport
            // nonce in this implementation.
            return false;
        }
        if !self.initialized || nonce > self.highest {
            return true;
        }
        let delta = self.highest - nonce;
        if delta >= REPLAY_WINDOW {
            return false;
        }
        let word = (delta / 64) as usize;
        let bit = (delta % 64) as u32;
        self.bitmap[word] & (1u64 << bit) == 0
    }

    fn commit(&mut self, nonce: u64) {
        if !self.initialized {
            self.initialized = true;
            self.highest = nonce;
            self.bitmap = [0; REPLAY_WORDS];
            self.bitmap[0] = 1;
            return;
        }
        if nonce > self.highest {
            let delta = nonce - self.highest;
            self.gap_packets = self.gap_packets.saturating_add(delta.saturating_sub(1));
            if delta >= REPLAY_WINDOW {
                self.bitmap = [0; REPLAY_WORDS];
            } else {
                self.shift_left(delta);
            }
            self.highest = nonce;
            self.bitmap[0] |= 1;
            return;
        }
        let delta = self.highest - nonce;
        let word = (delta / 64) as usize;
        let bit = (delta % 64) as u32;
        self.bitmap[word] |= 1u64 << bit;
    }

    /// Shift every seen bit toward older positions before `highest` moves up.
    /// `delta` is strictly less than `REPLAY_WINDOW` here, so `word < 64`.
    fn shift_left(&mut self, delta: u64) {
        let words = (delta / 64) as usize;
        let bits = (delta % 64) as u32;
        if words > 0 {
            for index in (0..REPLAY_WORDS).rev() {
                self.bitmap[index] = if index >= words {
                    self.bitmap[index - words]
                } else {
                    0
                };
            }
        }
        if bits > 0 {
            for index in (0..REPLAY_WORDS).rev() {
                let carry = if index > 0 {
                    self.bitmap[index - 1] >> (64 - bits)
                } else {
                    0
                };
                self.bitmap[index] = (self.bitmap[index] << bits) | carry;
            }
        }
    }
}

pub struct NoiseSession {
    context: NoiseContext,
    role: NoiseRole,
    handshake: Option<HandshakeState>,
    transport: Option<StatelessTransportState>,
    step: Step,
    expected_remote_static: [u8; 32],
    remote_static: Option<[u8; 32]>,
    created_at: Instant,
    packets_sent: u64,
    packets_received: u64,
    /// Next outbound Noise nonce. Allocated before encryption and never
    /// rolled back, so a failed or cancelled send leaves a gap instead of
    /// reusing a nonce. Reaching u64::MAX fails the send: the session must
    /// rekey before the counter can wrap.
    send_nonce: u64,
    replay: ReplayWindow,
    replay_rejections: u64,
    authentication_failures: u64,
}

impl std::fmt::Debug for NoiseSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NoiseSession")
            .field("session_id", &self.context.session_id)
            .field("role", &self.role)
            .field("step", &self.step)
            .finish_non_exhaustive()
    }
}

impl NoiseSession {
    pub fn new(
        identity: &DeviceIdentity,
        role: NoiseRole,
        remote: &DeviceRecord,
        context: NoiseContext,
    ) -> Result<Self, MeshError> {
        remote.verify()?;
        let expected_remote_device = match role {
            NoiseRole::Initiator => context.responder,
            NoiseRole::Responder => context.initiator,
        };
        if remote.device_id != expected_remote_device {
            return Err(MeshError::with_context(
                ErrorCode::UntrustedDevice,
                "remote device record does not match the expected peer",
            ));
        }
        let expected_remote_static = remote.noise_public_bytes()?;
        let params: NoiseParams = NOISE_PATTERN.parse().map_err(|_| {
            MeshError::with_context(ErrorCode::InternalError, "invalid Noise parameter string")
        })?;
        let prologue = context.prologue()?;
        let noise_secret = identity.noise_secret_bytes();
        let builder = Builder::new(params)
            .local_private_key(&noise_secret)
            .map_err(noise_error)?
            .prologue(&prologue)
            .map_err(noise_error)?;
        let (handshake, step) = match role {
            NoiseRole::Initiator => (
                builder.build_initiator().map_err(noise_error)?,
                Step::WriteOne,
            ),
            NoiseRole::Responder => (
                builder.build_responder().map_err(noise_error)?,
                Step::ReadOne,
            ),
        };
        Ok(Self {
            context,
            role,
            handshake: Some(handshake),
            transport: None,
            step,
            expected_remote_static,
            remote_static: None,
            created_at: Instant::now(),
            packets_sent: 0,
            packets_received: 0,
            send_nonce: 0,
            replay: ReplayWindow::new(),
            replay_rejections: 0,
            authentication_failures: 0,
        })
    }

    pub fn session_id(&self) -> SessionId {
        self.context.session_id
    }

    pub fn context(&self) -> &NoiseContext {
        &self.context
    }

    pub fn epoch(&self) -> u32 {
        self.context.epoch
    }

    pub fn packets_total(&self) -> u64 {
        self.packets_sent + self.packets_received
    }

    pub fn packets_sent(&self) -> u64 {
        self.packets_sent
    }

    pub fn packets_received(&self) -> u64 {
        self.packets_received
    }

    pub fn role(&self) -> NoiseRole {
        self.role
    }

    pub fn is_complete(&self) -> bool {
        self.transport.is_some()
    }

    pub fn remote_static(&self) -> Option<[u8; 32]> {
        self.remote_static
    }

    /// Writes the next handshake message. The returned payload starts with the
    /// handshake step byte (1, 2 or 3) followed by the Noise message.
    pub fn write_handshake(&mut self) -> Result<Vec<u8>, MeshError> {
        let step = self.step;
        let (step_byte, handshake) = match (&mut self.handshake, step) {
            (Some(handshake), Step::WriteOne) => (1u8, handshake),
            (Some(handshake), Step::WriteTwo) => (2u8, handshake),
            (Some(handshake), Step::WriteThree) => (3u8, handshake),
            _ => {
                return Err(MeshError::with_context(
                    ErrorCode::HandshakeFailed,
                    "noise handshake is not writable in its current step",
                ));
            }
        };
        let mut message = vec![0u8; MAX_HANDSHAKE_PAYLOAD];
        let written = handshake
            .write_message(&[], &mut message)
            .map_err(noise_error)?;
        if written + 1 > MAX_HANDSHAKE_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        let mut out = Vec::with_capacity(written + 1);
        out.push(step_byte);
        out.extend_from_slice(&message[..written]);
        if step == Step::WriteThree {
            self.finish_handshake()?;
        } else {
            self.step = match step {
                Step::WriteOne => Step::ReadTwo,
                Step::WriteTwo => Step::ReadThree,
                Step::WriteThree => Step::Done,
                _ => step,
            };
        }
        Ok(out)
    }

    /// Reads a handshake message and returns an optional response to send.
    pub fn read_handshake(&mut self, message: &[u8]) -> Result<Option<Vec<u8>>, MeshError> {
        if message.is_empty() || message.len() > MAX_HANDSHAKE_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        let step_byte = message[0];
        let expected = match self.step {
            Step::ReadOne => 1,
            Step::ReadTwo => 2,
            Step::ReadThree => 3,
            _ => {
                return Err(MeshError::with_context(
                    ErrorCode::HandshakeFailed,
                    "noise handshake is not readable in its current step",
                ));
            }
        };
        if step_byte != expected {
            return Err(MeshError::with_context(
                ErrorCode::HandshakeFailed,
                format!("unexpected noise handshake step {step_byte}, expected {expected}"),
            ));
        }
        let handshake = self.handshake.as_mut().ok_or_else(|| {
            MeshError::with_context(ErrorCode::HandshakeFailed, "noise handshake is missing")
        })?;
        let mut payload = vec![0u8; MAX_HANDSHAKE_PAYLOAD];
        handshake
            .read_message(&message[1..], &mut payload)
            .map_err(noise_error)?;
        match self.step {
            Step::ReadOne => {
                self.step = Step::WriteTwo;
                Ok(Some(self.write_handshake()?))
            }
            Step::ReadTwo => {
                self.step = Step::WriteThree;
                Ok(Some(self.write_handshake()?))
            }
            Step::ReadThree => {
                self.finish_handshake()?;
                Ok(None)
            }
            _ => Err(MeshError::new(ErrorCode::HandshakeFailed)),
        }
    }

    fn finish_handshake(&mut self) -> Result<(), MeshError> {
        let handshake = self.handshake.take().ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::HandshakeFailed,
                "noise handshake already consumed",
            )
        })?;
        let remote_static = handshake.get_remote_static().map(|bytes| {
            let mut out = [0u8; 32];
            out.copy_from_slice(bytes);
            out
        });
        let transport = handshake
            .into_stateless_transport_mode()
            .map_err(noise_error)?;
        let remote_static = remote_static.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::HandshakeFailed,
                "noise remote static key missing",
            )
        })?;
        if remote_static != self.expected_remote_static {
            return Err(MeshError::with_context(
                ErrorCode::HandshakeFailed,
                "noise remote static key does not match the pinned device certificate",
            ));
        }
        self.remote_static = Some(remote_static);
        self.transport = Some(transport);
        self.step = Step::Done;
        Ok(())
    }

    /// Encrypts one datagram with the next explicit Noise nonce.
    ///
    /// The nonce is allocated before encryption and never reused. If the
    /// transport rejects the write, the nonce is burned (a gap); UDP receivers
    /// tolerate gaps by design. A cancelled async send does not run this
    /// function, and the nonce has already been committed to `send_nonce`
    /// before any error path can return, so cancellation cannot cause reuse.
    pub fn encrypt(&mut self, message: &InnerMessage) -> Result<EncryptedDatagram, MeshError> {
        let plaintext = message.encode()?;
        let transport = self.transport.as_ref().ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::HandshakeFailed,
                "noise session is not established",
            )
        })?;
        let nonce = self.send_nonce;
        if nonce == u64::MAX {
            return Err(MeshError::with_context(
                ErrorCode::SessionExpired,
                "noise transport nonce space exhausted; a rekey is required",
            ));
        }
        // Allocate unconditionally before the AEAD call. A failure below leaves
        // a gap, never a reused nonce.
        self.send_nonce = nonce + 1;
        let mut ciphertext = vec![0u8; plaintext.len() + 16];
        let written = transport
            .write_message(nonce, &plaintext, &mut ciphertext)
            .map_err(noise_error)?;
        if written > MAX_FRAME_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        ciphertext.truncate(written);
        self.packets_sent += 1;
        Ok(EncryptedDatagram { nonce, ciphertext })
    }

    /// Authenticates and decrypts one datagram carrying its explicit nonce.
    ///
    /// The replay check happens before AEAD, but the nonce is committed only
    /// after authentication succeeds. A forged large nonce therefore cannot
    /// advance the window, and a failed authentication cannot pollute the
    /// receive state. Check and commit run without an await under the same
    /// `&mut self`, so a duplicate cannot be delivered twice.
    pub fn decrypt(&mut self, nonce: u64, ciphertext: &[u8]) -> Result<InnerMessage, MeshError> {
        if ciphertext.len() > MAX_FRAME_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        if !self.replay.check(nonce) {
            self.replay_rejections = self.replay_rejections.saturating_add(1);
            return Err(MeshError::with_context(
                ErrorCode::ReplayDetected,
                "noise datagram nonce is a duplicate or outside the replay window",
            ));
        }
        let mut plaintext = vec![0u8; ciphertext.len()];
        let read = {
            let transport = self.transport.as_ref().ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::HandshakeFailed,
                    "noise session is not established",
                )
            })?;
            transport.read_message(nonce, ciphertext, &mut plaintext)
        };
        let written = match read {
            Ok(written) => written,
            Err(error) => {
                self.authentication_failures = self.authentication_failures.saturating_add(1);
                return Err(noise_error(error));
            }
        };
        self.replay.commit(nonce);
        plaintext.truncate(written);
        self.packets_received += 1;
        InnerMessage::decode(&plaintext)
    }

    pub fn replay_rejections(&self) -> u64 {
        self.replay_rejections
    }

    pub fn authentication_failures(&self) -> u64 {
        self.authentication_failures
    }

    pub fn send_nonce(&self) -> u64 {
        self.send_nonce
    }

    /// Number of nonce values skipped by authenticated datagrams on this
    /// receive key. A growing value with zero authentication failures is the
    /// direct evidence that UDP loss was tolerated instead of amplified.
    pub fn nonce_gap_packets(&self) -> u64 {
        self.replay.gap_packets
    }

    pub fn needs_rekey(&self, max_age: Duration, max_packets: u64) -> bool {
        self.transport.is_some()
            && (self.created_at.elapsed() >= max_age
                || self.packets_sent + self.packets_received >= max_packets)
    }

    pub fn close(&mut self) {
        self.transport = None;
        self.handshake = None;
        self.step = Step::Done;
    }
}

fn noise_error(error: snow::Error) -> MeshError {
    MeshError::with_context(ErrorCode::HandshakeFailed, format!("noise: {error}"))
}

pub fn test_noise_session_pair() -> (NoiseSession, NoiseSession, DeviceRecord, DeviceRecord) {
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let record_a = a.record("A");
    let record_b = b.record("B");
    let context = NoiseContext {
        network_id: NetworkId::from_bytes([5; 16]),
        session_id: SessionId::random(),
        token: crate::wire::random_token_hex(),
        initiator: a.device_id(),
        responder: b.device_id(),
        epoch: 0,
    };
    let initiator =
        NoiseSession::new(&a, NoiseRole::Initiator, &record_b, context.clone()).unwrap();
    let responder = NoiseSession::new(&b, NoiseRole::Responder, &record_a, context).unwrap();
    (initiator, responder, record_a, record_b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete(initiator: &mut NoiseSession, responder: &mut NoiseSession) {
        let msg1 = initiator.write_handshake().unwrap();
        let msg2 = responder.read_handshake(&msg1).unwrap().unwrap();
        let msg3 = initiator.read_handshake(&msg2).unwrap().unwrap();
        responder.read_handshake(&msg3).unwrap();
    }

    #[test]
    fn xx_handshake_establishes_mutual_encrypted_session() {
        let (mut initiator, mut responder, record_a, record_b) = test_noise_session_pair();
        complete(&mut initiator, &mut responder);
        assert!(initiator.is_complete());
        assert!(responder.is_complete());
        assert_eq!(
            initiator.remote_static().unwrap(),
            record_b.noise_public_bytes().unwrap()
        );
        assert_eq!(
            responder.remote_static().unwrap(),
            record_a.noise_public_bytes().unwrap()
        );

        let message = InnerMessage::data(7, b"hello over noise".to_vec()).unwrap();
        let datagram = initiator.encrypt(&message).unwrap();
        assert_eq!(datagram.nonce, 0);
        assert!(!datagram
            .ciphertext
            .windows(16)
            .any(|window| window == b"hello over noise"));
        let decrypted = responder
            .decrypt(datagram.nonce, &datagram.ciphertext)
            .unwrap();
        assert_eq!(decrypted, message);

        let reply = InnerMessage::data(8, b"reply".to_vec()).unwrap();
        let reply_datagram = responder.encrypt(&reply).unwrap();
        assert_eq!(
            initiator
                .decrypt(reply_datagram.nonce, &reply_datagram.ciphertext)
                .unwrap(),
            reply
        );
    }

    #[test]
    fn the_prologue_binds_the_datagram_frame_version() {
        let (initiator, _, _, _) = test_noise_session_pair();
        let prologue = initiator.context.prologue().unwrap();
        assert!(prologue.starts_with(NOISE_PROLOGUE_DOMAIN));
        assert_eq!(*prologue.last().unwrap(), P1_FRAME_VERSION);
    }

    #[test]
    fn a_lost_datagram_does_not_break_later_legitimate_datagrams() {
        let (mut initiator, mut responder, _, _) = test_noise_session_pair();
        complete(&mut initiator, &mut responder);

        let messages: Vec<_> = (0..6)
            .map(|sequence| {
                let message = InnerMessage::data(sequence, vec![sequence as u8; 32]).unwrap();
                (message.clone(), initiator.encrypt(&message).unwrap())
            })
            .collect();

        // Datagram 1 is lost; 2 and 3 must decrypt anyway.
        assert_eq!(
            responder
                .decrypt(messages[0].1.nonce, &messages[0].1.ciphertext)
                .unwrap(),
            messages[0].0
        );
        assert_eq!(
            responder
                .decrypt(messages[2].1.nonce, &messages[2].1.ciphertext)
                .unwrap(),
            messages[2].0
        );
        assert_eq!(
            responder
                .decrypt(messages[3].1.nonce, &messages[3].1.ciphertext)
                .unwrap(),
            messages[3].0
        );
        // The late datagram is still inside the replay window and is
        // delivered once; a duplicate is rejected.
        assert_eq!(
            responder
                .decrypt(messages[1].1.nonce, &messages[1].1.ciphertext)
                .unwrap(),
            messages[1].0
        );
        assert_eq!(
            responder
                .decrypt(messages[1].1.nonce, &messages[1].1.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::ReplayDetected
        );
        assert_eq!(responder.authentication_failures(), 0);
        assert_eq!(responder.nonce_gap_packets(), 1);
    }

    #[test]
    fn full_reordering_within_the_window_is_accepted() {
        let (mut initiator, mut responder, _, _) = test_noise_session_pair();
        complete(&mut initiator, &mut responder);

        let mut datagrams = Vec::new();
        for sequence in 0..6 {
            let message = InnerMessage::data(sequence, vec![sequence as u8; 16]).unwrap();
            datagrams.push((message.clone(), initiator.encrypt(&message).unwrap()));
        }
        for (message, datagram) in datagrams.iter().rev() {
            assert_eq!(
                responder
                    .decrypt(datagram.nonce, &datagram.ciphertext)
                    .unwrap(),
                *message
            );
        }
    }

    #[test]
    fn tampered_ciphertext_nonce_and_replay_are_rejected() {
        let (mut initiator, mut responder, _, _) = test_noise_session_pair();
        complete(&mut initiator, &mut responder);
        let datagram = initiator
            .encrypt(&InnerMessage::data(1, b"secret".to_vec()).unwrap())
            .unwrap();

        let mut tampered_ciphertext = datagram.clone();
        tampered_ciphertext.ciphertext[0] ^= 0x40;
        assert_eq!(
            responder
                .decrypt(tampered_ciphertext.nonce, &tampered_ciphertext.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::HandshakeFailed
        );
        // A wrong nonce fails AEAD authentication and must not commit.
        assert_eq!(
            responder
                .decrypt(datagram.nonce + 1, &datagram.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::HandshakeFailed
        );
        assert_eq!(responder.replay_rejections(), 0);

        responder
            .decrypt(datagram.nonce, &datagram.ciphertext)
            .unwrap();
        assert_eq!(
            responder
                .decrypt(datagram.nonce, &datagram.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::ReplayDetected
        );
        assert_eq!(responder.replay_rejections(), 1);
        assert_eq!(responder.authentication_failures(), 2);
    }

    #[test]
    fn an_unauthenticated_large_nonce_does_not_advance_the_window() {
        let (mut initiator, mut responder, _, _) = test_noise_session_pair();
        complete(&mut initiator, &mut responder);
        let first = initiator
            .encrypt(&InnerMessage::data(0, vec![0; 8]).unwrap())
            .unwrap();
        let second = initiator
            .encrypt(&InnerMessage::data(1, vec![1; 8]).unwrap())
            .unwrap();

        // Forge a far-ahead nonce with a valid ciphertext. Authentication
        // fails, so the highest authenticated nonce must stay unset.
        assert!(responder.decrypt(1_000_000, &first.ciphertext).is_err());
        assert_eq!(
            responder
                .decrypt(first.nonce, &first.ciphertext)
                .unwrap()
                .sequence,
            0
        );
        assert_eq!(
            responder
                .decrypt(second.nonce, &second.ciphertext)
                .unwrap()
                .sequence,
            1
        );
    }

    #[test]
    fn replay_window_accepts_the_boundary_and_rejects_older_datagrams() {
        let (mut initiator, mut responder, _, _) = test_noise_session_pair();
        complete(&mut initiator, &mut responder);

        let message = InnerMessage::data(0, vec![0; 8]).unwrap();
        let first = initiator.encrypt(&message).unwrap();
        let second = initiator.encrypt(&message).unwrap();
        assert_eq!(first.nonce, 0);
        assert_eq!(second.nonce, 1);
        let mut newest = second.clone();
        for _ in 0..REPLAY_WINDOW - 1 {
            newest = initiator.encrypt(&message).unwrap();
        }
        assert_eq!(newest.nonce, REPLAY_WINDOW);
        responder.decrypt(newest.nonce, &newest.ciphertext).unwrap();

        // highest - 0 = REPLAY_WINDOW: outside the window.
        assert_eq!(
            responder
                .decrypt(first.nonce, &first.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::ReplayDetected
        );
        // highest - 1 is the oldest still-accepted datagram.
        assert_eq!(
            responder
                .decrypt(second.nonce, &second.ciphertext)
                .unwrap()
                .sequence,
            0
        );
        // Once accepted, the boundary datagram is also replay-protected.
        assert_eq!(
            responder
                .decrypt(second.nonce, &second.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::ReplayDetected
        );
    }

    #[test]
    fn nonce_allocation_never_wraps_and_exhaustion_fails_closed() {
        let (mut initiator, mut responder, _, _) = test_noise_session_pair();
        complete(&mut initiator, &mut responder);
        initiator.send_nonce = u64::MAX - 1;
        let message = InnerMessage::data(0, vec![0; 8]).unwrap();
        let last = initiator.encrypt(&message).unwrap();
        assert_eq!(last.nonce, u64::MAX - 1);
        responder.decrypt(last.nonce, &last.ciphertext).unwrap();

        assert_eq!(
            initiator.encrypt(&message).unwrap_err().code,
            ErrorCode::SessionExpired
        );
        // The counter did not wrap or reuse the reserved value.
        assert_eq!(initiator.send_nonce(), u64::MAX);
        assert_eq!(
            responder
                .decrypt(u64::MAX, &last.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::ReplayDetected
        );
    }

    #[test]
    fn each_epoch_owns_an_independent_nonce_and_replay_window() {
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let record_a = a.record("A");
        let record_b = b.record("B");
        let base = NoiseContext {
            network_id: NetworkId::from_bytes([8; 16]),
            session_id: SessionId::random(),
            token: crate::wire::random_token_hex(),
            initiator: a.device_id(),
            responder: b.device_id(),
            epoch: 0,
        };
        let mut epoch_zero_a =
            NoiseSession::new(&a, NoiseRole::Initiator, &record_b, base.clone()).unwrap();
        let mut epoch_zero_b =
            NoiseSession::new(&b, NoiseRole::Responder, &record_a, base.clone()).unwrap();
        complete(&mut epoch_zero_a, &mut epoch_zero_b);

        let epoch_one = NoiseContext { epoch: 1, ..base };
        let mut epoch_one_a =
            NoiseSession::new(&a, NoiseRole::Initiator, &record_b, epoch_one.clone()).unwrap();
        let mut epoch_one_b =
            NoiseSession::new(&b, NoiseRole::Responder, &record_a, epoch_one).unwrap();
        complete(&mut epoch_one_a, &mut epoch_one_b);

        let message = InnerMessage::data(0, vec![9; 8]).unwrap();
        let zero = epoch_zero_a.encrypt(&message).unwrap();
        let one = epoch_one_a.encrypt(&message).unwrap();
        // Both directions of both epochs start at nonce 0 but use independent
        // keys, so neither the frames nor the replay windows collide.
        assert_eq!(zero.nonce, 0);
        assert_eq!(one.nonce, 0);
        epoch_one_b.decrypt(one.nonce, &one.ciphertext).unwrap();
        epoch_zero_b.decrypt(zero.nonce, &zero.ciphertext).unwrap();
        assert_eq!(
            epoch_one_b
                .decrypt(one.nonce, &one.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::ReplayDetected
        );
        epoch_zero_b
            .decrypt(zero.nonce, &zero.ciphertext)
            .unwrap_err();
        // A ciphertext from epoch 0 cannot be moved into epoch 1.
        assert!(epoch_one_b.decrypt(1, &zero.ciphertext).is_err());
    }

    #[test]
    fn ten_thousand_valid_datagrams_are_delivered_in_order() {
        let (mut initiator, mut responder, _, _) = test_noise_session_pair();
        complete(&mut initiator, &mut responder);
        for sequence in 0..10_000u32 {
            let message = InnerMessage::data(sequence, vec![0; 16]).unwrap();
            let datagram = initiator.encrypt(&message).unwrap();
            assert_eq!(datagram.nonce, u64::from(sequence));
            let received = responder
                .decrypt(datagram.nonce, &datagram.ciphertext)
                .unwrap();
            assert_eq!(received.sequence, sequence);
        }
        assert_eq!(responder.replay_rejections(), 0);
        assert_eq!(responder.authentication_failures(), 0);
        assert_eq!(responder.nonce_gap_packets(), 0);
    }

    #[test]
    fn deterministic_loss_patterns_do_not_block_surviving_datagrams() {
        // 1%, 3%, 5% and 10% loss with a 64-datagram reordered delivery
        // window. Every surviving datagram is delivered exactly once, in a
        // different order than it was sent, and no failure cascades.
        for drop_every in [100usize, 33, 20, 10] {
            let (mut initiator, mut responder, _, _) = test_noise_session_pair();
            complete(&mut initiator, &mut responder);
            let total = 2_000usize;
            let mut survivors = Vec::new();
            for sequence in 0..total {
                let message = InnerMessage::data(sequence as u32, vec![0; 8]).unwrap();
                let datagram = initiator.encrypt(&message).unwrap();
                if sequence % drop_every != 0 {
                    survivors.push((sequence as u32, datagram));
                }
            }
            let expected = survivors.len();
            let mut delivered = 0usize;
            for chunk in survivors.chunks(64) {
                for (sequence, datagram) in chunk.iter().rev() {
                    let received = responder
                        .decrypt(datagram.nonce, &datagram.ciphertext)
                        .unwrap();
                    assert_eq!(received.sequence, *sequence);
                    delivered += 1;
                }
            }
            assert_eq!(delivered, expected, "drop_every={drop_every}");
            assert_eq!(responder.authentication_failures(), 0);
            assert_eq!(responder.replay_rejections(), 0);
        }
    }

    #[test]
    fn concurrent_duplicate_decrypt_delivers_exactly_once() {
        use std::sync::{Arc, Barrier, Mutex};
        let (mut initiator, mut responder, _, _) = test_noise_session_pair();
        complete(&mut initiator, &mut responder);
        let datagram = initiator
            .encrypt(&InnerMessage::data(1, vec![7; 32]).unwrap())
            .unwrap();
        let responder = Arc::new(Mutex::new(responder));
        let barrier = Arc::new(Barrier::new(2));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let responder = responder.clone();
            let barrier = barrier.clone();
            let datagram = datagram.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                let mut responder = responder.lock().unwrap();
                responder
                    .decrypt(datagram.nonce, &datagram.ciphertext)
                    .is_ok()
            }));
        }
        let successes = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|delivered| *delivered)
            .count();
        assert_eq!(successes, 1);
        assert_eq!(responder.lock().unwrap().replay_rejections(), 1);
    }

    #[test]
    fn cross_session_and_cross_peer_datagrams_are_rejected() {
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let c = DeviceIdentity::generate();
        let record_a = a.record("A");
        let record_b = b.record("B");
        let record_c = c.record("C");
        let network = NetworkId::from_bytes([9; 16]);
        let session_one = SessionId::random();
        let token_one = crate::wire::random_token_hex();
        let token_two = crate::wire::random_token_hex();
        let context_for = |responder: DeviceId, session_id: SessionId, token: &str| NoiseContext {
            network_id: network,
            session_id,
            token: token.to_owned(),
            initiator: a.device_id(),
            responder,
            epoch: 0,
        };

        let mut ab_a = NoiseSession::new(
            &a,
            NoiseRole::Initiator,
            &record_b,
            context_for(b.device_id(), session_one, &token_one),
        )
        .unwrap();
        let mut ab_b = NoiseSession::new(
            &b,
            NoiseRole::Responder,
            &record_a,
            context_for(b.device_id(), session_one, &token_one),
        )
        .unwrap();
        complete(&mut ab_a, &mut ab_b);

        // Same initiator, different peer: the datagram must not authenticate.
        let mut ac_a = NoiseSession::new(
            &a,
            NoiseRole::Initiator,
            &record_c,
            context_for(c.device_id(), session_one, &token_one),
        )
        .unwrap();
        let mut ac_c = NoiseSession::new(
            &c,
            NoiseRole::Responder,
            &record_a,
            context_for(c.device_id(), session_one, &token_one),
        )
        .unwrap();
        complete(&mut ac_a, &mut ac_c);

        let datagram = ab_a
            .encrypt(&InnerMessage::data(1, vec![1; 16]).unwrap())
            .unwrap();
        assert_eq!(
            ac_c.decrypt(datagram.nonce, &datagram.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::HandshakeFailed
        );
        assert_eq!(ac_c.replay_rejections(), 0);

        // Same peers, different session: the prologue binds the session and
        // the keys differ, so a frame from one session cannot enter another.
        let session_two = SessionId::random();
        let mut ab2_a = NoiseSession::new(
            &a,
            NoiseRole::Initiator,
            &record_b,
            context_for(b.device_id(), session_two, &token_two),
        )
        .unwrap();
        let mut ab2_b = NoiseSession::new(
            &b,
            NoiseRole::Responder,
            &record_a,
            context_for(b.device_id(), session_two, &token_two),
        )
        .unwrap();
        complete(&mut ab2_a, &mut ab2_b);
        assert_eq!(
            ab2_b
                .decrypt(datagram.nonce, &datagram.ciphertext)
                .unwrap_err()
                .code,
            ErrorCode::HandshakeFailed
        );
        // The original session still accepts its own datagram once.
        assert_eq!(
            ab_b.decrypt(datagram.nonce, &datagram.ciphertext)
                .unwrap()
                .sequence,
            1
        );
    }

    #[test]
    fn wrong_peer_key_or_token_fails_the_handshake() {
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let c = DeviceIdentity::generate();
        let record_a = a.record("A");
        let record_b = b.record("B");
        let record_c = c.record("C");
        let base = NoiseContext {
            network_id: NetworkId::from_bytes([6; 16]),
            session_id: SessionId::random(),
            token: crate::wire::random_token_hex(),
            initiator: a.device_id(),
            responder: b.device_id(),
            epoch: 0,
        };

        // The initiator expects C's static key while the actual responder is B.
        // The Noise handshake itself completes, but the pinned-key check fails.
        let mut initiator = NoiseSession::new(
            &a,
            NoiseRole::Initiator,
            &record_c,
            NoiseContext {
                responder: c.device_id(),
                ..base.clone()
            },
        )
        .unwrap();
        let mut responder =
            NoiseSession::new(&b, NoiseRole::Responder, &record_a, base.clone()).unwrap();
        let msg1 = initiator.write_handshake().unwrap();
        let msg2 = responder.read_handshake(&msg1).unwrap().unwrap();
        assert_eq!(
            initiator.read_handshake(&msg2).unwrap_err().code,
            ErrorCode::HandshakeFailed
        );

        // Different prologue tokens must fail the Noise handshake.
        let mut initiator =
            NoiseSession::new(&a, NoiseRole::Initiator, &record_b, base.clone()).unwrap();
        let mut responder = NoiseSession::new(
            &b,
            NoiseRole::Responder,
            &record_a,
            NoiseContext {
                token: crate::wire::random_token_hex(),
                ..base
            },
        )
        .unwrap();
        let msg1 = initiator.write_handshake().unwrap();
        match responder.read_handshake(&msg1) {
            Err(_) => {}
            Ok(Some(msg2)) => {
                // The prologue is bound into the symmetric state; the MAC in
                // msg2/msg3 fails even though msg1 carries only ephemeral data.
                assert!(initiator.read_handshake(&msg2).is_err());
            }
            Ok(None) => panic!("unexpected handshake completion"),
        }
    }

    #[test]
    fn handshake_step_and_size_are_enforced() {
        let (mut initiator, mut responder, _, _) = test_noise_session_pair();
        assert!(responder.write_handshake().is_err());
        let msg1 = initiator.write_handshake().unwrap();
        let mut bad_step = msg1.clone();
        bad_step[0] = 2;
        assert!(responder.read_handshake(&bad_step).is_err());
        assert!(responder.read_handshake(&[]).is_err());
        let oversized = vec![u8::MAX; MAX_HANDSHAKE_PAYLOAD + 1];
        assert!(responder.read_handshake(&oversized).is_err());
    }
}
