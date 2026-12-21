//! Tauri owns the WebView and its IPC identity. Only the WKWebView moves into
//! the non-activating panel to keep the foreground application in its Space.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::time::{Instant, SystemTime};

use objc2::{define_class, msg_send, rc::Retained, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationDidResignActiveNotification, NSBackingStoreType,
    NSColor, NSEvent, NSPanel, NSRunningApplication, NSScreen, NSStatusWindowLevel, NSWindow,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSObjectNSDelayedPerforming, NSPoint, NSRect,
};
use tauri::{AppHandle, Emitter, EventTarget, WebviewWindow, WebviewWindowBuilder, Wry};

use super::{PanelState, PANEL_LABEL};
use crate::clipboard::layout::{PanelLayout, GRID_GAP};

thread_local! {
    static TOGGLES: RefCell<VecDeque<Toggle>> = const { RefCell::new(VecDeque::new()) };
    static PANEL: RefCell<Option<Retained<ClipboardPanel>>> = const { RefCell::new(None) };
}

struct PanelIvars {
    app: AppHandle,
    awaiting_deactivation: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSPanel))]
    #[name = "MuxLayerClipboardPanel"]
    #[ivars = PanelIvars]
    struct ClipboardPanel;

    impl ClipboardPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool { true }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool { false }

        #[unsafe(method(becomeKeyWindow))]
        fn become_key(&self) {
            // SAFETY: forward the AppKit notification to the superclass first.
            unsafe { let _: () = msg_send![super(self), becomeKeyWindow]; }
            note_outcome("key");
            self.notify("tauri://focus");
        }

        #[unsafe(method(muxShowAfterDeactivation:))]
        fn show_after_deactivation(&self, _event: &NSNotification) {
            self.cancel_deferred_show();
            self.makeKeyAndOrderFront(None);
        }

        #[unsafe(method(resignKeyWindow))]
        fn resign_key(&self) {
            unsafe { let _: () = msg_send![super(self), resignKeyWindow]; }
            // Keep WebKit's cards painted until the native dismissal finishes.
            if self.ignoresMouseEvents() { return; }
            // orderOut can itself resign key. Check after AppKit finishes the change.
            unsafe {
                self.performSelector_withObject_afterDelay(
                    objc2::sel!(muxHideIfInactive:), None, 0.0
                );
            }
        }

        #[unsafe(method(muxHideIfInactive:))]
        fn hide_if_inactive(&self, _sender: Option<&objc2::runtime::AnyObject>) {
            if self.isKeyWindow() || self.ignoresMouseEvents() { return; }
            // AppKit can order the panel out between resignKeyWindow and this
            // callback. WebKit still needs the blur to end its open session.
            if !self.isVisible() {
                note_outcome("ordered-out");
                self.notify("tauri://blur");
                super::schedule_reclaim(&self.ivars().app);
                return;
            }
            note_outcome("lost-key");
            if let Err(e) = super::hide_panel_if_not_pinned(&self.ivars().app) {
                eprintln!("[clipboard] blur: {e}");
            }
            if self.isVisible() && !self.ignoresMouseEvents() {
                self.notify("tauri://blur");
            }
        }
    }
);

impl ClipboardPanel {
    fn cancel_deferred_show(&self) {
        if !self.ivars().awaiting_deactivation.replace(false) {
            return;
        }
        unsafe {
            NSNotificationCenter::defaultCenter().removeObserver_name_object(
                self,
                Some(NSApplicationDidResignActiveNotification),
                None,
            );
        }
    }

    fn notify(&self, event: &str) {
        if let Err(e) = self
            .ivars()
            .app
            .emit_to(EventTarget::window(PANEL_LABEL), event, ())
        {
            eprintln!("[clipboard] {event}: {e}");
        }
    }
}

fn current() -> Result<Retained<ClipboardPanel>, String> {
    PANEL
        .with_borrow(Clone::clone)
        .ok_or_else(|| "clipboard panel unavailable".into())
}

fn host(win: &WebviewWindow) -> Result<Retained<NSWindow>, String> {
    MainThreadMarker::new().ok_or("clipboard window requires main thread")?;
    let ptr = win.ns_window().map_err(|e| e.to_string())?;
    // SAFETY: Tauri owns this live NSWindow; retain it for the view transfer.
    unsafe { Retained::retain(ptr.cast::<NSWindow>()) }.ok_or("clipboard host unavailable".into())
}

extern "C" {
    fn mux_clipboard_front_window(pid: i32, bounds: *mut NSRect) -> i32;
    fn mux_clipboard_cancel_dismissal(panel: *const NSPanel);
    fn mux_clipboard_dismiss(panel: *const NSPanel, did_hide: extern "C" fn(&ClipboardPanel));
    fn mux_clipboard_install_launch_view(
        panel: *const NSPanel,
        columns: usize,
        rows: usize,
        row_height: f64,
        gap: f64,
        cold: bool,
    );
}

