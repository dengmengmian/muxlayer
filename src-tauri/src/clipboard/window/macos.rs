//! Tauri owns the WebView and its IPC identity. Only the WKWebView moves into
//! the non-activating panel to keep the foreground application in its Space.
use std::cell::RefCell;

use objc2::{define_class, msg_send, rc::Retained, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationDidResignActiveNotification, NSBackingStoreType,
    NSColor, NSEvent, NSPanel, NSRunningApplication, NSScreen, NSStatusWindowLevel, NSWindow,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectNSDelayedPerforming};
use tauri::{AppHandle, Emitter, EventTarget, WebviewWindow, WebviewWindowBuilder, Wry};

use super::{PanelState, PANEL_LABEL};
use crate::clipboard::layout::{PanelLayout, GRID_GAP};

thread_local! {
    static PANEL: RefCell<Option<Retained<ClipboardPanel>>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSPanel))]
    #[name = "MuxLayerClipboardPanel"]
    #[ivars = AppHandle]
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
            if self.isVisible() && !self.isKeyWindow() && !self.ignoresMouseEvents() {
                if let Err(e) = super::hide_panel_if_not_pinned(self.ivars()) {
                    eprintln!("[clipboard] blur: {e}");
                }
                if self.isVisible() && !self.ignoresMouseEvents() {
                    self.notify("tauri://blur");
                }
            }
        }
    }
);

impl ClipboardPanel {
    fn cancel_deferred_show(&self) {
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
) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("clipboard window requires main thread")?;
    let mut frame = screen_at_cursor(mtm)
        .ok_or("clipboard screen unavailable")?
        .frame();
    frame.size.height = layout.height;
    let alloc = ClipboardPanel::alloc(mtm).set_ivars(app.clone());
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

pub(super) fn should_hide() -> Result<bool, String> {
    let panel = current()?;
    Ok(panel.isVisible() && !panel.ignoresMouseEvents() && panel.isOnActiveSpace())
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
    dragging: bool,
) -> Result<(), String> {
    let panel = current()?;
    // The hidden Tauri host may be on a different display. During a drag,
    // use the panel's display even if the pointer crosses a screen boundary.
    let screen = if dragging {
        panel.screen()
    } else {
        screen_at_cursor(panel.mtm())
    }
    .ok_or("clipboard screen unavailable")?;
    let mut frame = screen.frame();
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

fn screen_at_cursor(mtm: MainThreadMarker) -> Option<Retained<NSScreen>> {
    // AppKit coordinates are already in points with a bottom-left origin.
    let p = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    screens
        .iter()
        .find(|s| {
            let r = s.frame();
            (r.origin.x..r.origin.x + r.size.width).contains(&p.x)
                && (r.origin.y..r.origin.y + r.size.height).contains(&p.y)
        })
        .or_else(|| screens.firstObject())
}
