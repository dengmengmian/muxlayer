// Run in a temporary .app. No real TCC request, visible window, or system pasteboard.
#import <AppKit/AppKit.h>
static BOOL granted;
static NSUInteger settingsOpens;
static NSURL *dragged;
static __weak NSPanel *shown;
static bool requestAccess(void) { return granted; }
#define CGPreflightScreenCaptureAccess requestAccess
#define CGRequestScreenCaptureAccess requestAccess
@interface NSWorkspace (TestSettings)
- (BOOL)testSettingsOpenURL:(NSURL *)url;
@end
static NSUInteger alerts;
static NSRect settingsFrame;
@interface TestCaptureAlert : NSAlert
@end
@implementation TestCaptureAlert
- (NSModalResponse)runModal { alerts++; return NSAlertFirstButtonReturn; }
@end
@interface TestSystemSettings : NSObject
@end
@implementation TestSystemSettings
- (NSString *)bundleIdentifier { return @"com.apple.systempreferences"; }
@end
@implementation NSRunningApplication (TestSettings)
+ (NSArray *)testAppsWithIdentifier:(NSString *)name {
    return [name isEqual:@"com.apple.systempreferences"]?@[NSRunningApplication.currentApplication]:@[];
}
@end
static CFArrayRef testWindows(CGWindowListOption option,CGWindowID relative) {
    NSRect r=settingsFrame;
    if (NSIsEmptyRect(r)) return CFBridgingRetain(@[]);
    r.origin.y=NSHeight(NSScreen.screens.firstObject.frame)-NSMaxY(r);
    return CFBridgingRetain(@[@{(id)kCGWindowLayer:@0,(id)kCGWindowAlpha:@1,
        (id)kCGWindowOwnerPID:@(NSProcessInfo.processInfo.processIdentifier),
        (id)kCGWindowBounds:CFBridgingRelease(CGRectCreateDictionaryRepresentation(r))}]);
}
#define CGWindowListCopyWindowInfo testWindows
#define runningApplicationsWithBundleIdentifier testAppsWithIdentifier
#define NSAlert TestCaptureAlert
#define openURL testSettingsOpenURL
#import "../macos.m"
#undef openURL
#undef NSAlert
#undef runningApplicationsWithBundleIdentifier
#undef CGWindowListCopyWindowInfo
#undef assert
#define assert(condition) do { if (!(condition)) { fprintf(stderr,"Failed at %d: %s\n",__LINE__,#condition); exit(1); } } while(0)

