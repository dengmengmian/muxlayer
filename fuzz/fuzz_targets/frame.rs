#![no_main]
use libfuzzer_sys::fuzz_target;
use meshvia_connect::wire::{Frame, InnerMessage, PathCheck, PathCheckAck, RekeyMessage};

fuzz_target!(|data: &[u8]| {
    let _ = Frame::decode(data);
    let _ = InnerMessage::decode(data);
    let _ = RekeyMessage::decode(data);
    let _ = serde_json::from_slice::<PathCheck>(data);
    let _ = serde_json::from_slice::<PathCheckAck>(data);
});
