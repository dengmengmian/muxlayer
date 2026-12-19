use std::sync::Mutex;

use super::platform::PasteTarget;

static ARMED: Mutex<Option<PasteTarget>> = Mutex::new(None);
static LAST_WRITE_IDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 面板即将显示前调用，记录唤起前的外部前台应用。
pub fn arm_paste_target() {
    let target = super::platform::capture_paste_target();
    if let Ok(mut slot) = ARMED.lock() {
        *slot = target;
    }
}

pub fn armed_target() -> Option<PasteTarget> {
    ARMED.lock().ok().and_then(|g| g.clone())
}

#[allow(dead_code)]
pub fn clear_armed_target() {
    if let Ok(mut slot) = ARMED.lock() {
        *slot = None;
    }
}

/// 同一 writeId 在短时间重复提交时去重。
pub fn claim_write_id(write_id: &str) -> bool {
    let Ok(mut ids) = LAST_WRITE_IDS.lock() else {
        return true;
    };
    if ids.iter().any(|id| id == write_id) {
        return false;
    }
    ids.push(write_id.to_string());
    if ids.len() > 64 {
        let drop = ids.len() - 64;
        ids.drain(0..drop);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_id_dedupes() {
        assert!(claim_write_id("a"));
        assert!(!claim_write_id("a"));
        assert!(claim_write_id("b"));
    }
}
