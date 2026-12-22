// Exercise the real AppKit window teardown without capturing the user's desktop.
#import "../macos.m"
#import <mach/mach.h>
#import <QuartzCore/QuartzCore.h>

// Exercise showShot itself, but never put a window on the user's screen.
static BOOL readyBeforeShow;
@implementation MuxShotPanel (HiddenTest)
- (void)makeKeyAndOrderFront:(id)sender {
    NSView *canvas=self.contentView.subviews.firstObject;
    readyBeforeShow=self.animationBehavior==NSWindowAnimationBehaviorNone &&
        NSEqualRects(self.frame,NSScreen.mainScreen.frame) &&
        NSEqualRects(background.frame,self.contentView.bounds) &&
        background.contents && !canvas.layer.needsDisplay && !canvas.needsDisplay;
    fprintf(stderr,"Before show: animation=%ld, aligned=%d, needs paint=%d\n",
        (long)self.animationBehavior,NSEqualRects(self.frame,NSScreen.mainScreen.frame),
        canvas.layer.needsDisplay||canvas.needsDisplay);
}
@end

static BOOL released;
static void releaseFrame(void *info, const void *bytes, size_t size) {
    free((void *)bytes);
    released=YES;
}

static void cancelBeforeDisplay(void) {
    @autoreleasepool {
        size_t size=1024*768*4;
        CGDataProviderRef provider=CGDataProviderCreateWithData(NULL,calloc(1,size),size,releaseFrame);
        CGColorSpaceRef space=CGColorSpaceCreateDeviceRGB();
        CGImageRef frame=CGImageCreate(1024,768,8,32,4096,space,
            (CGBitmapInfo)kCGImageAlphaPremultipliedLast,provider,NULL,NO,kCGRenderingIntentDefault);
        CGDataProviderRelease(provider);
        CGColorSpaceRelease(space);
        showShot(frame,NSScreen.mainScreen,@{},generation,nil);
        CGImageRelease(frame);
        assert(overlay && !released);
        mux_shot_stop();
    }
    [CATransaction flush];
}

static double memory(void) {
    task_vm_info_data_t info;
    mach_msg_type_number_t count=TASK_VM_INFO_COUNT;
    assert(task_info(mach_task_self(),TASK_VM_INFO,(task_info_t)&info,&count)==KERN_SUCCESS);
    return info.phys_footprint/1048576.;
}

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        cancelBeforeDisplay();
        if (!readyBeforeShow) { fprintf(stderr,"Overlay not ready at first presentation\n"); return 1; }
        if (!released) { fprintf(stderr,"Frozen pixels retained after cancel\n"); return 1; }
        for(int i=0;i<20;i++){
            __weak NSImage *source;
            @autoreleasepool {
                NSRect frame=NSMakeRect(0,0,1512,982);
                CGColorSpaceRef space=CGColorSpaceCreateDeviceRGB();
                CGContextRef ctx=CGBitmapContextCreate(NULL,3024,1964,8,0,space,(CGBitmapInfo)kCGImageAlphaPremultipliedLast);
                CGContextSetRGBFillColor(ctx,0.3,0.6,0.9,1);
                CGContextFillRect(ctx,CGRectMake(0,0,3024,1964));
                CGImageRef cg=CGBitmapContextCreateImage(ctx);
                CGContextRelease(ctx);
                CGColorSpaceRelease(space);
                NSImage *image=[[NSImage alloc] initWithCGImage:cg size:frame.size];
                CGImageRelease(cg);
                source=image;
                overlay=panel(frame);
                MuxShotCanvas *view=[[MuxShotCanvas alloc] initWithFrame:frame image:image options:@{}];
                NSColor *sample=[view sampleAtX:300 y:400];
                assert(sample && sample.blueComponent>sample.greenComponent && sample.greenComponent>sample.redComponent);
                overlay.contentView=view;
                [overlay makeFirstResponder:view];
                view.selection=NSMakeRect(100,100,600,400);
                [view tool:@"rect"];
                NSBitmapImageRep *paint=[view bitmapImageRepForCachingDisplayInRect:view.bounds];
                [view cacheDisplayInRect:view.bounds toBitmapImageRep:paint];
                if (i%2) {
                    // Dispatch only to this offscreen view, never to the system event queue.
                    NSEvent *esc=[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
                        modifierFlags:0 timestamp:0 windowNumber:0 context:nil characters:@"\033"
                        charactersIgnoringModifiers:@"\033" isARepeat:NO keyCode:53];
                    [view keyDown:esc];
                } else [view tool:@"cancel"];
                assert(overlay==nil);
            }
            // A single iteration represents one event in the AppKit run loop.
            [CATransaction flush];
            if (source) { fprintf(stderr,"Source still retained after cancel at %d\n",i);return 1; }
            if(i==0||i==19)printf("%d frames %.2f MiB\n",i+1,memory());
        }
    }
}
