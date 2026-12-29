// Exercise real overlay drawing and export on a synthetic background.
#import "../macos.m"
static void drag(MuxShotCanvas *view, NSPoint start, NSPoint end) {
    for (NSNumber *kind in @[@(NSEventTypeLeftMouseDown), @(NSEventTypeLeftMouseDragged), @(NSEventTypeLeftMouseUp)]) {
        NSEvent *event=[NSEvent mouseEventWithType:kind.integerValue
            location:kind.integerValue==NSEventTypeLeftMouseDown?start:end modifierFlags:0 timestamp:0
            windowNumber:0 context:nil eventNumber:0 clickCount:1 pressure:1];
        if (event.type==NSEventTypeLeftMouseDown) [view mouseDown:event];
        else if (event.type==NSEventTypeLeftMouseDragged) [view mouseDragged:event];
        else [view mouseUp:event];
    }
}

static int thickness(NSBitmapImageRep *image, int x) {
    int n=0;
    for (int y=0;y<image.pixelsHigh;y++) {
        NSColor *pixel=[image colorAtX:x y:y];
        if (pixel.redComponent-pixel.greenComponent>.25) n++;
    }
    return n;
}

static BOOL checkArrow(MuxShotCanvas *view) {
    [view tool:@"arrow"];
    for (int dir=-1;dir<=1;dir+=2) {
        int x=dir==1?80:280;
        drag(view,NSMakePoint(x,280),NSMakePoint(x+dir*200,280));
        NSBitmapImageRep *result=view.result;
        int tail=thickness(result,x+dir*8);
        int neck=thickness(result,x+dir*165);
        int head=thickness(result,x+dir*179);
        if (tail<3 || neck<tail*1.6 || head<neck*1.6 ||
            thickness(result,x+dir*201)!=0 || thickness(result,x-dir)==0) {
            fprintf(stderr,"Wrong arrow profile: %d, %d, %d\n",tail,neck,head);
            return NO;
        }
        [view tool:@"undo"];
        if (thickness(view.result,x+dir*165)) return NO;
    }
    drag(view,NSMakePoint(125,275),NSMakePoint(125,275));
    if (thickness(view.result,125)) return NO;
    [view tool:@"arrow"];
    return YES;
}

