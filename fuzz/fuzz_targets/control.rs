#![no_main]
use libfuzzer_sys::fuzz_target;
use meshvia_connect::candidates::Candidate;
use meshvia_connect::control::{InviteCode, MembersResponse, NetworkEventsRequest};
use meshvia_connect::wire::{SignedByController, SignedRequest};

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = InviteCode::decode(text);
    }
    let _ = serde_json::from_slice::<Candidate>(data);
    let _ = serde_json::from_slice::<MembersResponse>(data);
    let _ = serde_json::from_slice::<NetworkEventsRequest>(data);
    let _ = serde_json::from_slice::<SignedRequest<serde_json::Value>>(data);
    let _ = serde_json::from_slice::<SignedByController<serde_json::Value>>(data);
});