pub(super) fn build_panel(
    app: &AppHandle,
    builder: WebviewWindowBuilder<'_, Wry, AppHandle>,
    layout: PanelLayout,
    cold: bool,
    screen: Screen,
) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("clipboard window requires main thread")?;
    let mut frame = screen.frame;
    frame.size.height = layout.height;
    let alloc = ClipboardPanel::alloc(mtm).set_ivars(PanelIvars {
        app: app.clone(),
        awaiting_deactivation: Cell::new(false),
    });
    // SAFETY: use NSPanel's designated initializer and retain ownership on close.
    let panel: Retained<ClipboardPanel> = unsafe {
        msg_send![super(alloc), initWithContentRect: frame,
            styleMask: NSWindowStyleMask::NonactivatingPanel,
            backing: NSBackingStoreType::Buffered,
            defer: false]
    };
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(false);
    panel.setHidesOnDeactivate(false);
    panel.setLevel(NSStatusWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    panel.setMovable(false);
    panel.setAcceptsMouseMovedEvents(true);
    let mut builder = builder.accept_first_mouse(true);
    // Both paths use the layer-backed container, but only cold opens show
    // a placeholder before WebKit starts.
    unsafe {
        mux_clipboard_install_launch_view(
            &**panel,
            layout.columns as usize,
            layout.visible_rows as usize,
            layout.row_height,
            GRID_GAP,
            cold,
        );
    }
    if cold {
        builder = builder.initialization_script("window.__MUX_CLIPBOARD_SLIDE__ = true;");
    }
    let win = builder.build().map_err(|e| {
        panel.close();
        e.to_string()
    })?;
    if let Err(e) = attach(&win, &panel) {
        panel.close();
        win.destroy().map_err(|cleanup| format!("{e}: {cleanup}"))?;
        return Err(e);
    }
    PANEL.set(Some(panel));
    Ok(())
}

fn attach(win: &WebviewWindow, panel: &ClipboardPanel) -> Result<(), String> {
    let host = host(win)?;
    let view = host
        .contentView()
        .and_then(|root| root.subviews().firstObject())
        .ok_or("clipboard WebView unavailable")?;
    // Keep Wry's parent view on the host for Tao window-handle queries.
    let root = panel
        .contentView()
        .ok_or("clipboard panel content unavailable")?;
    view.removeFromSuperview();
    view.setFrame(root.bounds());
    root.addSubview(&view);
    panel.setInitialFirstResponder(Some(&view));
    panel.makeFirstResponder(Some(&view));
    Ok(())
}

pub(super) fn detach(win: &WebviewWindow) -> Result<(), String> {
    let host = host(win)?;
    TOGGLES.with_borrow_mut(VecDeque::clear);
    if let Some(panel) = PANEL.take() {
        panel.cancel_deferred_show();
        unsafe { mux_clipboard_cancel_dismissal(&**panel) };
        panel.orderOut(None);
        let view = panel
            .initialFirstResponder()
            .ok_or("clipboard WebView unavailable")?;
        view.removeFromSuperview();
        host.contentView()
            .ok_or("clipboard content unavailable")?
            .addSubview(&view);
        panel.close();
    }
    Ok(())
}

pub(super) fn state() -> Result<PanelState, String> {
    let panel = current()?;
    Ok(PanelState {
        visible: panel.isVisible() && !panel.ignoresMouseEvents(),
        focused: panel.isKeyWindow(),
    })
}

pub(super) fn toggle_destination(pid: Option<i32>) -> Result<(Screen, bool), String> {
    let started = Instant::now();
    let panel = PANEL.with_borrow(Clone::clone);
    // A non-activating panel can itself be reported as the frontmost app.
    // Moving the pointer alone must not redirect the next toggle.
    let screen = if pid.is_none()
        && panel
            .as_ref()
            .is_some_and(|p| p.isKeyWindow() && p.isOnActiveSpace())
    {
        panel_screen()?
    } else {
        target_screen(pid)?
    };
    let before = panel
        .map(|p| PanelSnapshot {
            visible: p.isVisible(),
            dismissing: p.ignoresMouseEvents(),
            active_space: p.isOnActiveSpace(),
            key: p.isKeyWindow(),
            on_target: p.screen().is_some_and(|s| s.frame() == screen.frame),
            opening: p.ivars().awaiting_deactivation.get(),
        })
        .unwrap_or_default();
    let hide = before.should_hide();
    TOGGLES.with_borrow_mut(|history| {
        if history.len() == 100 {
            history.pop_front();
        }
        history.push_back(Toggle {
            time: SystemTime::now(),
            pid,
            screen,
            before,
            lookup_us: started.elapsed().as_micros(),
            outcome: if hide { "hide" } else { "show" },
        });
    });
    Ok((screen, hide))
}

