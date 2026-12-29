// Render synthetic frames at 1x and 2x without reading the desktop.
#import <AppKit/AppKit.h>
static NSPasteboard *board;
@implementation NSPasteboard (LoupeTest)
+ (NSPasteboard *)loupeTestBoard { return board; }
@end
#define generalPasteboard loupeTestBoard
#import "../macos.m"
#undef generalPasteboard

static void press(MuxShotCanvas *view, NSString *key, NSEventModifierFlags flags) {
    [view keyDown:[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:flags timestamp:0 windowNumber:0 context:nil characters:key
        charactersIgnoringModifiers:key isARepeat:NO keyCode:[key.lowercaseString isEqual:@"h"]?4:15]];
}

@interface LoupeCanvas : MuxShotCanvas
@property(strong) NSColor *sample;
@end
@implementation LoupeCanvas
- (NSColor *)sampleAtX:(NSInteger)x y:(NSInteger)y {
    self.sample=[super sampleAtX:x y:y];
    return self.sample;
}
@end

static BOOL checkLoupe(MuxShotCanvas *view, NSPoint p, NSInteger x, NSInteger top) {
    view.pointer=p;
    NSBitmapImageRep *output=[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nil
        pixelsWide:NSWidth(view.bounds) pixelsHigh:NSHeight(view.bounds)
        bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bytesPerRow:0 bitsPerPixel:32];
    [NSGraphicsContext saveGraphicsState];
    NSGraphicsContext.currentContext=[NSGraphicsContext graphicsContextWithBitmapImageRep:output];
    [view drawLoupe];
    [NSGraphicsContext restoreGraphicsState];
    NSColor *vertical=[output colorAtX:x+89 y:top+30];
    NSColor *horizontal=[output colorAtX:x+34 y:top+59];
    if (vertical.blueComponent-vertical.redComponent<.25 ||
        horizontal.blueComponent-horizontal.redComponent<.25) {
        fprintf(stderr,"Missing blue crosshair at %.1f, %.1f\n",p.x,p.y);
        return NO;
    }
    for (int i=0;i<3;i++) {
        NSInteger left=0,right=0;
        for (int dx=6;dx<172;dx++) for (int dy=125+24*i;dy<146+24*i;dy++) {
            NSColor *c=[output colorAtX:x+dx y:top+dy];
            if (c.redComponent>.7) {if (dx<60) left++; else right++;}
        }
        if (left<10 || right<10) {
            fprintf(stderr,"Missing label or value in loupe row %d\n",i);
            return NO;
        }
    }
    return YES;
}
int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        CGColorSpaceRef srgb=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef ctx=CGBitmapContextCreate(NULL,1200,960,8,0,srgb,(CGBitmapInfo)kCGImageAlphaPremultipliedLast);
        CGContextSetRGBFillColor(ctx,250./255,250./255,250./255,1);
        CGContextFillRect(ctx,CGRectMake(0,0,1200,960));
        CGContextSetRGBFillColor(ctx,35./255,130./255,231./255,1);
        CGContextFillRect(ctx,CGRectMake(120,960-120-1,1,1));
        CGContextFillRect(ctx,CGRectMake(1199,0,1,1));
        CGImageRef cg=CGBitmapContextCreateImage(ctx);
        NSImage *image=[[NSImage alloc] initWithCGImage:cg size:NSMakeSize(600,480)];
        NSImage *oneX=[[NSImage alloc] initWithCGImage:cg size:NSMakeSize(1200,960)];
        CGImageRelease(cg);
        CGContextRelease(ctx);
        CGColorSpaceRelease(srgb);
        NSRect frame=(NSRect){NSZeroPoint,image.size};
        MuxShotCanvas *view=[[MuxShotCanvas alloc] initWithFrame:frame image:image options:@{@"zh":@YES}];
        NSColor *c=[view sampleAtX:120 y:120];
        if(lround(c.redComponent*255)!=35 || lround(c.greenComponent*255)!=130 ||
           lround(c.blueComponent*255)!=231 || lround([view sampleAtX:121 y:120].redComponent*255)!=250) {
            fprintf(stderr,"Wrong sRGB sample: %ld, %ld, %ld\n",lround(c.redComponent*255),
                lround(c.greenComponent*255),lround(c.blueComponent*255));
            return 1;
        }
        if (!checkLoupe(view,NSMakePoint(60,420),80,80) ||
            !checkLoupe(view,NSMakePoint(599,1),401,257) ||
            !checkLoupe(view,NSMakePoint(0,480),20,20)) return 1;

        // A 1x capture on a Retina Mac can have a 2x NSCGImageSnapshotRep.
        LoupeCanvas *native=[[LoupeCanvas alloc] initWithFrame:(NSRect){NSZeroPoint,oneX.size}
            image:oneX options:@{}];
        if (!checkLoupe(native,NSMakePoint(1200,0),1002,738)) return 1;
        if (!native.sample || ![native.sample isEqual:c]) {
            fprintf(stderr,"Expected #2382E7 at the 1x bottom-right edge, got %s (scale %.1f)\n",
                native.sample ? native.sample.description.UTF8String : "no color",native.scale);
            return 1;
        }
        board=[NSPasteboard pasteboardWithUniqueName];
        view.options=@{@"magnifier":@YES};
        view.pointer=NSMakePoint(60,420);
        overlay=panel(frame);
        press(view,@"h",0);
        assert([[board stringForType:NSPasteboardTypeString] isEqual:@"#2382E7"] && !overlay);

        overlay=panel(frame);
        press(view,@"r",NSEventModifierFlagCommand);
        view.selection=NSMakeRect(0,0,80,80);
        press(view,@"r",0);
        view.selection=NSZeroRect;
        view.options=@{@"magnifier":@NO};
        press(view,@"r",0);
        assert([[board stringForType:NSPasteboardTypeString] isEqual:@"#2382E7"] && overlay);

        view.options=@{@"magnifier":@YES};
        press(view,@"r",0);
        assert([[board stringForType:NSPasteboardTypeString] isEqual:@"35, 130, 231"] && !overlay);
        for (NSNumber *flags in @[@(NSEventModifierFlagShift),@(NSEventModifierFlagCapsLock)]) {
            overlay=panel(frame);
            press(view,@"H",flags.unsignedIntegerValue);
            assert([[board stringForType:NSPasteboardTypeString] isEqual:@"#2382E7"] && !overlay);
            overlay=panel(frame);
            press(view,@"R",flags.unsignedIntegerValue);
            assert([[board stringForType:NSPasteboardTypeString] isEqual:@"35, 130, 231"] && !overlay);
        }
        [board releaseGlobally];
    }
}
