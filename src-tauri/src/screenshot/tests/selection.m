// Compile with macos.m, AppKit, CoreGraphics and ScreenCaptureKit. No screen recording needed.
#import <AppKit/AppKit.h>
#import <mach/mach.h>
@interface TestCanvas : NSView
- (instancetype)initWithFrame:(NSRect)frame image:(NSImage *)image options:(NSDictionary *)options;
- (NSBitmapImageRep *)result;
- (void)tool:(NSString *)name;
- (NSRect)bar;
- (BOOL)clickBar:(NSPoint)point;
@property(readonly) NSString *active;
@property NSRect selection;
@end
static void drag(TestCanvas *view, NSPoint a, NSPoint b) {
    for (NSNumber *type in @[@(NSEventTypeLeftMouseDown), @(NSEventTypeLeftMouseDragged), @(NSEventTypeLeftMouseUp)]) {
        NSEvent *event = [NSEvent mouseEventWithType:type.integerValue
            location:type.integerValue==NSEventTypeLeftMouseDown?a:b modifierFlags:0 timestamp:0
            windowNumber:0 context:nil eventNumber:0 clickCount:1 pressure:1];
        if (event.type==NSEventTypeLeftMouseDown) [view mouseDown:event];
        else if (event.type==NSEventTypeLeftMouseDragged) [view mouseDragged:event];
        else [view mouseUp:event];
    }
}
static uint64_t footprint(void) {
    task_vm_info_data_t info;
    mach_msg_type_number_t n=TASK_VM_INFO_COUNT;
    assert(task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &n)==KERN_SUCCESS);
    return info.phys_footprint;
}
int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        Class canvas=NSClassFromString(@"MuxShotCanvas");
        if (!canvas) { fprintf(stderr,"No native selection canvas registered\n"); return 1; }
        NSBitmapImageRep *pixels=[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nil pixelsWide:3024 pixelsHigh:1964
            bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bytesPerRow:0 bitsPerPixel:32];
        memset(pixels.bitmapData,255,pixels.bytesPerRow*pixels.pixelsHigh);
        NSImage *image=[[NSImage alloc] initWithSize:NSMakeSize(1512,982)];
        [image addRepresentation:pixels];
        NSRect frame=NSMakeRect(0,0,1512,982);
        for (int i=0; i<=200; i++) {
            __weak TestCanvas *weak;
            @autoreleasepool {
                TestCanvas *view=[[canvas alloc] initWithFrame:frame image:image options:@{}];
                weak=view;
                drag(view,NSMakePoint(700,600),NSMakePoint(100,200));
                assert(NSEqualRects(view.selection,NSMakeRect(100,200,600,400)));
                if (i==0) {
                    NSRect bar=view.bar;
                    NSBitmapImageRep *paint=[view bitmapImageRepForCachingDisplayInRect:bar];
                    [view cacheDisplayInRect:bar toBitmapImageRep:paint];
                    NSColor *surface=[paint colorAtX:paint.pixelsWide/2 y:paint.pixelsHigh/10];
                    assert(surface.redComponent>.85 && surface.greenComponent>.85);
                    CGFloat step=(NSWidth(bar)-12)/13;
                    NSPoint mosaic=NSMakePoint(NSMinX(bar)+6+step*4.5,NSMidY(bar));
                    assert([view clickBar:mosaic] && [view.active isEqual:@"mosaic"]);
                    assert([view clickBar:mosaic] && !view.active);
                }
                [view tool:@"solid"];
                drag(view,NSMakePoint(200,300),NSMakePoint(450,500));
                NSBitmapImageRep *result=[view result];
                assert(result.pixelsWide==1200 && result.pixelsHigh==800);
                assert([result colorAtX:400 y:400].greenComponent<0.9);
                [view tool:@"undo"];
                assert([[view result] colorAtX:400 y:400].greenComponent>0.99);
                [view tool:@"redo"];
                assert([[view result] colorAtX:400 y:400].greenComponent<0.9);
            }
            assert(!weak);
            if (i%50==0) printf("cycles %d footprint %.2f MiB\n",i,footprint()/1048576.);
        }
    }
}