// Only native metadata, formatted on demand. No clipboard data or window titles.
struct Toggle {
    time: SystemTime,
    pid: Option<i32>,
    screen: Screen,
    before: PanelSnapshot,
    lookup_us: u128,
    outcome: &'static str,
}

fn note_outcome(outcome: &'static str) {
    TOGGLES.with_borrow_mut(|history| {
        if let Some(last) = history.back_mut() {
            last.outcome = outcome;
        }
    });
}

pub fn panel_diagnostics() -> Vec<String> {
    TOGGLES.with_borrow(|history| {
        history
            .iter()
            .map(|t| {
                let ms = t
                    .time
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis();
                let action = if t.before.should_hide() {
                    "hide"
                } else {
                    "show"
                };
                format!(
                    "{ms} pid={:?} source={} screen={:?} lookup_us={} before={:?} {action} -> {}",
                    t.pid,
                    t.screen.source,
                    t.screen.logical(),
                    t.lookup_us,
                    t.before,
                    t.outcome
                )
            })
            .collect()
    })
}

pub(super) fn show(rebuilt: bool) -> Result<(), String> {
    // Wry activates its application while creating a WebView. Give focus back
    // before ordering the panel, but only on a cold open from another app.
    let panel = current()?;
    if panel.ignoresMouseEvents() {
        unsafe { mux_clipboard_cancel_dismissal(&**panel) };
        panel.notify("tauri://blur");
    }
    let previous = rebuilt
        .then(super::paste_session::armed_target)
        .flatten()
        .and_then(|target| {
            NSRunningApplication::runningApplicationWithProcessIdentifier(target.pid)
        });
    if let Some(app) = previous.filter(|app| !app.isActive()) {
        // Wait for the actual AppKit handoff. Showing during it causes the
        // new panel to immediately resign key and hide.
        note_outcome("awaiting-deactivation");
        panel.ivars().awaiting_deactivation.set(true);
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &panel,
                objc2::sel!(muxShowAfterDeactivation:),
                Some(NSApplicationDidResignActiveNotification),
                None,
            );
        }
        if !app.activateWithOptions(NSApplicationActivationOptions::empty()) {
            hide()?;
            return Err("clipboard could not restore foreground app".into());
        }
        return Ok(());
    }
    panel.makeKeyAndOrderFront(None);
    Ok(())
}

pub(super) fn hide() -> Result<(), String> {
    extern "C" fn did_hide(panel: &ClipboardPanel) {
        note_outcome("hidden");
        panel.notify("tauri://blur");
    }
    let panel = current()?;
    panel.cancel_deferred_show();
    // The completion block retains this panel through the main-thread callback.
    unsafe { mux_clipboard_dismiss(&**panel, did_hide) };
    Ok(())
}

