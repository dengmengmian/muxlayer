#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <stdatomic.h>

// WebKit is a transparent child, so the placeholder and the real cards
// ride the same compositor animation.
@interface MuxClipboardLaunchView : NSView
@property(nonatomic) NSUInteger columns;
@property(nonatomic) NSUInteger rows;
@property(nonatomic) CGFloat rowHeight;
@property(nonatomic) CGFloat gap;
@property(nonatomic) BOOL loading;
@property(nonatomic) NSUInteger dismissal;
@end

@implementation MuxClipboardLaunchView
- (void)beginSlide {
    if (NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion) return;

    CABasicAnimation *slide = [CABasicAnimation animationWithKeyPath:@"transform.translation.y"];
    slide.fromValue = @(-NSHeight(self.bounds));
    slide.toValue = @0;
    // Match the warm slide in PanelApp so a rebuilt panel feels the same.
    slide.duration = 0.15;
    slide.timingFunction = [CAMediaTimingFunction functionWithControlPoints:0.25 :0.55 :0.32 :1];
    [self.layer addAnimation:slide forKey:@"clipboard-slide"];
}

- (void)endSlide {
    [self.layer removeAnimationForKey:@"clipboard-slide"];
    self.loading = NO;
    self.needsDisplay = YES;
}

- (void)drawRect:(NSRect)dirty {
    if (!self.loading) return;
    NSRect bounds = self.bounds;
    CGFloat width = NSWidth(bounds), height = NSHeight(bounds);
    // Extend below the screen so only the two top corners are rounded.
    NSRect shell = NSMakeRect(0, -24, width, height + 24);
    [[NSBezierPath bezierPathWithRoundedRect:shell xRadius:24 yRadius:24] addClip];
    // Includes Dark Aqua, Vibrant Dark and high-contrast dark appearances.
    BOOL dark = [self.effectiveAppearance.name containsString:@"Dark"];
    NSColor *base = dark ? [NSColor colorWithSRGBRed:0.11 green:0.12 blue:0.17 alpha:1]
                         : [NSColor colorWithSRGBRed:0.90 green:0.92 blue:0.97 alpha:1];
    [base setFill];
    NSRectFill(bounds);
    [[NSColor.whiteColor colorWithAlphaComponent:dark ? 0.08 : 0.65] setFill];
    CGFloat search = MIN(345, MAX(195, width * 0.22));
    [[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(21, height - 53, search, 37)
                                    xRadius:11 yRadius:11] fill];
    CGFloat card = (width - 42 - (self.columns - 1) * self.gap) / self.columns;
    for (NSUInteger row = 0; row < self.rows; row++) {
        CGFloat top = height - 70 - row * (self.rowHeight + self.gap);
        for (NSUInteger i = 0; i < self.columns; i++) {
            NSRect r = NSMakeRect(21 + i * (card + self.gap), top - self.rowHeight, card, self.rowHeight);
            [[NSBezierPath bezierPathWithRoundedRect:r xRadius:14 yRadius:14] fill];
        }
    }
}
@end

void mux_clipboard_install_launch_view(NSPanel *panel, NSUInteger columns, NSUInteger rows,
                                       CGFloat rowHeight, CGFloat gap, bool cold) {
    MuxClipboardLaunchView *root = [[MuxClipboardLaunchView alloc] initWithFrame:panel.contentView.bounds];
    root.columns = columns;
    root.rows = rows;
    root.rowHeight = rowHeight;
    root.gap = gap;
    root.loading = cold;
    root.wantsLayer = YES;
    panel.contentView = root;
    if (!cold) return;
    [root beginSlide];
    [panel orderFrontRegardless];
    [panel displayIfNeeded];
    [CATransaction flush];
}

void mux_clipboard_cancel_dismissal(NSPanel *panel) {
    MuxClipboardLaunchView *root = (MuxClipboardLaunchView *)panel.contentView;
    root.dismissal++;
    panel.ignoresMouseEvents = NO;
    [root endSlide];
}

void mux_clipboard_dismiss(NSPanel *panel, void (*didHide)(NSPanel *)) {
    MuxClipboardLaunchView *root = (MuxClipboardLaunchView *)panel.contentView;
    if (!panel.visible || panel.ignoresMouseEvents) return;
    panel.ignoresMouseEvents = YES;
    BOOL animated = panel.onActiveSpace && !NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
    CGFloat y = root.layer.presentationLayer.transform.m42;
    // Release AppKit's non-activating key focus immediately, including before
    // automatic paste. The remaining slide is purely visual and click-through.
    if (panel.keyWindow) {
        [panel orderOut:nil];
        if (animated) [panel orderFrontRegardless];
    }
    NSUInteger dismissal = ++root.dismissal;
    void (^finish)(void) = ^{
        if (root.dismissal != dismissal) return;
        [panel orderOut:nil];
        mux_clipboard_cancel_dismissal(panel);
        didHide(panel);
    };
    if (!animated) {
        finish();
        return;
    }
    CABasicAnimation *slide = [CABasicAnimation animationWithKeyPath:@"transform.translation.y"];
    slide.fromValue = @(y);
    slide.toValue = @(-NSHeight(root.bounds));
    slide.duration = 0.22;
    slide.timingFunction = [CAMediaTimingFunction functionWithControlPoints:0.32 :0 :0.42 :1];
    slide.fillMode = kCAFillModeForwards;
    slide.removedOnCompletion = NO;
    [CATransaction begin];
    [CATransaction setCompletionBlock:finish];
    [root.layer addAnimation:slide forKey:@"clipboard-slide"];
    [CATransaction commit];
}

// Only queried on a multi-display toggle. WindowServer orders on-screen
// windows front to back. Do not request accessibility access or read titles.
static CGRect frontWindowBounds(pid_t pid) {
    NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    for (NSDictionary *window in windows) {
        if ([window[(__bridge NSString *)kCGWindowOwnerPID] intValue] != pid ||
            [window[(__bridge NSString *)kCGWindowLayer] intValue] != kCGNormalWindowLevel ||
            [window[(__bridge NSString *)kCGWindowAlpha] doubleValue] <= 0) continue;
        CGRect bounds;
        NSDictionary *value = window[(__bridge NSString *)kCGWindowBounds];
        if (value && CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)value, &bounds)
            && !CGRectIsEmpty(bounds)) return bounds;
    }
    return CGRectNull;
}

// Never queue lookups behind a slow WindowServer. A late result cannot move
// the panel or access the caller's stack. -1 = unavailable, 0 = no window.
int mux_clipboard_front_window(pid_t pid, CGRect *bounds) {
    static atomic_flag busy = ATOMIC_FLAG_INIT;
    if (atomic_flag_test_and_set(&busy)) return -1;
    dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, 4 * NSEC_PER_MSEC);
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    __block CGRect result;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INTERACTIVE, 0), ^{
        @autoreleasepool {
            result = frontWindowBounds(pid);
        }
        atomic_flag_clear(&busy);
        dispatch_semaphore_signal(done);
    });
    if (dispatch_semaphore_wait(done, deadline)) return -1;
    if (CGRectIsNull(result)) return 0;
    *bounds = result;
    return 1;
}
