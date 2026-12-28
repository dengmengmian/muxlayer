//! Native macOS network-change notifications via SystemConfiguration.
//!
//! The native TUN reconciliation loop is driven by real `SCDynamicStore`
//! change notifications (interface IPv4/IPv6/link keys, DNS, proxies and
//! primary network globals) instead of a high-frequency command-line poll.
//! A bounded cancellable fallback tick in `NetworkService` covers events that
//! SystemConfiguration does not publish (for example sleep/wake or route-only
//! daemon changes).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub struct NativeNetworkMonitor {
    #[cfg(target_os = "macos")]
    #[allow(dead_code)]
    inner: imp::MacMonitor,
    #[cfg(not(target_os = "macos"))]
    #[allow(dead_code)]
    inner: (),
    events: Arc<AtomicU64>,
}

impl NativeNetworkMonitor {
    /// Starts a single background notification thread. The returned value
    /// must be kept alive by the owning task; dropping it stops and joins the
    /// notification thread.
    pub fn start<F>(on_change: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let events = Arc::new(AtomicU64::new(0));
        let counter = events.clone();
        #[cfg(target_os = "macos")]
        let inner = imp::MacMonitor::start(move || {
            counter.fetch_add(1, Ordering::Relaxed);
            on_change();
        });
        #[cfg(not(target_os = "macos"))]
        let inner = {
            let _ = (on_change, counter);
            ()
        };
        Self { inner, events }
    }

    pub fn event_count(&self) -> u64 {
        self.events.load(Ordering::Relaxed)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread::{self, JoinHandle};

    use core_foundation::array::CFArray;
    use core_foundation::base::TCFType;
    use core_foundation::string::CFString;

    type CFTypeRef = *const c_void;

    #[repr(C)]
    struct SCDynamicStoreContext {
        version: isize,
        info: *mut c_void,
        retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
        release: Option<unsafe extern "C" fn(*const c_void)>,
        copy_description: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    }

    #[link(name = "SystemConfiguration", kind = "framework")]
    extern "C" {
        fn SCDynamicStoreCreate(
            allocator: CFTypeRef,
            name: CFTypeRef,
            callout: CFTypeRef,
            context: CFTypeRef,
        ) -> *mut c_void;
        fn SCDynamicStoreSetNotificationKeys(
            store: *mut c_void,
            keys: CFTypeRef,
            patterns: CFTypeRef,
        ) -> u8;
        fn SCDynamicStoreCreateRunLoopSource(
            allocator: CFTypeRef,
            store: *mut c_void,
            order: isize,
        ) -> *mut c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: CFTypeRef);
        fn CFRunLoopRemoveSource(run_loop: *mut c_void, source: *mut c_void, mode: CFTypeRef);
        fn CFRunLoopRun();
        fn CFRunLoopStop(run_loop: *mut c_void);
        fn CFRelease(value: CFTypeRef);
        static kCFRunLoopDefaultMode: CFTypeRef;
    }

    const WATCH_KEYS: &[&str] = &[
        "State:/Network/Global/IPv4",
        "State:/Network/Global/IPv6",
        "State:/Network/Global/DNS",
        "State:/Network/Global/Proxies",
        "State:/Network/Global/NetworkInterface",
        "Setup:/Network/Global/IPv4",
        "Setup:/Network/Global/IPv6",
    ];
    const WATCH_PATTERNS: &[&str] = &[
        "State:/Network/Interface/.*/IPv4",
        "State:/Network/Interface/.*/IPv6",
        "State:/Network/Interface/.*/Link",
        "State:/Network/Service/.*/DNS",
        "State:/Network/Service/.*/Proxies",
    ];

    struct CallbackState {
        callback: Box<dyn Fn() + Send + Sync + 'static>,
    }

    unsafe extern "C" fn on_store_change(
        _store: *mut c_void,
        _changed_keys: CFTypeRef,
        info: *mut c_void,
    ) {
        if info.is_null() {
            return;
        }
        // SAFETY: `info` is the pointer passed in SCDynamicStoreContext from
        // MacMonitor::start; the monitor keeps the allocation alive until the
        // notification thread has joined (Drop joins before freeing).
        let state = unsafe { &*(info as *const CallbackState) };
        (state.callback)();
    }

    pub(super) struct MacMonitor {
        stop: Arc<AtomicBool>,
        run_loop: Arc<AtomicUsize>,
        context: usize,
        thread: Option<JoinHandle<()>>,
    }

