// Use the desktop's interactive portal. No screen recording or X11 polling.
use super::ScreenshotSettings;
extern "C" {
    fn mux_shot_portal();
    fn mux_shot_cancel_portal();
}
pub fn start(_: &ScreenshotSettings) -> Result<(), String> {
    unsafe {
        mux_shot_portal();
    }
    Ok(())
}
pub fn stop() {
    unsafe {
        mux_shot_cancel_portal();
    }
}
pub fn authorized() -> Option<bool> {
    None
}
pub fn permission() {}
pub fn folder() -> Result<Option<String>, String> {
    Err("The desktop portal manages the screenshot location".into())
}