pub(super) fn resize(
    prefs: &super::ClipboardSettings,
    visible_items: u32,
    screen: Screen,
) -> Result<(), String> {
    let panel = current()?;
    let mut frame = screen.frame;
    frame.size.height = super::compute_panel_layout(
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
        prefs,
        visible_items,
    )
    .height;
    if panel.frame() != frame {
        panel.setFrame_display(frame, true);
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct Screen {
    frame: NSRect,
    primary_top: f64,
    source: &'static str,
}

impl Screen {
    // The Tauri host uses a top-left origin. NSPanel uses AppKit points.
    pub(super) fn logical(self) -> (f64, f64, f64, f64) {
        let r = self.frame;
        (
            r.origin.x,
            self.primary_top - r.max().y,
            r.size.width,
            r.size.height,
        )
    }
}

pub(super) fn target_screen(pid: Option<i32>) -> Result<Screen, String> {
    let mtm = MainThreadMarker::new().ok_or("clipboard window requires main thread")?;
    let screens = NSScreen::screens(mtm);
    let primary = screens
        .firstObject()
        .ok_or("clipboard screen unavailable")?
        .frame();
    let primary_top = primary.max().y;
    if screens.len() == 1 {
        return Ok(Screen {
            frame: primary,
            primary_top,
            source: "single",
        });
    }
    let frames: Vec<_> = screens.iter().map(|s| s.frame()).collect();
    let mut status = 0;
    let (frame, source) = choose_screen(&frames, NSEvent::mouseLocation(), || {
        let mut bounds = NSRect::default();
        // SAFETY: the native lookup only writes to bounds before returning.
        status = unsafe { mux_clipboard_front_window(pid?, &mut bounds) };
        (status == 1).then_some(bounds)
    })
    .ok_or("clipboard screen unavailable")?;
    let source = if status < 0 { "timeout" } else { source };
    Ok(Screen {
        frame,
        primary_top,
        source,
    })
}

// Layout refresh and height dragging follow the panel, never a moving pointer.
pub(super) fn panel_screen() -> Result<Screen, String> {
    let Some(panel) = PANEL.with_borrow(Clone::clone) else {
        return target_screen(None); // Settings preview before prewarming.
    };
    let frame = panel
        .screen()
        .ok_or("clipboard screen unavailable")?
        .frame();
    let primary = NSScreen::screens(panel.mtm())
        .firstObject()
        .ok_or("clipboard screen unavailable")?;
    Ok(Screen {
        frame,
        primary_top: primary.frame().max().y,
        source: "panel",
    })
}

#[derive(Default, Debug, Clone, Copy)]
struct PanelSnapshot {
    visible: bool,
    dismissing: bool,
    active_space: bool,
    key: bool,
    on_target: bool,
    opening: bool,
}

impl PanelSnapshot {
    fn should_hide(self) -> bool {
        self.opening
            || (self.visible && !self.dismissing && self.active_space && self.key && self.on_target)
    }
}

fn choose_screen(
    frames: &[NSRect],
    p: NSPoint,
    foreground: impl FnOnce() -> Option<NSRect>,
) -> Option<(NSRect, &'static str)> {
    let primary = *frames.first()?;
    if frames.len() == 1 {
        return Some((primary, "single"));
    }
    if let Some(mut window) = foreground() {
        // Quartz reports top-left coordinates, already in points even on Retina.
        window.origin.y = primary.max().y - window.max().y;
        let mut best = None;
        let mut largest = 0.;
        for &frame in frames {
            let width = frame.max().x.min(window.max().x) - frame.min().x.max(window.min().x);
            let height = frame.max().y.min(window.max().y) - frame.min().y.max(window.min().y);
            let area = width.max(0.) * height.max(0.);
            if area > largest {
                best = Some(frame);
                largest = area;
            }
        }
        if let Some(frame) = best {
            return Some((frame, "window"));
        }
    }
    frames
        .iter()
        .find(|r| {
            (r.origin.x..r.origin.x + r.size.width).contains(&p.x)
                && (r.origin.y..r.origin.y + r.size.height).contains(&p.y)
        })
        .map(|&r| (r, "cursor"))
        .or(Some((primary, "primary")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSSize;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    #[test]
    fn foreground_window_beats_cursor_on_another_display() {
        let primary = rect(0., 0., 2560., 1440.);
        let left = rect(-1512., 0., 1512., 982.);
        let above = rect(0., 1440., 1920., 1080.);
        let screens = [primary, left, above];
        let cursor = NSPoint::new(151., 384.);
        // WindowServer uses points from the primary display's upper left.
        for (window, expected) in [
            (rect(-1146., 710., 780., 520.), left),
            (rect(-600., 500., 900., 500.), left),
            (rect(124., -890., 800., 500.), above),
        ] {
            assert_eq!(
                choose_screen(&screens, cursor, || Some(window)),
                Some((expected, "window"))
            );
        }
    }

    #[test]
    fn single_screen_skips_window_lookup_and_missing_window_uses_cursor() {
        let primary = rect(0., 0., 1280., 800.);
        let left = rect(-1280., 0., 1280., 800.);
        let cursor = NSPoint::new(-10., 400.);
        assert_eq!(
            choose_screen(&[primary], cursor, || panic!()),
            Some((primary, "single"))
        );
        for window in [None, Some(rect(3000., 0., 100., 100.))] {
            assert_eq!(
                choose_screen(&[primary, left], cursor, || window),
                Some((left, "cursor"))
            );
        }
        assert_eq!(
            choose_screen(&[primary, left], NSPoint::new(0., -1.), || None),
            Some((primary, "primary"))
        );
    }

    #[test]
    fn toggle_only_hides_the_active_key_panel_at_the_destination() {
        let active = PanelSnapshot {
            visible: true,
            key: true,
            on_target: true,
            active_space: true,
            ..Default::default()
        };
        assert!(active.should_hide());
        for panel in [
            PanelSnapshot {
                key: false,
                ..active
            },
            PanelSnapshot {
                on_target: false,
                ..active
            },
            PanelSnapshot {
                active_space: false,
                ..active
            },
            PanelSnapshot {
                dismissing: true,
                ..active
            },
            PanelSnapshot::default(),
        ] {
            assert!(!panel.should_hide(), "{panel:?}");
        }
    }

    #[test]
    fn a_second_toggle_cancels_pending_activation() {
        assert!(PanelSnapshot {
            opening: true,
            ..Default::default()
        }
        .should_hide());
    }
}
