//! Filesystem change watchers.
//!
//! - macOS: FSEvents (`FSEventStreamCreate` with file events, persistent
//!   event IDs and drop/root-change flags). Events are hints only; dropped or
//!   wrapped history sets `lost_continuity` so the caller performs a full
//!   calibration rebuild instead of trusting partial hints.
//! - Windows: USN Journal via `FSCTL_QUERY_USN_JOURNAL` /
//!   `FSCTL_READ_USN_JOURNAL` with journal-id and lowest-valid-USN checks;
//!   standard-user fallback is represented by `ReadDirectoryChangesW`
//!   (`Error: enumerate directory` semantics are surfaced, never swallowed).
//!
//! Events are coalesced by the caller/`EventQueue` with debounce, bounded
//! capacity and parent folding.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchEventKind {
    Created,
    Removed,
    Modified,
    Renamed,
    RootChanged,
    Other,
}

/// The kind of filesystem object an event refers to. Kept separate from
/// refresh scope: a directory event does not automatically mean "re-walk the
/// whole subtree" (R9-086..R9-089).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
    #[default]
    Unknown,
}

/// What part of the index must be reconciled for an event. The queue folds
/// entry events into a direct-children refresh of the parent directory; only
/// explicit subtree/scope requests escalate to recursive work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum RefreshIntent {
    /// Reconcile the entry itself in its parent listing.
    RefreshEntry,
    /// Re-enumerate a directory's direct children only (new child
    /// directories are still walked recursively by the index writer).
    #[default]
    RefreshDirectChildren,
    /// Re-walk the directory and every indexed descendant.
    RefreshSubtree,
    /// Continuity cannot be proven for this scope: full recalibration.
    ReconcileScope,
}

