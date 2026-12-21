use super::*;
use meshvia_connect::voice::*;
use std::time::{Duration, Instant};

const MAX_ROOMS: usize = 128;
const MAX_PARTICIPANTS: usize = 3;
const MAX_SIGNALS: usize = 8;
const MAX_SDP: usize = 12 * 1024;

#[derive(Debug, Default)]
pub(super) struct VoiceRooms(BTreeMap<String, Room>);

#[derive(Debug)]
struct Room {
    network: NetworkId,
    participants: BTreeMap<String, Participant>,
}

#[derive(Debug)]
struct Participant {
    view: VoiceParticipant,
    deadline: Instant,
    sent: u64,
    received: u64,
    signals: VecDeque<VoiceSignal>,
}

fn voice_error(code: ErrorCode, context: &str) -> ApiError {
    ApiError::from_mesh(MeshError::with_context(code, context))
}

pub(super) fn stun_from_env() -> Result<Option<String>, MeshError> {
    match std::env::var("MESHVIA_VOICE_STUN") {
        Ok(url)
            if url.len() <= 255
                && url.strip_prefix("stun:").is_some_and(|address| {
                    !address.is_empty()
                        && address
                            .bytes()
                            .all(|ch| ch.is_ascii_alphanumeric() || b".:-[]".contains(&ch))
                }) =>
        {
            Ok(Some(url))
        }
        Err(std::env::VarError::NotPresent) => Ok(None),
        _ => Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "MESHVIA_VOICE_STUN must be a stun:host[:port] URL",
        )),
    }
}

pub(super) async fn exchange(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<VoiceRequest>>,
) -> Result<Json<SignedByController<VoiceResponse>>, ApiError> {
    let store = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (network, member) = verified_member(
        &controller,
        &store,
        &request,
        request.body.network_id,
        false,
    )?;
    let mut rooms = controller
        .voice_rooms
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut result = rooms.apply(
        &network,
        &member.device,
        request.body.operation,
        Instant::now(),
    )?;
    if let VoiceResponse::Active { stun_url, .. } = &mut result {
        stun_url.clone_from(&controller.voice_stun);
    }
    Ok(Json(controller.signed(
        VOICE_RESPONSE,
        VOICE_LEASE_MS,
        result,
    )?))
}

impl VoiceRooms {
    fn apply(
        &mut self,
        network: &StoredNetwork,
        device: &DeviceRecord,
        operation: VoiceOperation,
        now: Instant,
    ) -> Result<VoiceResponse, ApiError> {
        let device_id = device.device_id;
        self.0.retain(|_, room| {
            room.participants.retain(|_, peer| {
                let id = peer.view.device_id.to_hex();
                peer.deadline > now
                    && (room.network != network.network_id
                        || (network.members.contains_key(&id) && !network.revoked.contains(&id)))
            });
            !room.participants.is_empty()
        });
        let (room_id, participant_id) = match operation {
            VoiceOperation::Create => {
                if self.0.len() >= MAX_ROOMS {
                    return Err(voice_error(ErrorCode::Backpressure, "too many voice rooms"));
                }
                let room_id = random_token_hex();
                let mut room = Room {
                    network: network.network_id,
                    participants: BTreeMap::new(),
                };
                let participant_id = room.join(device, now)?;
                self.0.insert(room_id.clone(), room);
                (room_id, participant_id)
            }
            VoiceOperation::Join { room_id } => {
                let participant_id = self.room(&room_id, network)?.join(device, now)?;
                (room_id, participant_id)
            }
            VoiceOperation::Exchange {
                room_id,
                participant_id,
                ack,
                outgoing,
            } => {
                let room = self.room(&room_id, network)?;
                room.exchange(&participant_id, device_id, ack, outgoing, now)?;
                (room_id, participant_id)
            }
            VoiceOperation::Leave {
                room_id,
                participant_id,
            } => {
                let room = self.room(&room_id, network)?;
                room.participant(&participant_id, device_id)?;
                room.participants.remove(&participant_id);
                if room.participants.is_empty() {
                    self.0.remove(&room_id);
                }
                return Ok(VoiceResponse::Left);
            }
        };
        let room = self.room(&room_id, network)?;
        let peer = room.participant(&participant_id, device_id)?;
        Ok(VoiceResponse::Active {
            room_id,
            participant_id,
            lease_ms: VOICE_LEASE_MS,
            participants: room
                .participants
                .values()
                .map(|peer| peer.view.clone())
                .collect(),
            signal: peer.signals.front().cloned(),
            stun_url: None,
        })
    }

