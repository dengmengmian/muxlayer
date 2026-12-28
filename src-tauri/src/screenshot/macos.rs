use super::ScreenshotSettings;
use std::ffi::{c_char, CStr, CString};
extern "C" {
    fn mux_shot_start(json: *const c_char);
    fn mux_shot_stop();
    fn mux_shot_authorized() -> bool;
    fn mux_shot_permission();
    fn mux_shot_folder() -> *const c_char;
}

pub fn start(s: &ScreenshotSettings) -> Result<(), String> {
    let bytes = serde_json::to_vec(s).map_err(|e| e.to_string())?;
    let json = CString::new(bytes).map_err(|e| e.to_string())?;
    // The native entry point copies options before starting the asynchronous capture.
    unsafe { mux_shot_start(json.as_ptr()) };
    Ok(())
}

pub fn stop() {
    unsafe { mux_shot_stop() }
}
pub fn authorized() -> Option<bool> {
    Some(unsafe { mux_shot_authorized() })
}
pub fn permission() {
    unsafe { mux_shot_permission() }
}
pub fn folder() -> Result<Option<String>, String> {
    // The panel returns an autoreleased NSString. Copy its bytes before leaving the UI event.
    let ptr = unsafe { mux_shot_folder() };
    if ptr.is_null() {
        return Ok(None);
    }
    Ok(Some(
        unsafe { CStr::from_ptr(ptr) }
            .to_str()
            .map_err(|e| e.to_string())?
            .to_owned(),
    ))
}