impl RefreshIntent {
    pub fn merge(self, other: Self) -> Self {
        use RefreshIntent::*;
        match (self, other) {
            (ReconcileScope, _) | (_, ReconcileScope) => ReconcileScope,
            (RefreshSubtree, _) | (_, RefreshSubtree) => RefreshSubtree,
            (RefreshDirectChildren, _) | (_, RefreshDirectChildren) => RefreshDirectChildren,
            _ => RefreshEntry,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchEvent {
    /// Target path of the hint. For queued batches this is the directory to
    /// reconcile; platform events carry the changed entry path.
    pub path: PathBuf,
    /// Original changed path before folding (diagnostics only).
    #[serde(default)]
    pub original_path: Option<PathBuf>,
    pub kind: WatchEventKind,
    pub entry_kind: EntryKind,
    pub refresh_intent: RefreshIntent,
    /// Platform cursor (FSEvents event id / USN) at or after this event.
    pub cursor: i64,
}

impl WatchEvent {
    pub fn platform(
        path: PathBuf,
        kind: WatchEventKind,
        entry_kind: EntryKind,
        cursor: i64,
    ) -> Self {
        Self {
            path,
            original_path: None,
            kind,
            entry_kind,
            refresh_intent: RefreshIntent::RefreshEntry,
            cursor,
        }
    }

    pub fn is_dir(&self) -> bool {
        self.entry_kind == EntryKind::Directory
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventBatch {
    pub events: Vec<WatchEvent>,
    pub cursor: i64,
    /// True when event continuity cannot be proven (MustScanSubDirs,
    /// UserDropped, KernelDropped, EventIdsWrapped, RootChanged, USN journal
    /// wrap/id mismatch, ReadDirectoryChangesW overflow).
    pub lost_continuity: bool,
    pub reason: Option<String>,
    /// Queue accounting for the drained window (observed, never estimated).
    #[serde(default)]
    pub events_received: u64,
    #[serde(default)]
    pub events_merged: u64,
    #[serde(default)]
    pub events_coalesced: u64,
}

impl EventBatch {
    pub fn mark_lost(&mut self, reason: &str) {
        self.lost_continuity = true;
        if self.reason.is_none() {
            self.reason = Some(reason.to_string());
        }
    }
}

#[derive(Debug, Clone)]
struct PendingDirty {
    intent: RefreshIntent,
    kind: WatchEventKind,
    original_path: PathBuf,
    cursor: i64,
}

/// Bounded, debounced event queue with explicit refresh-intent folding.
///
/// - Entry events (files/symlinks/directories) fold to a direct-children
///   refresh of their parent directory.
/// - A direct refresh of a parent never swallows a descendant's subtree
///   request.
/// - A subtree request covers descendants, but not siblings.
/// - Capacity overflow or a scope reconciliation marks lost continuity so the
///   caller recalibrates instead of silently dropping changes.
pub struct EventQueue {
    capacity: usize,
    debounce: Duration,
    max_wait: Duration,
    first_at: Option<Instant>,
    last_event_at: Option<Instant>,
    dirty: std::collections::BTreeMap<PathBuf, PendingDirty>,
    fold_to_dirs: bool,
    lost_reason: Option<String>,
    cursor: i64,
    events_seen: u64,
    events_merged: u64,
    events_coalesced: u64,
}

impl EventQueue {
    pub fn new(capacity: usize, debounce: Duration, max_wait: Duration, fold_to_dirs: bool) -> Self {
        Self {
            capacity: capacity.max(1),
            debounce,
            max_wait: max_wait.max(debounce),
            first_at: None,
            last_event_at: None,
            dirty: std::collections::BTreeMap::new(),
            fold_to_dirs,
            lost_reason: None,
            cursor: 0,
            events_seen: 0,
            events_merged: 0,
            events_coalesced: 0,
        }
    }

    fn parent_dir(path: &std::path::Path) -> PathBuf {
        path.parent()
            .map(|p| {
                if p.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    p.to_path_buf()
                }
            })
            .unwrap_or_else(|| path.to_path_buf())
    }

    fn target_for(&self, event: &WatchEvent) -> Vec<(PathBuf, RefreshIntent)> {
        match event.refresh_intent {
            RefreshIntent::ReconcileScope => {
                vec![(event.path.clone(), RefreshIntent::ReconcileScope)]
            }
            RefreshIntent::RefreshSubtree => {
                vec![(event.path.clone(), RefreshIntent::RefreshSubtree)]
            }
            RefreshIntent::RefreshDirectChildren => {
                vec![(event.path.clone(), RefreshIntent::RefreshDirectChildren)]
            }
            RefreshIntent::RefreshEntry if !self.fold_to_dirs => {
                vec![(event.path.clone(), RefreshIntent::RefreshDirectChildren)]
            }
            RefreshIntent::RefreshEntry => {
                let parent = Self::parent_dir(&event.path);
                let mut targets = Vec::with_capacity(2);
                // A directory whose own metadata changed may also have gained
                // or lost children; reconcile its direct children in addition
                // to updating its entry in the parent. Never walk its subtree.
                if event.entry_kind == EntryKind::Directory
                    && matches!(event.kind, WatchEventKind::Modified | WatchEventKind::Other)
                {
                    targets.push((event.path.clone(), RefreshIntent::RefreshDirectChildren));
                }
                // Creation/removal/rename of an entry (and any file change) is
                // reconciled by re-enumerating the parent's direct children.
                targets.push((parent, RefreshIntent::RefreshDirectChildren));
                targets
            }
        }
    }

    pub fn push(&mut self, event: &WatchEvent) {
        let now = Instant::now();
        if self.first_at.is_none() {
            self.first_at = Some(now);
        }
        self.last_event_at = Some(now);
        self.events_seen += 1;
        self.cursor = self.cursor.max(event.cursor);

        let targets = self.target_for(event);
        if targets
            .iter()
            .any(|(_, intent)| *intent == RefreshIntent::ReconcileScope)
        {
            // Scope-level reconciliation is a full-rebuild request; keep the
            // hint so the caller sees lost continuity even with no path list.
            if self.lost_reason.is_none() {
                self.lost_reason = Some("scope_reconcile_requested".to_string());
            }
            self.events_coalesced += 1;
            return;
        }
        if self.lost_reason.is_some() {
            // Once continuity is lost, accumulating more hints is pointless;
            // count them but let the caller recalibrate.
            self.events_coalesced += 1;
            return;
        }
        let original_path = event
            .original_path
            .clone()
            .unwrap_or_else(|| event.path.clone());
        for (path, intent) in targets {
            // Covered by an already-pending ancestor subtree refresh.
            if self.dirty.iter().any(|(existing, p)| {
                p.intent == RefreshIntent::RefreshSubtree && path.starts_with(existing)
            }) {
                self.events_coalesced += 1;
                continue;
            }
            // A new subtree refresh subsumes pending descendants. A direct
            // refresh only merges the same directory.
            if intent == RefreshIntent::RefreshSubtree {
                self.dirty
                    .retain(|existing, _| existing == &path || !existing.starts_with(&path));
            }
            if let Some(existing) = self.dirty.get_mut(&path) {
                existing.intent = existing.intent.merge(intent);
                // Preserve the most recent action and cursor for diagnostics.
                existing.kind = event.kind;
                existing.original_path = original_path.clone();
                existing.cursor = existing.cursor.max(event.cursor);
                self.events_merged += 1;
                continue;
            }
            if self.dirty.len() >= self.capacity {
                // Over capacity: mark loss so the caller recalibrates instead
                // of silently discarding a change.
                self.lost_reason = Some("event_queue_overflow".to_string());
                self.events_coalesced += 1;
                continue;
            }
            self.dirty.insert(
                path,
                PendingDirty {
                    intent,
                    kind: event.kind,
                    original_path: original_path.clone(),
                    cursor: event.cursor,
                },
            );
        }
    }

    pub fn mark_lost(&mut self) {
        if self.lost_reason.is_none() {
            self.lost_reason = Some("event_continuity_lost".to_string());
        }
        // Ensure the queue becomes eligible for `ready()` / `take()` even
        // when the loss signal carried no path events.
        let now = Instant::now();
        if self.first_at.is_none() {
            self.first_at = Some(now);
        }
        self.last_event_at = Some(now);
    }

    pub fn pending(&self) -> usize {
        self.dirty.len()
    }

    pub fn events_seen(&self) -> u64 {
        self.events_seen
    }

    pub fn events_merged(&self) -> u64 {
        self.events_merged
    }

    /// True when the queue may be flushed (debounce elapsed or max wait hit).
    pub fn ready(&self, now: Instant) -> bool {
        let Some(last) = self.last_event_at else {
            return false;
        };
        let quiet = now.duration_since(last) >= self.debounce;
        let maxed = self
            .first_at
            .map(|f| now.duration_since(f) >= self.max_wait)
            .unwrap_or(false);
        quiet || maxed
    }

    /// Drain the dirty set as a batch.
    pub fn take(&mut self) -> EventBatch {
        let lost_reason = self.lost_reason.take();
        let mut batch = EventBatch {
            events: Vec::new(),
            cursor: self.cursor,
            lost_continuity: lost_reason.is_some(),
            reason: lost_reason,
            events_received: self.events_seen,
            events_merged: self.events_merged,
            events_coalesced: self.events_coalesced,
        };
        self.first_at = None;
        self.last_event_at = None;
        self.events_seen = 0;
        self.events_merged = 0;
        self.events_coalesced = 0;
        for (path, pending) in std::mem::take(&mut self.dirty) {
            batch.events.push(WatchEvent {
                path,
                original_path: Some(pending.original_path),
                kind: pending.kind,
                // The folded target is a directory to reconcile.
                entry_kind: EntryKind::Directory,
                refresh_intent: pending.intent,
                cursor: pending.cursor,
            });
        }
        batch
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    type CFAllocatorRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFRunLoopRef = *const c_void;
    type CFIndex = isize;
    type CFTimeInterval = f64;
    type FSEventStreamRef = *mut c_void;
    type FSEventStreamCallback = extern "C" fn(
        *const c_void,
        *mut c_void,
        usize,
        *mut c_void,
        *const u32,
        *const u64,
    );

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_FSEVENT_STREAM_EVENT_ID_SINCE_NOW: u64 = u64::MAX;
    const K_FSEVENT_STREAM_CREATE_FLAG_NO_DEFER: u32 = 0x2;
    const K_FSEVENT_STREAM_CREATE_FLAG_WATCH_ROOT: u32 = 0x4;
    const K_FSEVENT_STREAM_CREATE_FLAG_FILE_EVENTS: u32 = 0x10;

    const FLAG_MUST_SCAN_SUBDIRS: u32 = 0x1;
    const FLAG_USER_DROPPED: u32 = 0x2;
    const FLAG_KERNEL_DROPPED: u32 = 0x4;
    const FLAG_EVENT_IDS_WRAPPED: u32 = 0x8;
    const FLAG_ROOT_CHANGED: u32 = 0x20;
    const FLAG_ITEM_CREATED: u32 = 0x100;
    const FLAG_ITEM_REMOVED: u32 = 0x200;
    const FLAG_ITEM_RENAMED: u32 = 0x800;
    const FLAG_ITEM_MODIFIED: u32 = 0x1000;
    const FLAG_ITEM_IS_DIR: u32 = 0x20000;

    #[repr(C)]
    struct FSEventStreamContext {
        version: CFIndex,
        info: *mut c_void,
        retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
        release: Option<extern "C" fn(*const c_void)>,
        copy_description: Option<extern "C" fn(*const c_void) -> CFStringRef>,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFArrayCreate(
            allocator: CFAllocatorRef,
            values: *const *const c_void,
            num_values: CFIndex,
            callbacks: *const c_void,
        ) -> CFArrayRef;
        fn CFStringCreateWithFileSystemRepresentation(
            alloc: CFAllocatorRef,
            buffer: *const c_char,
        ) -> CFStringRef;
        fn CFRelease(cf: *const c_void);
        fn CFRunLoopGetCurrent() -> CFRunLoopRef;
        fn CFRunLoopRunInMode(
            mode: CFStringRef,
            seconds: CFTimeInterval,
            return_after_source_handled: u8,
        ) -> i32;
        static kCFRunLoopDefaultMode: CFStringRef;
        static kCFAllocatorDefault: CFAllocatorRef;
        static kCFTypeArrayCallBacks: u8;
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn FSEventStreamCreate(
            allocator: CFAllocatorRef,
            callback: FSEventStreamCallback,
            context: *mut FSEventStreamContext,
            paths_to_watch: CFArrayRef,
            since_when: u64,
            latency: CFTimeInterval,
            flags: u32,
        ) -> FSEventStreamRef;
        fn FSEventStreamScheduleWithRunLoop(
            stream: FSEventStreamRef,
            run_loop: CFRunLoopRef,
            run_loop_mode: CFStringRef,
        );
        fn FSEventStreamStart(stream: FSEventStreamRef) -> u8;
        fn FSEventStreamStop(stream: FSEventStreamRef);
        fn FSEventStreamInvalidate(stream: FSEventStreamRef);
        fn FSEventStreamRelease(stream: FSEventStreamRef);
        fn FSEventStreamGetLatestEventId(stream: FSEventStreamRef) -> u64;
    }

    struct CallbackState {
        events: Mutex<Vec<WatchEvent>>,
        lost_reason: Mutex<Option<String>>,
        latest_id: AtomicU64,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct FsEventsStatus {
        pub running: bool,
        pub lost_continuity: bool,
        pub reason: Option<String>,
        pub latest_event_id: u64,
        pub pending_events: usize,
    }

    /// macOS FSEvents watcher for one root path.
    pub struct FsEventsWatcher {
        state: Arc<CallbackState>,
        stop: Arc<AtomicBool>,
        armed: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
        since_event_id: u64,
        resumed: bool,
        /// Event id observed when the stream was armed (for "listen before
        /// enumerate" race-free initial scan).
        armed_event_id: AtomicU64,
    }

    impl FsEventsWatcher {
        /// Start a file-level FSEvents stream on `root`.
        ///
        /// `since_event_id = None` starts from "now"; `Some(id)` replays from
        /// a persisted event id. Replay gaps/drops set `lost_continuity`.
        pub fn start(root: PathBuf, since_event_id: Option<u64>, latency_ms: f64) -> Result<Self, String> {
            let state = Arc::new(CallbackState {
                events: Mutex::new(Vec::new()),
                lost_reason: Mutex::new(None),
                latest_id: AtomicU64::new(since_event_id.unwrap_or(0)),
            });
            let stop = Arc::new(AtomicBool::new(false));
            let armed = Arc::new(AtomicBool::new(false));
            let state_thread = Arc::clone(&state);
            let stop_thread = Arc::clone(&stop);
            let armed_thread = Arc::clone(&armed);
            let root_thread = root.clone();
            let result_slot = Arc::new(Mutex::new(None::<Result<u64, String>>));
            let result_slot_thread = Arc::clone(&result_slot);
            let handle = std::thread::Builder::new()
                .name("muxlayer-fsevents".to_string())
                .spawn(move || {
                    let c_path = match CString::new(root_thread.to_string_lossy().as_bytes()) {
                        Ok(p) => p,
                        Err(_) => {
                            *result_slot_thread.lock().unwrap() =
                                Some(Err("root path contains NUL".to_string()));
                            return;
                        }
                    };
                    unsafe {
                        let cf_path = CFStringCreateWithFileSystemRepresentation(
                            kCFAllocatorDefault,
                            c_path.as_ptr(),
                        );
                        if cf_path.is_null() {
                            *result_slot_thread.lock().unwrap() =
                                Some(Err("cannot create CFString for root".to_string()));
                            return;
                        }
                        let values = [cf_path];
                        let array = CFArrayCreate(
                            kCFAllocatorDefault,
                            values.as_ptr(),
                            1,
                            &kCFTypeArrayCallBacks as *const u8 as *const c_void,
                        );
                        CFRelease(cf_path);
                        if array.is_null() {
                            *result_slot_thread.lock().unwrap() =
                                Some(Err("cannot create CFArray".to_string()));
                            return;
                        }
                        let info = Arc::into_raw(Arc::clone(&state_thread)) as *mut c_void;
                        let mut context = FSEventStreamContext {
                            version: 0,
                            info,
                            retain: None,
                            release: None,
                            copy_description: None,
                        };
                        let since = since_event_id.unwrap_or(K_FSEVENT_STREAM_EVENT_ID_SINCE_NOW);
                        let flags = K_FSEVENT_STREAM_CREATE_FLAG_FILE_EVENTS
                            | K_FSEVENT_STREAM_CREATE_FLAG_NO_DEFER
                            | K_FSEVENT_STREAM_CREATE_FLAG_WATCH_ROOT;
                        let stream = FSEventStreamCreate(
                            kCFAllocatorDefault,
                            fsevents_callback,
                            &mut context,
                            array,
                            since,
                            latency_ms.max(0.05),
                            flags,
                        );
                        CFRelease(array);
                        if stream.is_null() {
                            drop(Arc::from_raw(info as *const CallbackState));
                            *result_slot_thread.lock().unwrap() =
                                Some(Err("FSEventStreamCreate failed".to_string()));
                            return;
                        }
                        let rl = CFRunLoopGetCurrent();
                        FSEventStreamScheduleWithRunLoop(stream, rl, kCFRunLoopDefaultMode);
                        if FSEventStreamStart(stream) == 0 {
                            FSEventStreamInvalidate(stream);
                            FSEventStreamRelease(stream);
                            drop(Arc::from_raw(info as *const CallbackState));
                            *result_slot_thread.lock().unwrap() =
                                Some(Err("FSEventStreamStart failed".to_string()));
                            return;
                        }
                        // Capture the baseline after the stream is live so a
                        // fresh "since now" watcher gets a real event id that
                        // can be persisted as its resume cursor.
                        let baseline = FSEventStreamGetLatestEventId(stream);
                        armed_thread.store(true, Ordering::SeqCst);
                        *result_slot_thread.lock().unwrap() = Some(Ok(baseline));
                        while !stop_thread.load(Ordering::SeqCst) {
                            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.2, 0);
                        }
                        FSEventStreamStop(stream);
                        FSEventStreamInvalidate(stream);
                        FSEventStreamRelease(stream);
                        drop(Arc::from_raw(info as *const CallbackState));
                    }
                })
                .map_err(|e| format!("spawn FSEvents thread failed: {e}"))?;
            // Wait until stream is armed or failed (bounded).
            let armed_event_id = AtomicU64::new(0);
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(res) = result_slot.lock().unwrap().take() {
                    match res {
                        Ok(baseline) => {
                            armed_event_id.store(baseline, Ordering::SeqCst);
                            break;
                        }
                        Err(e) => {
                            let _ = handle.join();
                            return Err(e);
                        }
                    }
                }
                if Instant::now() > deadline {
                    stop.store(true, Ordering::SeqCst);
                    let _ = handle.join();
                    return Err("FSEvents stream arm timeout".to_string());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(Self {
                state,
                stop,
                armed,
                handle: Some(handle),
                since_event_id: since_event_id.unwrap_or(0),
                resumed: since_event_id.is_some(),
                armed_event_id,
            })
        }

        /// Event id captured at stream creation. Pass this as the new
        /// baseline while performing the initial full scan, then apply
        /// `drain()` events afterwards to close the listen/enumerate race.
        pub fn baseline_event_id(&self) -> u64 {
            self.armed_event_id.load(Ordering::SeqCst)
        }

        pub fn latest_event_id(&self) -> u64 {
            self.state.latest_id.load(Ordering::SeqCst)
        }

        pub fn is_armed(&self) -> bool {
            self.armed.load(Ordering::SeqCst)
        }

        /// True when the stream was created from a persisted event id and is
        /// replaying history. Callers must not jump the cursor to the stream's
        /// armed baseline before replayed events have been consumed.
        pub fn is_resumed(&self) -> bool {
            self.resumed
        }

        /// Drain all events received so far. Sets `lost_continuity` when a
        /// FSEvents drop/wrap/root-change flag was observed.
        pub fn drain(&self) -> EventBatch {
            let events = {
                let mut guard = self.state.events.lock().unwrap();
                std::mem::take(&mut *guard)
            };
            let lost = self.state.lost_reason.lock().unwrap().take();
            let latest = self.latest_event_id();
            EventBatch {
                events,
                cursor: latest as i64,
                lost_continuity: lost.is_some(),
                reason: lost,
                ..Default::default()
            }
        }

        pub fn status(&self) -> FsEventsStatus {
            FsEventsStatus {
                running: self.armed.load(Ordering::SeqCst) && !self.stop.load(Ordering::SeqCst),
                lost_continuity: self.state.lost_reason.lock().unwrap().is_some(),
                reason: self.state.lost_reason.lock().unwrap().clone(),
                latest_event_id: self.latest_event_id(),
                pending_events: self.state.events.lock().unwrap().len(),
            }
        }
    }

    impl Drop for FsEventsWatcher {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    extern "C" fn fsevents_callback(
        _stream: *const c_void,
        info: *mut c_void,
        num_events: usize,
        event_paths: *mut c_void,
        event_flags: *const u32,
        event_ids: *const u64,
    ) {
        if info.is_null() {
            return;
        }
        let state = unsafe { &*(info as *const CallbackState) };
        let paths = event_paths as *mut *mut c_char;
        let mut collected = Vec::with_capacity(num_events);
        for i in 0..num_events {
            let flags = unsafe { *event_flags.add(i) };
            let id = unsafe { *event_ids.add(i) };
            state.latest_id.fetch_max(id, Ordering::SeqCst);
            if flags
                & (FLAG_MUST_SCAN_SUBDIRS
                    | FLAG_USER_DROPPED
                    | FLAG_KERNEL_DROPPED
                    | FLAG_EVENT_IDS_WRAPPED)
                != 0
            {
                let mut lost = state.lost_reason.lock().unwrap();
                if lost.is_none() {
                    *lost = Some(format!(
                        "fsevents loss flags: must_scan={} user_dropped={} kernel_dropped={} wrapped={}",
                        flags & FLAG_MUST_SCAN_SUBDIRS != 0,
                        flags & FLAG_USER_DROPPED != 0,
                        flags & FLAG_KERNEL_DROPPED != 0,
                        flags & FLAG_EVENT_IDS_WRAPPED != 0,
                    ));
                }
            }
            if flags & FLAG_ROOT_CHANGED != 0 {
                let mut lost = state.lost_reason.lock().unwrap();
                *lost = Some("fsevents_root_changed".to_string());
            }
            let ptr = unsafe { *paths.add(i) };
            if ptr.is_null() {
                continue;
            }
            let bytes = unsafe { CStr::from_ptr(ptr) }.to_bytes();
            let path = path_from_bytes(bytes);
            // FSEvents coalesces flags: a file created and removed within one
            // latency window carries both flags; its final state is removed.
            let kind = if flags & FLAG_ITEM_REMOVED != 0 {
                WatchEventKind::Removed
            } else if flags & FLAG_ITEM_RENAMED != 0 {
                WatchEventKind::Renamed
            } else if flags & FLAG_ITEM_CREATED != 0 {
                WatchEventKind::Created
            } else if flags & FLAG_ITEM_MODIFIED != 0 {
                WatchEventKind::Modified
            } else if flags & FLAG_ROOT_CHANGED != 0 {
                WatchEventKind::RootChanged
            } else {
                WatchEventKind::Other
            };
            let entry_kind = if flags & FLAG_ITEM_IS_DIR != 0 {
                EntryKind::Directory
            } else if flags & (FLAG_ITEM_MODIFIED | FLAG_ITEM_CREATED | FLAG_ITEM_REMOVED) != 0 {
                EntryKind::File
            } else {
                EntryKind::Unknown
            };
            collected.push(WatchEvent::platform(path, kind, entry_kind, id as i64));
        }
        if !collected.is_empty() {
            state.events.lock().unwrap().extend(collected);
        }
    }

    #[cfg(unix)]
    fn path_from_bytes(bytes: &[u8]) -> PathBuf {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    }

    #[cfg(not(unix))]
    fn path_from_bytes(bytes: &[u8]) -> PathBuf {
        PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    }

    impl FsEventsWatcher {
        /// Kept for API symmetry; prevents unused constant warnings.
        pub fn since_event_id(&self) -> u64 {
            self.since_event_id
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::{FsEventsStatus, FsEventsWatcher};

/// Windows change watcher (R9-043): `ReadDirectoryChangesW` supplies exact
/// relative paths for standard-user sessions, and the USN Journal validates
/// continuity (journal id change, wrap or truncation degrades to a full
/// recalibration instead of trusting partial hints). When neither source can
/// be armed `start` fails so the coordinator treats the index as unproven.
#[cfg(target_os = "windows")]
mod windows_watch {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};

    use muxlayer_cleanup::inventory::windows::{notify, usn};

    struct State {
        events: Mutex<Vec<WatchEvent>>,
        lost_reason: Mutex<Option<String>>,
        /// Highest USN cursor actually consumed (or the validated resume
        /// cursor). Never advanced to the raw journal `next_usn` without
        /// reading the range in between.
        cursor: AtomicI64,
        /// True while the USN Journal is reachable. Without USN continuity the
        /// per-poll ReadDirectoryChangesW handle cannot prove an event-free
        /// gap, so callers must not trust incremental reuse.
        usn_available: AtomicBool,
    }

    /// Windows change source: `ReadDirectoryChangesW` supplies relative path
    /// events; the USN Journal is consumed from `cursor` and validates
    /// continuity. When USN access is unavailable (standard user / non-NTFS),
    /// the cursor stays 0 and `resumed_from_cursor()` is false so callers
    /// force a full calibration instead of trusting a non-persistent watcher.
    pub struct WindowsChangeWatcher {
        state: Arc<State>,
        stop: Arc<AtomicBool>,
        running: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
        resumed: bool,
        baseline: i64,
    }

    fn volume_of(root: &PathBuf) -> Option<String> {
        let comp = root.components().next()?;
        let prefix = comp.as_os_str().to_string_lossy();
        if prefix.len() == 2 && prefix.ends_with(':') && prefix.as_bytes()[0].is_ascii_alphabetic()
        {
            Some(prefix.to_string())
        } else {
            None
        }
    }

    fn mark_lost(state: &Arc<State>, reason: &str) {
        if let Ok(mut guard) = state.lost_reason.lock() {
            if guard.is_none() {
                *guard = Some(reason.to_string());
            }
        }
    }

    impl WindowsChangeWatcher {
        pub fn start(
            root: PathBuf,
            since_event_id: Option<u64>,
            _latency_ms: f64,
        ) -> Result<Self, String> {
            let probe_filter = notify::FILE_NOTIFY_CHANGE_FILE_NAME
                | notify::FILE_NOTIFY_CHANGE_DIR_NAME
                | notify::FILE_NOTIFY_CHANGE_ATTRIBUTES
                | notify::FILE_NOTIFY_CHANGE_SIZE
                | notify::FILE_NOTIFY_CHANGE_LAST_WRITE
                | notify::FILE_NOTIFY_CHANGE_CREATION;
            // Verify the standard-user change-notification handle works before
            // reporting the watcher as armed.
            notify::wait_for_changes(&root, 1, 4096, probe_filter)
                .map_err(|e| format!("ReadDirectoryChangesW unavailable (win32 {e})"))?;
            let volume = volume_of(&root);
            let journal = volume
                .as_deref()
                .and_then(|v| usn::query_journal(v).ok());
            let mut journal_id = journal.as_ref().map(|j| j.journal_id).unwrap_or(0);
            let mut resumed = false;
            let mut baseline: i64 = 0;
            let mut cursor: i64 = 0;
            if let (Some(since), Some(vol), Some(j)) = (
                since_event_id.filter(|c| *c > 0),
                volume.as_deref(),
                journal.as_ref(),
            ) {
                if since as i64 >= j.lowest_valid_usn && since as i64 <= j.next_usn {
                    // Replay the gap: if there are unread records we cannot map
                    // them to paths here, so report not-resumed and the
                    // coordinator performs a full calibration.
                    match usn::read_changes(vol, j.journal_id, since as i64, 64 * 1024) {
                        Ok(batch) if batch.records.is_empty() => {
                            resumed = true;
                            baseline = since as i64;
                            cursor = batch.next_usn.max(since as i64);
                        }
                        _ => {}
                    }
                }
            }
            if baseline == 0 {
                baseline = journal
                    .as_ref()
                    .map(|j| j.next_usn.max(0))
                    .unwrap_or(0);
                cursor = 0;
            }
            let state = Arc::new(State {
                events: Mutex::new(Vec::new()),
                lost_reason: Mutex::new(None),
                cursor: AtomicI64::new(cursor),
                usn_available: AtomicBool::new(journal_id != 0),
            });
            let stop = Arc::new(AtomicBool::new(false));
            let running = Arc::new(AtomicBool::new(true));
            let state_thread = Arc::clone(&state);
            let stop_thread = Arc::clone(&stop);
            let running_thread = Arc::clone(&running);
            let root_thread = root.clone();
            let mut tracked = if resumed {
                cursor
            } else if journal_id != 0 {
                baseline
            } else {
                0
            };
            let handle = std::thread::Builder::new()
                .name("muxlayer-winwatch".to_string())
                .spawn(move || {
                    let filter = probe_filter;
                    while !stop_thread.load(Ordering::SeqCst) {
                        // 1. Block for path notifications from the directory.
                        let mut tick_events: Vec<WatchEvent> = Vec::new();
                        match notify::wait_for_changes(&root_thread, 250, 64 * 1024, filter) {
                            Ok(batch) => {
                                if batch.overflowed {
                                    mark_lost(&state_thread, "notify_buffer_overflow");
                                } else {
                                    for rec in &batch.records {
                                        let kind = match rec.action {
                                            notify::NotifyAction::Added => WatchEventKind::Created,
                                            notify::NotifyAction::Removed => WatchEventKind::Removed,
                                            notify::NotifyAction::Modified => WatchEventKind::Modified,
                                            notify::NotifyAction::RenamedOldName
                                            | notify::NotifyAction::RenamedNewName => {
                                                WatchEventKind::Renamed
                                            }
                                            notify::NotifyAction::Other(_) => WatchEventKind::Other,
                                        };
                                        // Keep the exact relative path for
                                        // single-component entries too: a
                                        // new file directly in the root must
                                        // reconcile the root's direct
                                        // children, not be lost as a bare
                                        // directory event.
                                        let path = if rec.relative_name.is_empty() {
                                            root_thread.clone()
                                        } else {
                                            root_thread.join(&rec.relative_name)
                                        };
                                        let entry_kind = if path.is_dir() {
                                            EntryKind::Directory
                                        } else if path.is_file() {
                                            EntryKind::File
                                        } else {
                                            EntryKind::Unknown
                                        };
                                        tick_events.push(WatchEvent::platform(
                                            path,
                                            kind,
                                            entry_kind,
                                            state_thread.cursor.load(Ordering::SeqCst).max(0),
                                        ));
                                    }
                                }
                            }
                            Err(code) => {
                                mark_lost(
                                    &state_thread,
                                    &format!("read_directory_changes_failed:{code}"),
                                );
                                std::thread::sleep(Duration::from_millis(200));
                            }
                        }
                        // 2. Consume the USN range since `tracked` to validate
                        // continuity and advance the persisted cursor only over
                        // records actually read. Without USN access the cursor
                        // stays 0 (never persisted as valid).
                        if let (Some(vol), true) = (volume.as_deref(), journal_id != 0) {
                            match usn::query_journal(vol) {
                                Ok(info) => {
                                    state_thread.usn_available.store(true, Ordering::SeqCst);
                                    if info.journal_id != journal_id {
                                        mark_lost(&state_thread, "usn_journal_id_changed");
                                        journal_id = info.journal_id;
                                        tracked = info.next_usn.max(0);
                                    }
                                    if tracked > 0 && tracked < info.lowest_valid_usn {
                                        mark_lost(&state_thread, "usn_journal_wrap");
                                        tracked = info.lowest_valid_usn;
                                    }
                                    if tracked > info.next_usn {
                                        mark_lost(&state_thread, "usn_cursor_rolled_back");
                                        tracked = info.next_usn.max(0);
                                    }
                                    if tracked > 0 {
                                        match usn::read_changes(
                                            vol,
                                            journal_id,
                                            tracked,
                                            64 * 1024,
                                        ) {
                                            Ok(batch) => {
                                                let had_records = !batch.records.is_empty();
                                                if batch.next_usn >= tracked {
                                                    tracked = batch.next_usn;
                                                    state_thread
                                                        .cursor
                                                        .store(tracked, Ordering::SeqCst);
                                                }
                                                // Records exist but no path
                                                // notification arrived: we cannot
                                                // prove which files changed, so
                                                // force a full recalibration.
                                                if had_records && tick_events.is_empty() {
                                                    mark_lost(
                                                        &state_thread,
                                                        "usn_records_without_notify_events",
                                                    );
                                                }
                                            }
                                            Err(usn::UsnError::JournalIdMismatch {
                                                actual,
                                                ..
                                            }) => {
                                                mark_lost(
                                                    &state_thread,
                                                    "usn_journal_id_changed",
                                                );
                                                journal_id = actual;
                                            }
                                            Err(usn::UsnError::JournalWrap { .. }) => {
                                                mark_lost(&state_thread, "usn_journal_wrap");
                                            }
                                            Err(usn::UsnError::AccessDenied)
                                            | Err(usn::UsnError::Unsupported) => {}
                                            Err(e) => mark_lost(&state_thread, e.label()),
                                        }
                                    }
                                }
                                Err(usn::UsnError::AccessDenied)
                                | Err(usn::UsnError::Unsupported) => {
                                    state_thread
                                        .usn_available
                                        .store(false, Ordering::SeqCst);
                                    mark_lost(&state_thread, "usn_unavailable");
                                }
                                Err(e) => mark_lost(&state_thread, e.label()),
                            }
                        }
                        if !tick_events.is_empty() {
                            if let Ok(mut guard) = state_thread.events.lock() {
                                guard.extend(tick_events);
                            }
                        }
                        if stop_thread.load(Ordering::SeqCst) {
                            break;
                        }
                    }
                    running_thread.store(false, Ordering::SeqCst);
                })
                .map_err(|e| format!("spawn Windows watcher thread failed: {e}"))?;
            Ok(Self {
                state,
                stop,
                running,
                handle: Some(handle),
                resumed,
                baseline,
            })
        }

        /// True only when a persisted USN cursor was validated and there were
        /// no unread records while the app was stopped.
        pub fn resumed_from_cursor(&self) -> bool {
            self.resumed
        }

        pub fn baseline_event_id(&self) -> u64 {
            self.baseline.max(0) as u64
        }

        pub fn latest_event_id(&self) -> u64 {
            self.state.cursor.load(Ordering::SeqCst).max(0) as u64
        }

        pub fn is_armed(&self) -> bool {
            self.running.load(Ordering::SeqCst)
        }

        pub fn drain(&self) -> EventBatch {
            let events = self
                .state
                .events
                .lock()
                .map(|mut g| std::mem::take(&mut *g))
                .unwrap_or_default();
            let lost = self
                .state
                .lost_reason
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            EventBatch {
                events,
                cursor: self.latest_event_id() as i64,
                lost_continuity: lost.is_some(),
                reason: lost,
                ..Default::default()
            }
        }
    }

    impl Drop for WindowsChangeWatcher {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub use windows_watch::WindowsChangeWatcher;

/// Windows change source state machine (pure logic, unit-testable on any
/// platform): validates USN journal continuity and translates change records
/// into dirty hints or a lost-continuity signal.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsnCursorState {
    pub volume_id: String,
    pub journal_id: u64,
    pub next_usn: i64,
    pub lowest_valid_usn: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsnContinuity {
    Continuous,
    JournalIdMismatch,
    JournalWrap,
    VolumeChanged,
    Unavailable,
}

impl UsnCursorState {
    /// Validate a new journal observation against the persisted cursor.
    pub fn validate(
        &self,
        volume_id: &str,
        journal: Option<(u64, i64)>, // (journal_id, lowest_valid_usn)
    ) -> UsnContinuity {
        if self.volume_id != volume_id {
            return UsnContinuity::VolumeChanged;
        }
        let Some((journal_id, lowest_valid)) = journal else {
            return UsnContinuity::Unavailable;
        };
        if journal_id != self.journal_id {
            return UsnContinuity::JournalIdMismatch;
        }
        if self.next_usn < lowest_valid {
            return UsnContinuity::JournalWrap;
        }
        UsnContinuity::Continuous
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_queue_coalesces_and_folds_parents() {
        let mut q = EventQueue::new(64, Duration::from_millis(50), Duration::from_secs(1), true);
        for i in 0..1000 {
            q.push(&WatchEvent::platform(
                PathBuf::from(format!("/tmp/proj/node_modules/f{i}.js")),
                WatchEventKind::Modified,
                EntryKind::File,
                i as i64,
            ));
        }
        assert_eq!(q.pending(), 1, "thousands of child events fold into one parent dir");
        let batch = q.take();
        assert_eq!(batch.events.len(), 1);
        assert_eq!(batch.events[0].path, PathBuf::from("/tmp/proj/node_modules"));
        assert_eq!(batch.events[0].refresh_intent, RefreshIntent::RefreshDirectChildren);
        assert_eq!(batch.events[0].entry_kind, EntryKind::Directory);
        assert_eq!(batch.cursor, 999);
        assert!(!batch.lost_continuity);
        assert_eq!(batch.events_received, 1000);
        assert!(batch.events_merged > 0);
    }

    #[test]
    fn event_queue_overflow_marks_lost_continuity() {
        let mut q = EventQueue::new(2, Duration::from_millis(10), Duration::from_millis(50), false);
        for i in 0..5 {
            q.push(&WatchEvent::platform(
                PathBuf::from(format!("/tmp/d{i}")),
                WatchEventKind::Created,
                EntryKind::Directory,
                i,
            ));
        }
        let batch = q.take();
        assert!(batch.lost_continuity);
        assert_eq!(batch.reason.as_deref(), Some("event_queue_overflow"));
    }

    #[test]
    fn file_event_folds_to_direct_parent_refresh_not_subtree() {
        let mut q = EventQueue::new(64, Duration::from_millis(50), Duration::from_secs(1), true);
        q.push(&WatchEvent::platform(
            PathBuf::from("/home/u/.zsh_history"),
            WatchEventKind::Modified,
            EntryKind::File,
            7,
        ));
        let batch = q.take();
        assert_eq!(batch.events.len(), 1);
        assert_eq!(batch.events[0].path, PathBuf::from("/home/u"));
        assert_eq!(
            batch.events[0].refresh_intent,
            RefreshIntent::RefreshDirectChildren
        );
        assert_eq!(batch.events[0].original_path.as_deref(), Some(std::path::Path::new("/home/u/.zsh_history")));
        assert!(!batch.lost_continuity);
    }

    #[test]
    fn parent_direct_refresh_does_not_swallow_child_subtree_intent() {
        let mut q = EventQueue::new(64, Duration::from_millis(50), Duration::from_secs(1), true);
        q.push(&WatchEvent::platform(
            PathBuf::from("/home/u/a/file.txt"),
            WatchEventKind::Modified,
            EntryKind::File,
            1,
        ));
        q.push(&WatchEvent {
            path: PathBuf::from("/home/u/a/deep"),
            original_path: None,
            kind: WatchEventKind::Renamed,
            entry_kind: EntryKind::Directory,
            refresh_intent: RefreshIntent::RefreshSubtree,
            cursor: 2,
        });
        let batch = q.take();
        assert_eq!(batch.events.len(), 2, "parent direct must not cover child subtree");
        assert!(batch.events.iter().any(|e| e.path == PathBuf::from("/home/u/a") && e.refresh_intent == RefreshIntent::RefreshDirectChildren));
        assert!(batch.events.iter().any(|e| e.path == PathBuf::from("/home/u/a/deep") && e.refresh_intent == RefreshIntent::RefreshSubtree));
    }

    #[test]
    fn parent_subtree_refresh_subsumes_child_hints() {
        let mut q = EventQueue::new(64, Duration::from_millis(50), Duration::from_secs(1), true);
        q.push(&WatchEvent {
            path: PathBuf::from("/home/u/a"),
            original_path: None,
            kind: WatchEventKind::Modified,
            entry_kind: EntryKind::File,
            refresh_intent: RefreshIntent::RefreshDirectChildren,
            cursor: 1,
        });
        q.push(&WatchEvent {
            path: PathBuf::from("/home/u"),
            original_path: None,
            kind: WatchEventKind::Renamed,
            entry_kind: EntryKind::Directory,
            refresh_intent: RefreshIntent::RefreshSubtree,
            cursor: 2,
        });
        q.push(&WatchEvent {
            path: PathBuf::from("/home/u/a/deep/file"),
            original_path: None,
            kind: WatchEventKind::Created,
            entry_kind: EntryKind::File,
            refresh_intent: RefreshIntent::RefreshEntry,
            cursor: 3,
        });
        let batch = q.take();
        assert_eq!(batch.events.len(), 1);
        assert_eq!(batch.events[0].path, PathBuf::from("/home/u"));
        assert_eq!(batch.events[0].refresh_intent, RefreshIntent::RefreshSubtree);
    }

    #[test]
    fn scope_reconcile_marks_lost_continuity() {
        let mut q = EventQueue::new(64, Duration::from_millis(50), Duration::from_secs(1), true);
        q.push(&WatchEvent {
            path: PathBuf::from("/home/u"),
            original_path: None,
            kind: WatchEventKind::RootChanged,
            entry_kind: EntryKind::Directory,
            refresh_intent: RefreshIntent::ReconcileScope,
            cursor: 1,
        });
        let batch = q.take();
        assert!(batch.lost_continuity);
        assert_eq!(batch.reason.as_deref(), Some("scope_reconcile_requested"));
        assert!(batch.events.is_empty());
    }

    #[test]
    fn usn_cursor_continuity_states() {
        let state = UsnCursorState {
            volume_id: "winvol:1".into(),
            journal_id: 7,
            next_usn: 100,
            lowest_valid_usn: 10,
        };
        assert_eq!(
            state.validate("winvol:1", Some((7, 10))),
            UsnContinuity::Continuous
        );
        assert_eq!(
            state.validate("winvol:2", Some((7, 10))),
            UsnContinuity::VolumeChanged
        );
        assert_eq!(
            state.validate("winvol:1", Some((8, 10))),
            UsnContinuity::JournalIdMismatch
        );
        assert_eq!(
            state.validate("winvol:1", Some((7, 500))),
            UsnContinuity::JournalWrap
        );
        assert_eq!(
            state.validate("winvol:1", None),
            UsnContinuity::Unavailable
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn fsevents_delivers_real_change_and_detects_removal() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let watcher = FsEventsWatcher::start(root.clone(), None, 0.1).unwrap();
        assert!(watcher.is_armed());
        let _baseline = watcher.baseline_event_id();
        std::thread::sleep(Duration::from_millis(200));
        let file = root.join("watched.txt");
        std::fs::write(&file, b"hello").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_create = false;
        while Instant::now() < deadline {
            let batch = watcher.drain();
            if batch
                .events
                .iter()
                .any(|e| e.path == file && matches!(e.kind, WatchEventKind::Created | WatchEventKind::Modified))
            {
                saw_create = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(saw_create, "FSEvents must deliver a real file creation event");
        std::fs::remove_file(&file).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_remove = false;
        while Instant::now() < deadline {
            let batch = watcher.drain();
            if batch
                .events
                .iter()
                .any(|e| e.path == file && e.kind == WatchEventKind::Removed)
            {
                saw_remove = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(saw_remove, "FSEvents must deliver a real removal event");
        drop(watcher);
    }
}
