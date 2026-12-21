#![no_main]
use libfuzzer_sys::fuzz_target;
use meshvia_connect::relay::{RelayData, RelayRegistration};

fuzz_target!(|data: &[u8]| {
    let _ = RelayRegistration::decode(data);
    let _ = RelayData::decode(data);
});