@implementation NSWorkspace (TestSettings)
- (BOOL)testSettingsOpenURL:(NSURL *)url {
    assert([url.absoluteString hasSuffix:@"Privacy_ScreenCapture"]);
    settingsOpens++;
    return YES;
}
@end
@implementation NSPanel (TestPresentation)
- (void)orderFrontRegardless { shown=self; }
@end
@implementation NSView (TestDrag)
- (NSDraggingSession *)beginDraggingSessionWithItems:(NSArray<NSDraggingItem *> *)items
    event:(NSEvent *)event source:(id<NSDraggingSource>)source {
    assert(items.count==1);
    NSDraggingSession *session=nil;
    assert([source draggingSession:session sourceOperationMaskForDraggingContext:NSDraggingContextOutsideApplication]==NSDragOperationCopy);
    dragged=(NSURL *)items.firstObject.item;
    return nil;
}
@end

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSRect screen=NSScreen.mainScreen.visibleFrame;
        settingsFrame=NSMakeRect(NSMidX(screen)-260,NSMinY(screen)+270,520,320);
        mux_shot_permission();
        assert(settingsOpens==1);
        assert(shown && !shown.hidesOnDeactivate && shown.level>=NSFloatingWindowLevel);
        BOOL noFocus=!shown.canBecomeKeyWindow && !shown.canBecomeMainWindow;
        BOOL nearby=fabs(NSMidX(shown.frame)-NSMidX(settingsFrame))<2 &&
            NSMaxY(shown.frame)<NSMinY(settingsFrame) && NSMaxY(shown.frame)>=NSMinY(settingsFrame)-18;
        if (!noFocus) fprintf(stderr,"Guide can steal keyboard focus\n");
        if (!nearby) fprintf(stderr,"Guide not adjacent to System Settings\n");
        NSPanel *first=shown;
        mux_shot_permission();
        assert(shown==first);
        NSView *row=nil;
        for (NSView *v in first.contentView.subviews)
            if ([v conformsToProtocol:@protocol(NSDraggingSource)]) row=v;
        assert(row);
        NSBitmapImageRep *icon=[row bitmapImageRepForCachingDisplayInRect:row.bounds];
        [row cacheDisplayInRect:row.bounds toBitmapImageRep:icon];
        CGFloat scale=icon.pixelsWide/NSWidth(row.bounds);
        int blue=0;
        for (int x=12;x<48;x++) for (int y=10;y<46;y++) {
            NSColor *pixel=[icon colorAtX:x*scale y:y*scale];
            if (pixel.blueComponent-pixel.redComponent>.35) blue++;
        }
        assert(blue>30);
        NSEvent *event=[NSEvent mouseEventWithType:NSEventTypeLeftMouseDragged
            location:NSMakePoint(NSMidX(row.frame),NSMidY(row.frame)) modifierFlags:0 timestamp:0
            windowNumber:0 context:nil eventNumber:0 clickCount:1 pressure:1];
        [row mouseDragged:event];
        assert([dragged isEqual:NSBundle.mainBundle.bundleURL]);
        assert([dragged.pathExtension isEqual:@"app"]);
        NSPasteboard *board=[NSPasteboard pasteboardWithUniqueName];
        assert([board writeObjects:@[dragged]]);
        assert([board.types containsObject:NSPasteboardTypeFileURL]);
        [board releaseGlobally];
        NSButton *done=nil;
        for (NSView *v in first.contentView.subviews)
            if ([v isKindOfClass:NSButton.class] && [(NSButton *)v action]==@selector(performClose:))
                done=(NSButton *)v;
        assert(done);
        [done performClick:nil];
        assert(!permissionPanel);
        shown=nil;
        mux_shot_start("{}");
        assert(shown && shown!=first && !overlay && !pending);
        mux_shot_stop();
        assert(!permissionPanel);
        mux_shot_permission();
        granted=YES;
        [NSNotificationCenter.defaultCenter postNotificationName:NSApplicationDidBecomeActiveNotification object:NSApp];
        assert(!permissionPanel);
        shown=nil;
        NSUInteger opens=settingsOpens;
        mux_shot_permission();
        assert(!shown && settingsOpens==opens);
        // The preflight can still say yes after the user revoked access.
        if (@available(macOS 14,*)) {
            NSError *denied=[NSError errorWithDomain:SCStreamErrorDomain code:SCStreamErrorUserDeclined userInfo:nil];
            pending=YES;
            showShot(NULL,NSScreen.mainScreen,@{},generation,denied);
            if (alerts || !shown) fprintf(stderr,"Revoked access went to an alert instead of the guide\n");
            assert(!pending && !overlay && shown && alerts==0 && settingsOpens==opens+1);
            mux_shot_stop();
            NSError *other=[NSError errorWithDomain:SCStreamErrorDomain code:SCStreamErrorFailedToStart userInfo:nil];
            showShot(NULL,NSScreen.mainScreen,@{},generation,other);
            assert(alerts==1 && !permissionPanel);
            showShot(NULL,NSScreen.mainScreen,@{},generation-1,denied);
            assert(settingsOpens==opens+1);
        }
        assert(noFocus && nearby);
        granted=NO;
        settingsFrame=NSMakeRect(NSMinX(screen)+24,NSMinY(screen)+24,400,NSHeight(screen)-48);
        mux_shot_permission();
        assert(NSContainsRect(screen,shown.frame) && NSMinX(shown.frame)>NSMaxX(settingsFrame));
        settingsFrame=NSOffsetRect(settingsFrame,NSWidth(screen)-448,0);
        [NSWorkspace.sharedWorkspace.notificationCenter postNotificationName:NSWorkspaceDidActivateApplicationNotification
            object:nil userInfo:@{NSWorkspaceApplicationKey:[TestSystemSettings new]}];
        assert(NSContainsRect(screen,shown.frame) && NSMaxX(shown.frame)<NSMinX(settingsFrame));
        for (NSView *v in shown.contentView.subviews)
            if ([v isKindOfClass:NSButton.class]) assert([(NSButton *)v refusesFirstResponder]);
        mux_shot_stop();

        // Secondary screen left of the primary, with negative desktop coordinates.
        NSRect external=NSMakeRect(-1440,-240,1440,840);
        NSRect settings=NSMakeRect(-1260,100,700,400);
        NSRect guide={guideOrigin(settings,external,first.frame.size),first.frame.size};
        assert(NSContainsRect(external,guide) && NSMaxY(guide)==NSMinY(settings)-12);
        guide.origin=guideOrigin(NSZeroRect,external,guide.size);
        assert(NSContainsRect(external,guide) && NSMidX(guide)==NSMidX(external));
    }
    return 0;
}
