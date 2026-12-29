// Link with ocr.m and Vision. Only the synthetic selection may reach OCR.
#import "../macos.m"
extern char *mux_shot_ocr(const uint8_t *,size_t);
static int calls;
static bool receive(const uint8_t *data,size_t len,bool translate) {
    NSData *png=[NSData dataWithBytes:data length:len];
    NSBitmapImageRep *crop=[NSBitmapImageRep imageRepWithData:png];
    assert(crop.pixelsWide==400 && crop.pixelsHigh==160);
    assert(translate==(calls==1));
    char *json=mux_shot_ocr(data,len);
    assert(json);
    NSArray *lines=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:json length:strlen(json)]
        options:0 error:NULL];
    free(json);
    assert(lines.count==1 && [lines[0][@"text"] containsString:@"Hello"]);
    assert([lines[0][@"rect"][1] doubleValue]<.5);
    calls++;
    return true;
}
int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        mux_shot_set_text_handler(receive);
        NSRect frame=NSMakeRect(0,0,800,500);
        NSBitmapImageRep *image=[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nil pixelsWide:800 pixelsHigh:500
            bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bytesPerRow:0 bitsPerPixel:32];
        [NSGraphicsContext saveGraphicsState];
        NSGraphicsContext.currentContext=[NSGraphicsContext graphicsContextWithBitmapImageRep:image];
        [NSColor.whiteColor setFill];NSRectFill(frame);
        NSDictionary *attrs=@{NSFontAttributeName:[NSFont systemFontOfSize:38],NSForegroundColorAttributeName:NSColor.blackColor};
        [@"Hello World" drawAtPoint:NSMakePoint(120,210) withAttributes:attrs];
        [@"Outside" drawAtPoint:NSMakePoint(120,400) withAttributes:attrs];
        [NSGraphicsContext restoreGraphicsState];
        NSImage *bitmap=[[NSImage alloc] initWithCGImage:image.CGImage size:frame.size];
        for (NSString *tool in @[@"ocr",@"translate"]) {
            MuxShotCanvas *view=[[MuxShotCanvas alloc] initWithFrame:frame image:bitmap options:@{}];
            view.selection=NSMakeRect(100,100,400,160);
            if ([tool isEqual:@"ocr"]) [view clickBar:[view toolCenter:[view.tools indexOfObject:tool]]];
            else [view keyDown:[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
                modifierFlags:0 timestamp:0 windowNumber:0 context:nil characters:@"t"
                charactersIgnoringModifiers:@"t" isARepeat:NO keyCode:17]];
            NSDate *end=[NSDate dateWithTimeIntervalSinceNow:10];
            while (pending && end.timeIntervalSinceNow>0)
                [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.01]];
        }
        assert(calls==2);
    }
}