    fn room(&mut self, id: &str, network: &StoredNetwork) -> Result<&mut Room, ApiError> {
        self.0
            .get_mut(id)
            .filter(|room| room.network == network.network_id)
            .ok_or_else(|| voice_error(ErrorCode::SessionExpired, "voice room unavailable"))
    }
}

fn is_audio_description(sdp: &str) -> bool {
    let mut lines = sdp.lines();
    if lines.next() != Some("v=0") {
        return false;
    }
    let mut media = lines.filter_map(|line| line.strip_prefix("m="));
    media.next().is_some_and(|line| line.starts_with("audio ")) && media.next().is_none()
}

impl Room {
    fn participant(&self, id: &str, device: DeviceId) -> Result<&Participant, ApiError> {
        self.participants
            .get(id)
            .filter(|peer| peer.view.device_id == device)
            .ok_or_else(|| voice_error(ErrorCode::SessionExpired, "voice participant unavailable"))
    }

    fn join(&mut self, device: &DeviceRecord, now: Instant) -> Result<String, ApiError> {
        self.participants
            .retain(|_, peer| peer.view.device_id != device.device_id);
        if self.participants.len() >= MAX_PARTICIPANTS {
            return Err(voice_error(ErrorCode::LifecycleBusy, "voice room is full"));
        }
        let id = random_token_hex();
        self.participants.insert(
            id.clone(),
            Participant {
                view: VoiceParticipant {
                    id: id.clone(),
                    device_id: device.device_id,
                    display_name: device.display_name.clone(),
                },
                deadline: now + Duration::from_millis(VOICE_LEASE_MS),
                sent: 0,
                received: 0,
                signals: VecDeque::new(),
            },
        );
        Ok(id)
    }

    fn exchange(
        &mut self,
        id: &str,
        device: DeviceId,
        ack: u64,
        outgoing: Option<VoiceOutgoing>,
        now: Instant,
    ) -> Result<(), ApiError> {
        let from = self.participant(id, device)?;
        let sent = from.sent;
        if ack > from.received {
            return Err(voice_error(
                ErrorCode::InvalidConfiguration,
                "invalid voice acknowledgement",
            ));
        }
        if let Some(outgoing) = outgoing.filter(|op| op.sequence > sent) {
            if outgoing.sequence != sent + 1
                || outgoing.destination == id
                || outgoing.sdp.len() > MAX_SDP
                || !is_audio_description(&outgoing.sdp)
            {
                return Err(voice_error(
                    ErrorCode::InvalidConfiguration,
                    "invalid voice description",
                ));
            }
            // A peer may leave after an offer was queued locally. Consume the
            // sender sequence so subsequent offers are still deliverable.
            if let Some(target) = self.participants.get_mut(&outgoing.destination) {
                if target.signals.len() >= MAX_SIGNALS {
                    return Err(voice_error(ErrorCode::Backpressure, "voice mailbox full"));
                }
                target.received += 1;
                target.signals.push_back(VoiceSignal {
                    sequence: target.received,
                    source: id.to_owned(),
                    kind: outgoing.kind,
                    sdp: outgoing.sdp,
                });
            }
            self.participants
                .get_mut(id)
                .expect("checked participant")
                .sent = outgoing.sequence;
        }
        let from = self.participants.get_mut(id).expect("checked participant");
        from.deadline = now + Duration::from_millis(VOICE_LEASE_MS);
        from.signals.retain(|signal| signal.sequence > ack);
        Ok(())
    }
}