    impl MacMonitor {
        pub(super) fn start<F>(on_change: F) -> Self
        where
            F: Fn() + Send + Sync + 'static,
        {
            let stop = Arc::new(AtomicBool::new(false));
            let run_loop_slot = Arc::new(AtomicUsize::new(0));
            let thread_stop = stop.clone();
            let thread_run_loop = run_loop_slot.clone();
            let state = Box::into_raw(Box::new(CallbackState {
                callback: Box::new(on_change),
            }));
            let context = state as usize;
            let thread_addr = state as usize;
            let thread = thread::Builder::new()
                .name("muxlayer-network-monitor".to_owned())
                .spawn(move || {
                    let state = thread_addr as *mut CallbackState;
                    let name = CFString::new("com.mengmian.agentgate.network-monitor");
                    let keys: Vec<CFString> =
                        WATCH_KEYS.iter().map(|key| CFString::new(key)).collect();
                    let patterns: Vec<CFString> = WATCH_PATTERNS
                        .iter()
                        .map(|pattern| CFString::new(pattern))
                        .collect();
                    let keys = CFArray::<CFString>::from_CFTypes(&keys);
                    let patterns = CFArray::<CFString>::from_CFTypes(&patterns);
                    let mut store_context = SCDynamicStoreContext {
                        version: 0,
                        info: state.cast(),
                        retain: None,
                        release: None,
                        copy_description: None,
                    };
                    // SAFETY: CoreFoundation objects stay alive in this
                    // closure for the whole run-loop lifetime; the callback
                    // context outlives the thread (joined in Drop).
                    let callout = on_store_change as *const c_void;
                    let context_ptr =
                        &mut store_context as *mut SCDynamicStoreContext as *const c_void;
                    // SAFETY: all pointers are valid for the call; the callback
                    // context outlives the thread and is joined in Drop.
                    let store = unsafe {
                        SCDynamicStoreCreate(
                            std::ptr::null(),
                            name.as_concrete_TypeRef().cast(),
                            callout,
                            context_ptr,
                        )
                    };
                    if store.is_null() {
                        eprintln!("[network-monitor] SCDynamicStoreCreate failed");
                        return;
                    }
                    // SAFETY: store is a live SCDynamicStoreRef and the arrays
                    // are live CFArrays of CFString.
                    let registered = unsafe {
                        SCDynamicStoreSetNotificationKeys(
                            store,
                            keys.as_concrete_TypeRef().cast(),
                            patterns.as_concrete_TypeRef().cast(),
                        )
                    };
                    if registered == 0 {
                        eprintln!("[network-monitor] SCDynamicStoreSetNotificationKeys failed");
                        // SAFETY: store is a live CoreFoundation object.
                        unsafe { CFRelease(store.cast()) };
                        return;
                    }
                    // SAFETY: store is a live SCDynamicStoreRef.
                    let source =
                        unsafe { SCDynamicStoreCreateRunLoopSource(std::ptr::null(), store, 0) };
                    if source.is_null() {
                        eprintln!("[network-monitor] SCDynamicStoreCreateRunLoopSource failed");
                        // SAFETY: store is a live CoreFoundation object.
                        unsafe { CFRelease(store.cast()) };
                        return;
                    }
                    // SAFETY: these CoreFoundation calls run on this thread's
                    // own run loop; the source and store stay alive below.
                    let run_loop = unsafe { CFRunLoopGetCurrent() };
                    // SAFETY: kCFRunLoopDefaultMode is a constant CFStringRef.
                    let mode = unsafe { kCFRunLoopDefaultMode };
                    // SAFETY: source is a valid CFRunLoopSourceRef.
                    unsafe { CFRunLoopAddSource(run_loop, source, mode) };
                    thread_run_loop.store(run_loop as usize, Ordering::Release);
                    if !thread_stop.load(Ordering::Acquire) {
                        // SAFETY: CFRunLoopRun has no arguments and runs this
                        // thread's current run loop until CFRunLoopStop.
                        unsafe { CFRunLoopRun() };
                    }
                    thread_run_loop.store(0, Ordering::Release);
                    // SAFETY: remove and release only the objects created in
                    // this scope; no CoreFoundation object escapes.
                    unsafe {
                        CFRunLoopRemoveSource(run_loop, source, mode);
                        CFRelease(source.cast());
                        CFRelease(store.cast());
                    }
                })
                .ok();
            Self {
                stop,
                run_loop: run_loop_slot,
                context,
                thread,
            }
        }
    }

    impl Drop for MacMonitor {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            let run_loop = self.run_loop.load(Ordering::Acquire);
            if run_loop != 0 {
                // SAFETY: the run loop belongs to our notification thread and
                // CFRunLoopStop is safe to call from another thread. The
                // thread joins below before any state is freed.
                unsafe { CFRunLoopStop(run_loop as *mut c_void) };
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            if self.context != 0 {
                // SAFETY: the notification thread has joined and no callback
                // can access this allocation anymore; it was created with
                // Box::into_raw in start().
                unsafe { drop(Box::from_raw(self.context as *mut CallbackState)) };
                self.context = 0;
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_starts_and_drops_without_blocking() {
        let started = std::time::Instant::now();
        let monitor = NativeNetworkMonitor::start(|| {});
        assert_eq!(monitor.event_count(), 0);
        drop(monitor);
        // The test binary lives in Cargo's large target/debug/deps directory;
        // CoreFoundation's bundle scan for CLI test executables can take a few
        // seconds there. The app bundle path is tiny; what matters here is
        // that Drop joins and never hangs.
        assert!(started.elapsed() < std::time::Duration::from_secs(15));
    }
}