static BOOL checkPalette(MuxShotCanvas *view) {
    [view tool:@"mosaic"];
    NSRect bar=view.bar;
    // Exercise the actual color swatch, not just the model.
    NSPoint red=NSMakePoint(NSMinX(bar)+285,NSMinY(bar)+20);
    [view clickBar:red];
    drag(view,NSMakePoint(60,250),NSMakePoint(220,250));
    NSColor *paint=[view.result colorAtX:110 y:149];
    if (paint.redComponent-paint.greenComponent<.2) {
        fprintf(stderr,"Mosaic did not take the selected red swatch\n");return NO;
    }
    [view clickBar:NSMakePoint(red.x-26,red.y)];
    drag(view,NSMakePoint(60,300),NSMakePoint(220,300));
    NSBitmapImageRep *crop=view.result;
    if ([crop colorAtX:110 y:99].greenComponent<.95 || [crop colorAtX:110 y:149].greenComponent>.85) return NO;
    [view tool:@"undo"];
    [view tool:@"undo"];
    [view clickBar:NSMakePoint(NSMinX(bar)+96,NSMinY(bar)+20)];
    if (!view.mosaicBox || NSWidth(view.palette)>=450) {
        fprintf(stderr,"Box should not reserve brush width controls\n");return NO;
    }
    [view clickBar:NSMakePoint(NSMaxX(view.palette)-205,NSMidY(view.palette))];
    drag(view,NSMakePoint(60,230),NSMakePoint(200,280));
    if ([view.result colorAtX:110 y:149].greenComponent>.85) return NO;
    [view tool:@"undo"];
    [view tool:@"mosaic"];
    return YES;
}
static BOOL checkTools(MuxShotCanvas *view) {
    if (![view.tools containsObject:@"ocr"] || ![view.tools containsObject:@"translate"]) {
        fprintf(stderr,"Selection toolbar is missing OCR or translation\n");
        return NO;
    }
    NSUInteger pin=[view.tools indexOfObject:@"pin"];
    if (pin==NSNotFound || ![view.labels[pin] isEqual:@"固定到屏幕"]) {
        fprintf(stderr,"Expected pin tooltip: 固定到屏幕\n");return NO;
    }
    if(NSHeight(view.bar)!=44 || ![view.tools containsObject:@"tag"]) {
        fprintf(stderr,"Missing 44pt toolbar or tag tool\n");return NO;
    }
    NSBitmapImageRep *toolbar=[view bitmapImageRepForCachingDisplayInRect:view.bar];
    [view cacheDisplayInRect:view.bar toBitmapImageRep:toolbar];
    CGFloat scale=toolbar.pixelsWide/NSWidth(view.bar);
    NSPoint tag=[view toolCenter:6];
    int ink=0;
    for (int x=-9;x<=9;x++) for (int y=-8;y<=8;y++) {
        if ([toolbar colorAtX:round((tag.x-NSMinX(view.bar)+x)*scale) y:round((22+y)*scale)].redComponent<.7) ink++;
    }
    if (ink<30) {fprintf(stderr,"Tag outline missing: %d dark pixels\n",ink);return NO;}
    [view tool:@"tag"];
    drag(view,NSMakePoint(60,250),NSMakePoint(60,250));
    drag(view,NSMakePoint(120,250),NSMakePoint(120,250));
    if (![view.marks.lastObject.text isEqual:@"2"]) return NO;
    [view tool:@"undo"];
    drag(view,NSMakePoint(180,250),NSMakePoint(180,250));
    if (![view.marks.lastObject.text isEqual:@"2"]) return NO;
    [view tool:@"tag"];
    [view clickBar:[view toolCenter:0]];
    [view clickBar:NSMakePoint(NSMinX(view.palette)+70,NSMidY(view.palette))];
    if (![view.active isEqual:@"solid"]) return NO;
    [view clickBar:NSMakePoint(NSMaxX(view.palette)-205+4*26,NSMidY(view.palette))];
    drag(view,NSMakePoint(260,220),NSMakePoint(320,300));
    NSColor *block=[view.result colorAtX:282 y:149];
    if (block.blueComponent-block.redComponent<.4) return NO;
    [view clickBar:NSMakePoint(NSMinX(view.palette)+25,NSMidY(view.palette))];
    if (![view.active isEqual:@"rect"]) return NO;
    [view clickBar:[view toolCenter:0]];
    for(NSString *name in @[@"rect",@"oval",@"arrow",@"pen",@"mosaic",@"text",@"tag",@"solid"]) {
        [view tool:name];
        if (![view.active isEqual:name] || !NSContainsRect(view.bounds,view.bar)) return NO;
        NSBitmapImageRep *rep=[view bitmapImageRepForCachingDisplayInRect:view.bar];
        [view cacheDisplayInRect:view.bar toBitmapImageRep:rep];
        [view tool:name];
    }
    return YES;
}

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSRect frame=NSMakeRect(0,0,640,480);
        NSBitmapImageRep *pixels=[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nil pixelsWide:640 pixelsHigh:480
            bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bytesPerRow:0 bitsPerPixel:32];
        memset(pixels.bitmapData,255,pixels.bytesPerRow*480);
        NSImage *image=[[NSImage alloc] initWithSize:frame.size];
        [image addRepresentation:pixels];
        MuxShotCanvas *view=[[MuxShotCanvas alloc] initWithFrame:frame image:image options:@{@"zh":@YES}];
        view.selection=NSMakeRect(0,200,550,200);
        if (!checkArrow(view)) return 1;
        BOOL palette=checkPalette(view);
        if (!checkTools(view) || !palette) return 1;
    }
}
