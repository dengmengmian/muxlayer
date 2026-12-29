#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <dlfcn.h>
#import <QuartzCore/QuartzCore.h>

// Only touched on the main thread. One frozen frame per selection, never a stream.
static NSPanel *overlay;
static NSSavePanel *savePanel;
static CALayer *background;
static NSMutableSet<NSWindow *> *pins;
static NSUInteger generation;
static BOOL pending;
static bool (*textHandler)(const uint8_t *,size_t,bool);
void mux_shot_set_text_handler(bool (*handler)(const uint8_t *,size_t,bool)) {
    textHandler=handler;
}
static NSInteger lastColor, lastWidth = 1, lastMosaicColor = -1;

static CGFloat clamp(CGFloat x, CGFloat lo, CGFloat hi) {
    return MAX(lo, MIN(x, hi));
}
static NSRect between(NSPoint a, NSPoint b) {
    return NSMakeRect(MIN(a.x,b.x), MIN(a.y,b.y), fabs(a.x-b.x), fabs(a.y-b.y));
}
static void dismiss(void) {
    [overlay orderOut:nil];
    // A cancelled panel may never display. Drop the frozen pixels before
    // AppKit caches the last layer tree for a later window transaction.
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    background.contents=nil;
    [CATransaction commit];
    background=nil;
    overlay.contentView=nil;
    [overlay close];
    overlay = nil;
}
static void alert(NSString *text) {
    NSAlert *a = [NSAlert new];
    a.messageText = text;
    [a runModal];
}

@interface MuxShotPanel : NSPanel
@end
@implementation MuxShotPanel
- (BOOL)canBecomeKeyWindow { return YES; }
@end

static NSPanel *panel(NSRect frame) {
    NSPanel *p = [[MuxShotPanel alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    p.releasedWhenClosed = NO;
    p.hidesOnDeactivate = NO;
    p.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
    return p;
}

@interface MuxShotPin : NSImageView
@end
@implementation MuxShotPin
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)e { return YES; }
- (void)removePin {
    NSWindow *w = self.window;
    [w close];
    [pins removeObject:w];
}
- (void)mouseDown:(NSEvent *)e {
    if (e.clickCount == 2) [self removePin];
    else [self.window performWindowDragWithEvent:e];
}
- (void)rightMouseDown:(NSEvent *)e { [self removePin]; }
- (void)cancelOperation:(id)sender { [self removePin]; }
- (void)keyDown:(NSEvent *)e {
    if (e.keyCode == 53) [self removePin];
    else [super keyDown:e];
}
- (void)scrollWheel:(NSEvent *)e {
    if (e.scrollingDeltaY == 0) return;
    NSRect f = self.window.frame;
    CGFloat scale = e.scrollingDeltaY > 0 ? 1.08 : 1/1.08;
    CGFloat width = clamp(f.size.width*scale, 24, self.window.screen.frame.size.width);
    CGFloat height = f.size.height*width/f.size.width;
    [self.window setFrame:NSMakeRect(NSMidX(f)-width/2,NSMidY(f)-height/2,width,height) display:YES];
}
@end

@interface MuxShotMark : NSObject
@property(copy) NSString *kind, *text;
@property(strong) NSColor *color;
@property CGFloat width;
@property NSPoint from, to;
@property CGMutablePathRef path;
@end
@implementation MuxShotMark
- (void)dealloc { if (_path) CGPathRelease(_path); }
@end

@interface MuxShotCanvas : NSView <NSTextFieldDelegate>
@property NSRect selection;
@property(copy) NSDictionary *options;
@property(strong) NSImage *image, *mosaic;
@property(strong) NSArray<NSValue *> *windows;
@property(strong) NSArray<NSString *> *tools, *labels;
@property(strong) NSArray<NSColor *> *colors;
@property(strong) NSMutableArray<MuxShotMark *> *marks, *redo;
@property(strong) NSTextField *editor;
@property(strong) MuxShotMark *drawing;
@property(copy) NSString *active;
@property NSInteger colorIndex, widthIndex, mosaicColor;
@property NSPoint pointer, start;
@property NSRect original;
@property BOOL selecting, moving, mosaicBox;
@property NSInteger handle;
@property CGFloat scale;
@end

static const CGFloat toolStep=38, barHeight=44;

static NSColor *swatch(unsigned rgb) {
    return [NSColor colorWithSRGBRed:(rgb>>16)/255. green:((rgb>>8)&255)/255. blue:(rgb&255)/255. alpha:1];
}
static void centerText(NSString *s, NSPoint p, NSFont *font, NSColor *color);

@implementation MuxShotCanvas {
    CGImageRef _source;
    CGContextRef _sampler;
}
- (void)dealloc {
    CGImageRelease(_source);
    if (_sampler) CGContextRelease(_sampler);
}
- (instancetype)initWithFrame:(NSRect)frame image:(NSImage *)image options:(NSDictionary *)options {
    if (!(self = [super initWithFrame:frame])) return nil;
    _image = image;
    // A 1x capture can have a 2x AppKit snapshot representation on Retina.
    // Use the sampled image itself for both pixel coordinates and bounds.
    _source = CGImageRetain([image CGImageForProposedRect:NULL context:nil hints:nil]);
    if (!_source) return nil;
    _scale = CGImageGetWidth(_source)/frame.size.width;
    _options = options;
    _marks = [NSMutableArray array];
    _redo = [NSMutableArray array];
    _tools = @[@"rect",@"oval",@"arrow",@"pen",@"mosaic",@"text",@"tag",
               @"ocr",@"translate",@"pin",@"undo",@"redo",@"save",@"cancel",@"copy"];
    _labels = [options[@"zh"] boolValue]
        ? @[@"矩形 / 遮挡",@"椭圆",@"箭头",@"画笔",@"马赛克",@"文字",@"序号",@"提取文字 (O)",@"翻译 (T)",@"固定到屏幕",@"撤销",@"重做",@"保存",@"取消",@"复制"]
        : @[@"Rectangle / Redact",@"Ellipse",@"Arrow",@"Pen",@"Mosaic",@"Text",@"Number",@"Extract text (O)",@"Translate (T)",@"Pin",@"Undo",@"Redo",@"Save",@"Cancel",@"Copy"];
    _colors = @[swatch(0xff5b50),swatch(0xff982d),swatch(0xffd431),swatch(0x36c873),
                swatch(0x3087ff),swatch(0x9a62ec),NSColor.whiteColor,NSColor.blackColor];
    _mosaicColor = [options[@"remember_style"] boolValue] ? lastMosaicColor : -1;
    _colorIndex = [options[@"remember_style"] boolValue] ? lastColor : 0;
    _widthIndex = [options[@"remember_style"] boolValue] ? lastWidth : 1;
    _pointer = [NSEvent mouseLocation];
    _pointer.x -= frame.origin.x;
    _pointer.y -= frame.origin.y;
    _handle = -1;
    return self;
}
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)e { return YES; }
- (void)resetCursorRects { [self addCursorRect:self.bounds cursor:NSCursor.crosshairCursor]; }
- (NSRect)hoverRect {
    for (NSValue *v in _windows) if (NSMouseInRect(_pointer,v.rectValue,NO)) return v.rectValue;
    return self.bounds;
}
- (NSRect)bar {
    CGFloat w = _tools.count*toolStep+52;
    CGFloat h = barHeight+(_active ? 48 : 0);
    CGFloat y = NSMinY(_selection)-h-13;
    if (NSMinY(_selection)<barHeight+48+19) y = NSMaxY(_selection)+13;
    if (y+h>NSHeight(self.bounds)-6) y = NSMinY(_selection)+10;
    return NSMakeRect(clamp(NSMaxX(_selection)-w,6,NSWidth(self.bounds)-w-6),
        clamp(y,6,NSHeight(self.bounds)-h-6),w,h);
}
- (NSArray<NSValue *> *)handles {
    NSRect r = _selection;
    CGFloat x=NSMinX(r), y=NSMinY(r), a=NSMaxX(r), b=NSMaxY(r);
    NSMutableArray *out=[NSMutableArray array];
    for (int i=0;i<9;i++) if(i!=4)
        [out addObject:[NSValue valueWithPoint:NSMakePoint(x+(i%3)*(a-x)/2,y+(i/3)*(b-y)/2)]];
    return out;
}
- (CGFloat)stroke { return 1.5+_widthIndex*1.75; }
- (void)drawMark:(MuxShotMark *)m {
    NSRect r=between(m.from,m.to);
    [m.color set];
    NSBezierPath *path;
    if ([m.kind isEqual:@"solid"]) { NSRectFill(r); return; }
    if ([m.kind isEqual:@"tag"]) {
        CGFloat radius=8+m.width*1.5;
        NSFont *font=[NSFont systemFontOfSize:radius weight:NSFontWeightSemibold];
        radius=MAX(radius,[m.text sizeWithAttributes:@{NSFontAttributeName:font}].width/2+3);
        [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(m.to.x-radius,m.to.y-radius,2*radius,2*radius)] fill];
        NSColor *rgb=[m.color colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
        centerText(m.text,m.to,font,rgb.greenComponent>.7?NSColor.blackColor:NSColor.whiteColor);
        return;
    }
    if ([m.kind isEqual:@"text"]) {
        [m.text drawAtPoint:m.from withAttributes:@{NSFontAttributeName:[NSFont systemFontOfSize:12+m.width*2],
            NSForegroundColorAttributeName:m.color}];
        return;
    }
    CGContextRef ctx=NSGraphicsContext.currentContext.CGContext;
    if (m.path) {
        CGContextSaveGState(ctx);
        CGContextSetLineCap(ctx,kCGLineCapRound);
        CGContextSetLineJoin(ctx,kCGLineJoinRound);
        CGContextSetLineWidth(ctx,m.width);
        CGContextAddPath(ctx,m.path);
        if ([m.kind isEqual:@"pen"]) {
            CGContextStrokePath(ctx);
            CGContextRestoreGState(ctx);
            return;
        }
        CGContextReplacePathWithStrokedPath(ctx);
        CGContextClip(ctx);
    }
    if ([m.kind isEqual:@"mosaic"]) {
        if (!_mosaic) {
            // One small, immutable downsample for all strokes.
            NSSize size=NSMakeSize(ceil(NSWidth(self.bounds)/12),ceil(NSHeight(self.bounds)/12));
            _mosaic=[[NSImage alloc] initWithSize:size];
            [_mosaic lockFocus];
            [_image drawInRect:(NSRect){NSZeroPoint,size}];
            [_mosaic unlockFocus];
        }
        [NSGraphicsContext saveGraphicsState];
        if (!m.path) NSRectClip(r);
        NSGraphicsContext.currentContext.imageInterpolation=NSImageInterpolationNone;
        [_mosaic drawInRect:self.bounds];
        if (m.color) {
            [[m.color colorWithAlphaComponent:.57] setFill];
            NSRectFillUsingOperation(self.bounds,NSCompositingOperationSourceOver);
        }
        [NSGraphicsContext restoreGraphicsState];
        if (m.path) CGContextRestoreGState(ctx);
        return;
    }
    if ([m.kind isEqual:@"rect"]) path=[NSBezierPath bezierPathWithRect:r];
    else if ([m.kind isEqual:@"oval"]) path=[NSBezierPath bezierPathWithOvalInRect:r];
    else {
        CGFloat dx=m.to.x-m.from.x,dy=m.to.y-m.from.y;
        CGFloat length=hypot(dx,dy);
        if (length<1) return;
        // Work along the arrow axis so short and reversed drags keep the same silhouette.
        CGFloat unit=MIN(m.width,length/16);
        CGFloat tail=.8*unit,neck=length-6.8*unit,wing=length-8*unit;
        CGContextSaveGState(ctx);
        CGContextTranslateCTM(ctx,m.from.x,m.from.y);
        CGContextRotateCTM(ctx,atan2(dy,dx));
        CGContextMoveToPoint(ctx,0,-tail);
        CGContextAddLineToPoint(ctx,neck,-2*unit);
        CGContextAddLineToPoint(ctx,wing,-5*unit);
        CGContextAddLineToPoint(ctx,length,0);
        CGContextAddLineToPoint(ctx,wing,5*unit);
        CGContextAddLineToPoint(ctx,neck,2*unit);
        CGContextAddArc(ctx,0,0,tail,M_PI_2,3*M_PI_2,0);
        CGContextClosePath(ctx);
        CGContextFillPath(ctx);
        CGContextRestoreGState(ctx);
        return;
    }
    path.lineWidth=m.width;
    path.lineCapStyle=NSLineCapStyleRound;
    path.lineJoinStyle=NSLineJoinStyleRound;
    [path stroke];
}
- (void)drawMarks {
    [NSGraphicsContext saveGraphicsState];
    NSRectClip(_selection);
    for (MuxShotMark *m in _marks) [self drawMark:m];
    if (_drawing) [self drawMark:_drawing];
    [NSGraphicsContext restoreGraphicsState];
}
- (NSBitmapImageRep *)result {
    NSInteger w=lround(NSWidth(_selection)*_scale),h=lround(NSHeight(_selection)*_scale);
    if (w<1 || h<1) return nil;
    NSBitmapImageRep *out=[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nil pixelsWide:w pixelsHigh:h
        bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace
        bytesPerRow:0 bitsPerPixel:32];
    if (!out) return nil;
    [NSGraphicsContext saveGraphicsState];
    NSGraphicsContext.currentContext=[NSGraphicsContext graphicsContextWithBitmapImageRep:out];
    NSAffineTransform *transform=[NSAffineTransform transform];
    [transform scaleBy:_scale];
    [transform translateXBy:-NSMinX(_selection) yBy:-NSMinY(_selection)];
    [transform concat];
    [_image drawInRect:_selection fromRect:_selection operation:NSCompositingOperationCopy fraction:1];
    [self drawMarks];
    [NSGraphicsContext restoreGraphicsState];
    return out;
}

static void rounded(NSRect r, CGFloat radius, NSColor *color) {
    [color setFill];
    [[NSBezierPath bezierPathWithRoundedRect:r xRadius:radius yRadius:radius] fill];
}
static void caption(NSString *label, NSPoint p) {
    [label drawAtPoint:p withAttributes:@{NSForegroundColorAttributeName:NSColor.whiteColor,
        NSFontAttributeName:[NSFont monospacedDigitSystemFontOfSize:12 weight:NSFontWeightMedium]}];
}
static NSColor *inkColor(void) {return [NSColor colorWithSRGBRed:.08 green:.09 blue:.11 alpha:1];}
static NSColor *accentColor(void) {return [NSColor colorWithSRGBRed:.19 green:.51 blue:.93 alpha:1];}
static void surface(NSRect rect) {
    [NSGraphicsContext saveGraphicsState];
    NSShadow *shadow=[NSShadow new];
    shadow.shadowOffset=NSMakeSize(0,-2);
    shadow.shadowBlurRadius=9;
    shadow.shadowColor=[NSColor colorWithWhite:0 alpha:.19];
    [shadow set];
    rounded(rect,6,NSColor.whiteColor);
    [NSGraphicsContext restoreGraphicsState];
}
static void centerText(NSString *s, NSPoint p, NSFont *font, NSColor *color) {
    NSDictionary *style=@{NSFontAttributeName:font,NSForegroundColorAttributeName:color};
    NSSize size=[s sizeWithAttributes:style];
    [s drawAtPoint:NSMakePoint(round(p.x-size.width/2),round(p.y-size.height/2)) withAttributes:style];
}
static void divider(CGFloat x,CGFloat y) {
    rounded(NSMakeRect(x-.5,y-8,1,16),.5,[NSColor colorWithWhite:.9 alpha:1]);
}
static void checker(NSPoint p, NSColor *ink) {
    [ink set];
    NSBezierPath *outline=[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(p.x-7.5,p.y-7.5,15,15) xRadius:2 yRadius:2];
    outline.lineWidth=1.25;[outline stroke];
    rounded(NSMakeRect(p.x-6,p.y,6,6),1,ink);
    rounded(NSMakeRect(p.x,p.y-6,6,6),1,ink);
}
// Shared 16 pt drawing grid, with AppKit's upward Y axis.
static void glyph(NSInteger i, NSPoint center, NSColor *ink) {
    CGContextRef c=NSGraphicsContext.currentContext.CGContext;
    CGContextSaveGState(c);
    CGContextTranslateCTM(c,center.x,center.y);
    [ink set];
    CGContextSetLineWidth(c,i==14?2:1.3);
    CGContextSetLineCap(c,kCGLineCapRound);
    CGContextSetLineJoin(c,kCGLineJoinRound);
    switch (i) {
        case 0: {
            NSBezierPath *rect=[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(-7.25,-7.25,14.5,14.5) xRadius:1.5 yRadius:1.5];
            rect.lineWidth=1.3;[rect stroke];break;
        }
        case 1: CGContextStrokeEllipseInRect(c,CGRectMake(-7.7,-7.7,15.4,15.4));break;
        case 2:
            CGContextMoveToPoint(c,-6,-6);CGContextAddLineToPoint(c,6,6);
            CGContextMoveToPoint(c,-4,6);CGContextAddLineToPoint(c,6,6);CGContextAddLineToPoint(c,6,-4);
            break;
        case 3:
            CGContextMoveToPoint(c,-7,-7);CGContextAddLineToPoint(c,-6,-3);
            CGContextAddLineToPoint(c,4,7);CGContextAddQuadCurveToPoint(c,5,8,6,7);
            CGContextAddLineToPoint(c,7,6);CGContextAddQuadCurveToPoint(c,8,5,7,4);
            CGContextAddLineToPoint(c,-3,-6);CGContextClosePath(c);
            CGContextMoveToPoint(c,2,5);CGContextAddLineToPoint(c,5,2);
            break;
        case 4: checker(NSZeroPoint,ink);break;
        case 5:
            CGContextMoveToPoint(c,-7,7.5);CGContextAddLineToPoint(c,7,7.5);
            CGContextMoveToPoint(c,0,7.5);CGContextAddLineToPoint(c,0,-7.5);break;
        case 6:
            CGContextMoveToPoint(c,-6,-6);CGContextAddLineToPoint(c,3,-6);CGContextAddLineToPoint(c,8,0);
            CGContextAddLineToPoint(c,3,6);CGContextAddLineToPoint(c,-6,6);
            CGContextAddQuadCurveToPoint(c,-8,6,-8,4);CGContextAddLineToPoint(c,-8,-4);
            CGContextAddQuadCurveToPoint(c,-8,-6,-6,-6);
            CGContextStrokePath(c);
            CGContextFillEllipseInRect(c,CGRectMake(1.5,-1.2,2.4,2.4));break;
        case 7:
            for (int x=-1;x<=1;x+=2) for (int y=-1;y<=1;y+=2) {
                CGContextMoveToPoint(c,x*4,y*8);
                CGContextAddLineToPoint(c,x*8,y*8);
                CGContextAddLineToPoint(c,x*8,y*4);
            }
            centerText(@"T",NSZeroPoint,[NSFont boldSystemFontOfSize:13],ink);break;
        case 8:
            centerText(@"文",NSMakePoint(-3,2),[NSFont systemFontOfSize:13],ink);
            centerText(@"A",NSMakePoint(5,-4),[NSFont boldSystemFontOfSize:11],ink);break;
        case 9:
            CGContextRotateCTM(c,-.65);
            CGContextMoveToPoint(c,-5,7);CGContextAddLineToPoint(c,5,7);
            CGContextMoveToPoint(c,-3,7);CGContextAddLineToPoint(c,-3,1);
            CGContextAddLineToPoint(c,-6,-2);CGContextAddLineToPoint(c,6,-2);
            CGContextAddLineToPoint(c,3,1);CGContextAddLineToPoint(c,3,7);
            CGContextMoveToPoint(c,0,-2);CGContextAddLineToPoint(c,0,-8);break;
        case 10: case 11:
            if (i==11) CGContextScaleCTM(c,-1,1);
            CGContextMoveToPoint(c,-4,7);CGContextAddLineToPoint(c,-8,3);CGContextAddLineToPoint(c,-4,-1);
            CGContextMoveToPoint(c,-8,3);CGContextAddLineToPoint(c,3,3);
            CGContextAddArc(c,3,-2,5,M_PI_2,-M_PI_2,1);CGContextAddLineToPoint(c,-2,-7);break;
        case 12:
            CGContextMoveToPoint(c,0,7.5);CGContextAddLineToPoint(c,0,-4.5);
            CGContextMoveToPoint(c,-5.5,1);CGContextAddLineToPoint(c,0,-4.5);CGContextAddLineToPoint(c,5.5,1);
            CGContextMoveToPoint(c,-6,-7.5);CGContextAddLineToPoint(c,6,-7.5);break;
        case 13:
            CGContextMoveToPoint(c,-6,-6);CGContextAddLineToPoint(c,6,6);
            CGContextMoveToPoint(c,-6,6);CGContextAddLineToPoint(c,6,-6);break;
        case 14:
            CGContextMoveToPoint(c,-7.5,0);CGContextAddLineToPoint(c,-2.5,-5);CGContextAddLineToPoint(c,7.5,5);break;
    }
    CGContextStrokePath(c);
    CGContextRestoreGState(c);
}
- (NSPoint)toolCenter:(NSInteger)i {
    NSRect b=self.bar;
    return NSMakePoint(NSMinX(b)+22+i*toolStep+(i>=7?23:0)+(i>=9?23:0),NSMaxY(b)-barHeight/2);
}
- (BOOL)shapeTool {return [_active isEqual:@"rect"] || [_active isEqual:@"solid"];}
- (BOOL)showsWidths {
    return !([_active isEqual:@"mosaic"] && _mosaicBox) && ![_active isEqual:@"solid"];
}
- (NSRect)palette {
    NSInteger index=self.shapeTool?0:[_tools indexOfObject:_active];
    NSRect b=self.bar;
    CGFloat width=[_active isEqual:@"mosaic"]?490:self.shapeTool?420:334;
    if (!self.showsWidths) width-=88;
    CGFloat x=clamp([self toolCenter:index].x-width/2,NSMinX(b),NSMaxX(b)-width);
    return NSMakeRect(x,NSMinY(b),width,40);
}
- (void)drawPalette {
    NSRect b=self.palette;
    CGFloat x=NSMinX(b),y=NSMidY(b);
    BOOL mosaic=[_active isEqual:@"mosaic"],zh=[_options[@"zh"] boolValue];
    NSColor *ink=inkColor(),*blue=accentColor();
    surface(b);
    CGFloat tip=[self toolCenter:self.shapeTool?0:[_tools indexOfObject:_active]].x;
    NSBezierPath *pointer=[NSBezierPath bezierPath];
    [pointer moveToPoint:NSMakePoint(tip-6,NSMaxY(b)-1)];
    [pointer lineToPoint:NSMakePoint(tip,NSMaxY(b)+5)];
    [pointer lineToPoint:NSMakePoint(tip+6,NSMaxY(b)-1)];
    [NSColor.whiteColor setFill];[pointer fill];
    if (mosaic || self.shapeTool) {
        CGFloat step=mosaic?60:43;
        for (int i=0;i<2;i++) {
            BOOL current=i==(mosaic?_mosaicBox:[_active isEqual:@"solid"]);
            NSPoint p=NSMakePoint(x+6+step*(i+.5),y);
            if(current) rounded(NSMakeRect(p.x-step/2+1,y-14,step-2,28),5,[blue colorWithAlphaComponent:.1]);
            if(mosaic) centerText(zh?(i?@"框选":@"画笔"):(i?@"Box":@"Brush"),p,
                [NSFont systemFontOfSize:13 weight:NSFontWeightMedium],current?blue:ink);
            else if(i) rounded(NSMakeRect(p.x-7,p.y-7,14,14),2,current?blue:ink);
            else glyph(0,p,current?blue:ink);
        }
        divider(x+12+step*2,y);
    }
    CGFloat red=NSMaxX(b)-205;
    CGFloat widths=red-(mosaic?126:104);
    if (self.showsWidths) {
        for(int i=0;i<3;i++) {
            CGFloat cx=widths+30*i;
            NSColor *color=i==_widthIndex?blue:ink;
            if (i==_widthIndex) rounded(NSMakeRect(cx-13,y-13,26,26),5,[blue colorWithAlphaComponent:.1]);
            if ([_active isEqual:@"text"]) centerText(@"A",NSMakePoint(cx,y),[NSFont systemFontOfSize:12+3*i],color);
            else {
                CGFloat radius=2+i*1.5;
                rounded(NSMakeRect(cx-radius,y-radius,2*radius,2*radius),radius,color);
            }
        }
        divider(widths+81,y);
    }
    for (NSInteger i=mosaic?-1:0;i<(NSInteger)_colors.count;i++) {
        CGFloat cx=red+26*i;
        NSColor *color=i<0?ink:_colors[i];
        if (i==(mosaic?_mosaicColor:_colorIndex)) {
            [blue setStroke];
            NSBezierPath *ring=[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(cx-10.5,y-10.5,21,21)];
            ring.lineWidth=1.5;[ring stroke];
        }
        if (i<0) {checker(NSMakePoint(cx,y),ink);continue;}
        if (color==NSColor.whiteColor) rounded(NSMakeRect(cx-8.5,y-8.5,17,17),8.5,[NSColor colorWithWhite:.82 alpha:1]);
        rounded(NSMakeRect(cx-8,y-8,16,16),8,color);
    }
}
- (void)drawToolbar {
    NSRect b=self.bar;
    NSRect row=NSMakeRect(NSMinX(b),NSMaxY(b)-barHeight,NSWidth(b),barHeight);
    surface(row);
    divider([self toolCenter:7].x-30,NSMidY(row));
    divider([self toolCenter:8].x+30,NSMidY(row));
    if (_active) [self drawPalette];
    for (NSInteger i=0;i<(NSInteger)_tools.count;i++) {
        NSPoint p=[self toolCenter:i];
        BOOL active=i==0?self.shapeTool:[_active isEqual:_tools[i]];
        BOOL over=NSPointInRect(_pointer,NSMakeRect(p.x-18,p.y-19,36,38));
        BOOL disabled=(i==10&&!_marks.count)||(i==11&&!_redo.count);
        if (over && !disabled) rounded(NSMakeRect(p.x-16,p.y-16,32,32),5,[NSColor colorWithWhite:.94 alpha:1]);
        glyph(i,p,disabled?[NSColor colorWithWhite:.66 alpha:1]:(active||i==14)?accentColor():inkColor());
        if (over && !disabled) {
            NSString *tip=_labels[i];
            NSFont *font=[NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
            CGFloat width=ceil([tip sizeWithAttributes:@{NSFontAttributeName:font}].width)+18;
            CGFloat y=NSMaxY(b)+6;
            if (y+24>NSHeight(self.bounds)) y=NSMinY(b)-30;
            NSRect t=NSMakeRect(clamp(p.x-width/2,4,NSWidth(self.bounds)-width-4),y,width,24);
            rounded(t,5,[NSColor colorWithWhite:.16 alpha:.96]);
            centerText(tip,NSMakePoint(NSMidX(t),NSMidY(t)),font,NSColor.whiteColor);
        }
    }
}
- (NSColor *)sampleAtX:(NSInteger)x y:(NSInteger)y {
    CGImageRef pixel=CGImageCreateWithImageInRect(_source,CGRectMake(x,y,1,1));
    if (!pixel) return nil;
    // Convert from the captured profile directly. A device RGB intermediate
    // would change even an sRGB screenshot on a wide-gamut display.
    if (!_sampler) {
        CGColorSpaceRef srgb=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        _sampler=CGBitmapContextCreate(NULL,1,1,8,4,srgb,kCGImageAlphaPremultipliedLast|kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(srgb);
        if (!_sampler) {CGImageRelease(pixel);return nil;}
        CGContextSetBlendMode(_sampler,kCGBlendModeCopy);
    }
    CGContextDrawImage(_sampler,CGRectMake(0,0,1,1),pixel);
    CGImageRelease(pixel);
    const uint8_t *rgb=CGBitmapContextGetData(_sampler);
    return [NSColor colorWithSRGBRed:rgb[0]/255. green:rgb[1]/255. blue:rgb[2]/255. alpha:1];
}
- (BOOL)canCopyColor {
    return [_options[@"magnifier"] boolValue] && NSIsEmptyRect(_selection) && !_selecting;
}
- (NSPoint)loupePixel {
    return NSMakePoint(clamp(floor(_pointer.x*_scale),0,CGImageGetWidth(_source)-1),
        clamp(floor((NSHeight(self.bounds)-_pointer.y)*_scale),0,CGImageGetHeight(_source)-1));
}
- (NSArray<NSString *> *)colorValuesAt:(NSPoint)pixel {
    NSColor *c=[self sampleAtX:pixel.x y:pixel.y];
    if (!c) return nil;
    int red=round(clamp(c.redComponent,0,1)*255);
    int green=round(clamp(c.greenComponent,0,1)*255);
    int blue=round(clamp(c.blueComponent,0,1)*255);
    return @[[NSString stringWithFormat:@"#%02X%02X%02X",red,green,blue],
             [NSString stringWithFormat:@"%d, %d, %d",red,green,blue]];
}
- (NSRect)loupeAt:(NSPoint)p {
    const CGFloat width=178,height=self.canCopyColor?226:202,gap=20;
    CGFloat x=p.x+gap,y=p.y-gap-height;
    if (x+width>NSWidth(self.bounds)-4) x=p.x-gap-width;
    if (y<4) y=p.y+gap;
    return NSMakeRect(clamp(x,4,NSWidth(self.bounds)-width-4),
                      clamp(y,4,NSHeight(self.bounds)-height-4),width,height);
}
- (void)drawLoupe {
    NSRect r=[self loupeAt:_pointer];
    NSPoint pixel=self.loupePixel;
    int px=pixel.x,py=pixel.y;
    rounded(r,12,[NSColor colorWithWhite:.18 alpha:.98]);
    NSRect zoom=NSMakeRect(NSMinX(r)+1,NSMaxY(r)-117,176,116);
    [NSGraphicsContext saveGraphicsState];
    [[NSBezierPath bezierPathWithRoundedRect:zoom xRadius:11 yRadius:11] addClip];
    NSGraphicsContext.currentContext.imageInterpolation=NSImageInterpolationNone;
    // Center the same physical pixel used for both readouts, including on Retina.
    NSRect source=NSMakeRect((px-22)/_scale,NSHeight(self.bounds)-(py+15)/_scale,45/_scale,29/_scale);
    NSRect visible=NSIntersectionRect(source,self.bounds);
    NSRect target=NSMakeRect(NSMinX(zoom)+(NSMinX(visible)-NSMinX(source))*_scale*4-2,
        NSMinY(zoom)+(NSMinY(visible)-NSMinY(source))*_scale*4,NSWidth(visible)*_scale*4,NSHeight(visible)*_scale*4);
    [_image drawInRect:target fromRect:visible operation:NSCompositingOperationCopy fraction:1];
    [[NSColor colorWithSRGBRed:.18 green:.53 blue:1 alpha:1] setFill];
    NSRectFill(NSMakeRect(NSMidX(zoom)-.75,NSMinY(zoom),1.5,NSHeight(zoom)));
    NSRectFill(NSMakeRect(NSMinX(zoom),NSMidY(zoom)-.75,NSWidth(zoom),1.5));
    [NSGraphicsContext restoreGraphicsState];

    BOOL zh=[_options[@"zh"] boolValue];
    NSArray *colors=[self colorValuesAt:pixel];
    NSArray *labels=@[zh?@"坐标":@"XY",@"HEX",@"RGB"];
    NSArray *values=@[[NSString stringWithFormat:@"%d, %d",px,py],colors[0]?:@"—",colors[1]?:@"—"];
    NSDictionary *style=@{NSFontAttributeName:[NSFont monospacedDigitSystemFontOfSize:15 weight:NSFontWeightMedium],
                          NSForegroundColorAttributeName:NSColor.whiteColor};
    for (int i=0;i<3;i++) {
        CGFloat y=NSMaxY(r)-144-i*24;
        [labels[i] drawAtPoint:NSMakePoint(NSMinX(r)+11,y) withAttributes:style];
        CGFloat width=[values[i] sizeWithAttributes:style].width;
        [values[i] drawAtPoint:NSMakePoint(NSMaxX(r)-11-width,y) withAttributes:style];
    }
    if (self.canCopyColor) {
        centerText(zh?@"H 复制 HEX    R 复制 RGB":@"H Copy HEX    R Copy RGB",
            NSMakePoint(NSMidX(r),NSMinY(r)+16),[NSFont systemFontOfSize:12 weight:NSFontWeightMedium],
            [NSColor colorWithWhite:.85 alpha:1]);
    }
}
- (void)drawRect:(NSRect)dirty {
    [self drawMarks];
    BOOL ready=!NSIsEmptyRect(_selection);
    NSRect r=ready?_selection:self.hoverRect;
    NSBezierPath *mask=[NSBezierPath bezierPathWithRect:self.bounds];
    [mask appendBezierPathWithRect:r];
    mask.windingRule=NSWindingRuleEvenOdd;
    [[NSColor colorWithWhite:0 alpha:.36] setFill];
    [mask fill];
    [NSColor.systemBlueColor set];
    NSFrameRectWithWidth(r,1.5);
    if (ready && !_active) {
        for (NSValue *v in self.handles) {
            NSPoint p=v.pointValue;
            rounded(NSMakeRect(p.x-4,p.y-4,8,8),4,NSColor.systemBlueColor);
            rounded(NSMakeRect(p.x-2,p.y-2,4,4),2,NSColor.whiteColor);
        }
    }
    if ([_options[@"dimensions"] boolValue]) {
        NSString *label=[NSString stringWithFormat:@"%ld × %ld",lround(NSWidth(r)*_scale),lround(NSHeight(r)*_scale)];
        CGFloat width=ceil([label sizeWithAttributes:@{NSFontAttributeName:
            [NSFont monospacedDigitSystemFontOfSize:12 weight:NSFontWeightMedium]}].width)+18;
        NSRect size=NSMakeRect(clamp(NSMinX(r),4,NSWidth(self.bounds)-width-4),
            clamp(NSMaxY(r)+8,4,NSHeight(self.bounds)-32),width,26);
        rounded(size,4,[NSColor colorWithWhite:.10 alpha:.82]);
        caption(label,NSMakePoint(size.origin.x+9,size.origin.y+6));
    }
    if (ready && !_selecting && !_drawing && !_moving && _handle<0) [self drawToolbar];
    if ((!ready || _selecting || _handle>=0) && [_options[@"magnifier"] boolValue]) [self drawLoupe];
}
- (void)commitText {
    NSTextField *editor=_editor;
    if (!editor) return;
    _editor=nil;
    if (editor.stringValue.length) {
        MuxShotMark *m=[self markAt:editor.frame.origin];
        m.kind=@"text"; m.text=editor.stringValue;
        [_marks addObject:m]; [_redo removeAllObjects];
    }
    [editor removeFromSuperview];
    [self.window makeFirstResponder:self];
    self.needsDisplay=YES;
}
- (void)controlTextDidEndEditing:(NSNotification *)notification {
    if ([notification.userInfo[@"NSTextMovement"] integerValue]==NSCancelTextMovement) _editor.stringValue=@"";
    [self commitText];
}
- (MuxShotMark *)markAt:(NSPoint)p {
    MuxShotMark *m=[MuxShotMark new];
    m.kind=_active;
    m.from=m.to=p;
    m.width=self.stroke;
    m.color=_colors[_colorIndex];
    if ([_active isEqual:@"mosaic"]) m.color=_mosaicColor<0?nil:_colors[_mosaicColor];
    if ([_active isEqual:@"tag"]) {
        NSInteger number=1;
        for (MuxShotMark *mark in _marks.reverseObjectEnumerator) {
            if ([mark.kind isEqual:@"tag"]) {number=mark.text.integerValue+1;break;}
        }
        m.text=@(number).stringValue;
    }
    BOOL brush=[_active isEqual:@"mosaic"] && !_mosaicBox;
    if (brush || [_active isEqual:@"pen"]) {
        if (brush) m.width=16+_widthIndex*12;
        m.path=CGPathCreateMutable();
        CGPathMoveToPoint(m.path,NULL,p.x,p.y);
        // A round cap also paints a single click.
        CGPathAddLineToPoint(m.path,NULL,p.x,p.y);
    }
    return m;
}
- (void)tool:(NSString *)name {
    [self commitText];
    if ([name isEqual:@"cancel"]) {dismiss();return;}
    if ([name isEqual:@"undo"]||[name isEqual:@"redo"]) {
        BOOL undo=[name isEqual:@"undo"];
        NSMutableArray *from=undo?_marks:_redo,*to=undo?_redo:_marks;
        if (from.count) { [to addObject:from.lastObject];[from removeLastObject]; }
    } else if ([_tools indexOfObject:name]<7 || [name isEqual:@"solid"]) {
        _active=([_active isEqual:name] || ([name isEqual:@"rect"] && self.shapeTool))?nil:name;
    } else if (!NSIsEmptyRect(_selection)) {
        [self finish:name];
    }
    self.needsDisplay=YES;
}
- (BOOL)clickBar:(NSPoint)p {
    NSRect b=self.bar;
    if (NSIsEmptyRect(_selection)||!NSPointInRect(p,b)) return NO;
    if (p.y>=NSMaxY(b)-barHeight) {
        for (NSInteger i=0;i<(NSInteger)_tools.count;i++) {
            if (fabs(p.x-[self toolCenter:i].x)<=18) { [self tool:_tools[i]];break; }
        }
        return YES;
    }
    if (!_active || !NSPointInRect(p,self.palette)) return NO;
    NSRect menu=self.palette;
    CGFloat x=p.x-NSMinX(menu),red=NSMaxX(menu)-205;
    BOOL mosaic=[_active isEqual:@"mosaic"];
    CGFloat widths=red-(mosaic?126:104);
    NSInteger width=lround((p.x-widths)/30),color=lround((p.x-red)/26);
    if (mosaic && x>=6 && x<126) _mosaicBox=x>=66;
    else if (self.shapeTool && x>=6 && x<92) _active=x>=49?@"solid":@"rect";
    else if (width>=0 && width<3 && fabs(p.x-widths-width*30)<=14 && self.showsWidths) _widthIndex=width;
    else if (color>=(mosaic?-1:0) && color<(NSInteger)_colors.count && fabs(p.x-red-color*26)<=12) {
        if (mosaic) _mosaicColor=color;
        else _colorIndex=color;
    }
    if ([_options[@"remember_style"] boolValue]) {
        lastColor=_colorIndex;lastWidth=_widthIndex;lastMosaicColor=_mosaicColor;
    }
    self.needsDisplay=YES;
    return YES;
}
- (void)mouseMoved:(NSEvent *)e {
    NSPoint before=_pointer;
    NSRect hovered=NSIsEmptyRect(_selection)?self.hoverRect:NSZeroRect;
    _pointer=e.locationInWindow;
    if (NSIsEmptyRect(_selection)) {
        if ([_options[@"magnifier"] boolValue]) {
            [self setNeedsDisplayInRect:[self loupeAt:before]];
            [self setNeedsDisplayInRect:[self loupeAt:_pointer]];
        }
        if (!NSEqualRects(hovered,self.hoverRect)) self.needsDisplay=YES;
    } else [self setNeedsDisplayInRect:NSInsetRect(self.bar,-50,-32)];
}
- (void)mouseDown:(NSEvent *)e {
    [self commitText];
    _pointer=_start=e.locationInWindow;
    _original=_selection;
    if ([self clickBar:_pointer]) return;
    if (e.clickCount==2 && NSPointInRect(_pointer,_selection)) { [self tool:@"copy"];return; }
    if (!_active && !NSIsEmptyRect(_selection)) {
        NSInteger i=0;
        for (NSValue *v in self.handles) {
            NSPoint h=v.pointValue;
            if (fabs(h.x-_start.x)<=6 && fabs(h.y-_start.y)<=6) {_handle=i;return;}
            i++;
        }
    }
    if (!NSPointInRect(_pointer,_selection)) {
        if (_marks.count) return;
        _active=nil;
        _selecting=YES;
    } else if (!_active) _moving=YES;
    else if ([_active isEqual:@"text"]) {
        _editor=[[NSTextField alloc] initWithFrame:NSMakeRect(_start.x,_start.y,
            MAX(40,MIN(400,NSMaxX(_selection)-_start.x)),32)];
        _editor.font=[NSFont systemFontOfSize:12+self.stroke*2];
        _editor.textColor=_colors[_colorIndex];
        _editor.delegate=self;
        [self addSubview:_editor];[self.window makeFirstResponder:_editor];
    } else _drawing=[self markAt:_start];
}
- (void)mouseDragged:(NSEvent *)e {
    _pointer=e.locationInWindow;
    NSPoint p=_pointer;
    if (_drawing) {
        p.x=clamp(p.x,NSMinX(_selection),NSMaxX(_selection));
        p.y=clamp(p.y,NSMinY(_selection),NSMaxY(_selection));
        NSPoint old=_drawing.to;
        if (_drawing.path) CGPathAddLineToPoint(_drawing.path,NULL,p.x,p.y);
        _drawing.to=p;
        CGFloat margin=[_drawing.kind isEqual:@"arrow"]?ceil(5*_drawing.width)+1:MAX(20,ceil(_drawing.width/2)+1);
        NSRect dirty=NSInsetRect(between(_drawing.path?old:_start,p),-margin,-margin);
        if (!_drawing.path) dirty=NSUnionRect(dirty,NSInsetRect(between(_start,old),-margin,-margin));
        [self setNeedsDisplayInRect:dirty];
        [self setNeedsDisplayInRect:NSInsetRect(self.bar,-50,-32)];
        return;
    }
    if (_selecting) _selection=NSIntersectionRect(self.bounds,between(_start,p));
    else if (_moving) [self moveByX:p.x-_start.x y:p.y-_start.y];
    else if (_handle>=0) {
        NSInteger i=_handle>=4?_handle+1:_handle;
        NSPoint a=_original.origin,b=NSMakePoint(NSMaxX(_original),NSMaxY(_original));
        if(i%3==0)a.x=p.x; else if(i%3==2)b.x=p.x;
        if(i/3==0)a.y=p.y; else if(i/3==2)b.y=p.y;
        NSRect r=NSIntersectionRect(self.bounds,between(a,b));
        if (!NSIsEmptyRect(r)) _selection=r;
    } else return;
    self.needsDisplay=YES;
}
- (void)moveByX:(CGFloat)dx y:(CGFloat)dy {
    _selection.origin.x=clamp(_original.origin.x+dx,0,NSWidth(self.bounds)-NSWidth(_original));
    _selection.origin.y=clamp(_original.origin.y+dy,0,NSHeight(self.bounds)-NSHeight(_original));
}
- (void)mouseUp:(NSEvent *)e {
    if (_selecting && NSIsEmptyRect(_selection)) _selection=self.hoverRect;
    if (_drawing.path && !NSEqualPoints(_drawing.to,e.locationInWindow)) [self mouseDragged:e];
    if ([_drawing.kind isEqual:@"arrow"] && NSEqualPoints(_drawing.to,_drawing.from)) _drawing=nil;
    if (_drawing) { [_marks addObject:_drawing];[_redo removeAllObjects];_drawing=nil; }
    _selecting=_moving=NO;_handle=-1;
    self.needsDisplay=YES;
}
- (void)rightMouseDown:(NSEvent *)e {
    if (_active) _active=nil;
    else if (_marks.count) [self tool:@"undo"];
    else if (!NSIsEmptyRect(_selection)) { _selection=NSZeroRect;[_redo removeAllObjects]; }
    else dismiss();
    self.needsDisplay=YES;
}
- (void)keyDown:(NSEvent *)e {
    if (e.keyCode==53) {dismiss();return;}
    NSString *key=e.charactersIgnoringModifiers.lowercaseString;
    NSEventModifierFlags modifiers=NSEventModifierFlagCommand|NSEventModifierFlagControl|NSEventModifierFlagOption;
    if (!NSIsEmptyRect(_selection) && !_editor && !_selecting && !_moving && !_drawing && _handle<0 &&
        !(e.modifierFlags & modifiers) && ([key isEqual:@"o"] || [key isEqual:@"t"])) {
        [self tool:[key isEqual:@"o"]?@"ocr":@"translate"];
        return;
    }
    if (self.canCopyColor && !(e.modifierFlags & modifiers) && ([key isEqual:@"h"] || [key isEqual:@"r"])) {
        NSArray *colors=[self colorValuesAt:self.loupePixel];
        if (!colors) {NSBeep();return;}
        NSPasteboard *board=NSPasteboard.generalPasteboard;
        [board clearContents];
        if ([board setString:colors[[key isEqual:@"h"]?0:1] forType:NSPasteboardTypeString]) dismiss();
        else alert([_options[@"zh"] boolValue]?@"无法写入剪贴板":@"Clipboard unavailable");
        return;
    }
    if (e.modifierFlags & NSEventModifierFlagCommand) {
        if ([key isEqual:@"z"]) [self tool:e.modifierFlags&NSEventModifierFlagShift?@"redo":@"undo"];
        if ([key isEqual:@"s"]) [self tool:@"save"];
        if ([key isEqual:@"t"]) [self tool:@"pin"];
        if ([key isEqual:@"c"]) [self tool:@"copy"];
    } else if (e.keyCode==36||e.keyCode==76) {
        if(NSIsEmptyRect(_selection)) _selection=self.hoverRect;
        [self tool:@"copy"];
    } else if (e.keyCode>=123&&e.keyCode<=126) {
        _original=_selection;
        [self moveByX:((e.keyCode==124)-(e.keyCode==123))/_scale y:((e.keyCode==126)-(e.keyCode==125))/_scale];
        self.needsDisplay=YES;
    } else [super keyDown:e];
}

- (NSURL *)chooseSaveURL {
    NSSavePanel *dialog=[NSSavePanel savePanel];
    savePanel=dialog;
    NSString *ext=[_options[@"format"] isEqual:@"jpg"]?@"jpg":@"png";
    dialog.directoryURL=[_options[@"directory"] length]?[NSURL fileURLWithPath:_options[@"directory"] isDirectory:YES]:
        [NSFileManager.defaultManager URLsForDirectory:NSPicturesDirectory inDomains:NSUserDomainMask].firstObject;
    NSDateFormatter *formatter=[NSDateFormatter new];
    formatter.locale=[NSLocale localeWithLocaleIdentifier:@"en_US_POSIX"];
    formatter.dateFormat=@"yyyy-MM-dd HH.mm.ss.SSS";
    dialog.nameFieldStringValue=[NSString stringWithFormat:@"MuxLayer %@.%@",[formatter stringFromDate:NSDate.date],ext];
    // Support the same file restrictions on macOS versions preceding UTType.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    dialog.allowedFileTypes=@[ext];
#pragma clang diagnostic pop
    dialog.canCreateDirectories=YES;
    dialog.extensionHidden=NO;
    [overlay orderOut:nil];
    [NSApp activateIgnoringOtherApps:YES];
    NSModalResponse response=[dialog runModal];
    savePanel=nil;
    return response==NSModalResponseOK?dialog.URL:nil;
}
- (void)finish:(NSString *)action {
    BOOL save=[action isEqual:@"save"],copy=!save||[_options[@"copy_on_save"] boolValue];
    NSUInteger token=generation;
    NSURL *destination=save?[self chooseSaveURL]:nil;
    if (token!=generation) return;
    NSBitmapImageRep *rep=(!save || destination)?self.result:nil;
    if (!rep) {
        if (!save || destination) NSBeep();
        [overlay makeKeyAndOrderFront:nil];
        [overlay makeFirstResponder:self];
        return;
    }
    BOOL zh=[_options[@"zh"] boolValue];
    if ([action isEqual:@"pin"]) {
        NSRect frame=[self.window convertRectToScreen:_selection];
        NSPanel *w=panel(frame);
        w.level=NSFloatingWindowLevel;
        MuxShotPin *view=[[MuxShotPin alloc] initWithFrame:(NSRect){NSZeroPoint,frame.size}];
        view.imageScaling=NSImageScaleProportionallyUpOrDown;
        NSImage *image=[[NSImage alloc] initWithSize:frame.size];
        [image addRepresentation:rep];
        view.image=image;
        view.toolTip=zh?@"拖动移动 · 滚轮缩放 · 双击关闭":@"Drag to move · Scroll to zoom · Double-click to close";
        w.contentView=view;
        if(!pins) pins=[NSMutableSet set];
        [pins addObject:w];
        dismiss();
        [w makeKeyAndOrderFront:nil];
        [w makeFirstResponder:view];
        return;
    }
    NSDictionary *options=_options;
    dismiss();
    pending=YES;
    // Encode only the final crop off the UI thread. Never put unredacted source pixels on disk.
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
        @autoreleasepool {
            BOOL jpg=[options[@"format"] isEqual:@"jpg"];
            NSData *png=(copy||!jpg)?[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}]:nil;
            NSError *error=nil;
            BOOL ok=!copy||png!=nil;
            if(save) {
                NSData *data=jpg?[rep representationUsingType:NSBitmapImageFileTypeJPEG
                    properties:@{NSImageCompressionFactor:@.94}]:png;
                ok=ok && [data writeToURL:destination options:NSDataWritingAtomic error:&error];
            }
            dispatch_async(dispatch_get_main_queue(), ^{
                if(token!=generation) return;
                pending=NO;
                if(!ok) {alert(error.localizedDescription?:(zh?@"截图导出失败":@"Could not export screenshot"));return;}
                if ([action isEqual:@"ocr"] || [action isEqual:@"translate"]) {
                    if (!textHandler || !textHandler(png.bytes,png.length,[action isEqual:@"translate"]))
                        alert(zh?@"无法打开文字窗口":@"Could not open text window");
                } else if(copy) {
                    NSPasteboard *board=NSPasteboard.generalPasteboard;
                    [board clearContents];
                    if(![board setData:png forType:NSPasteboardTypePNG]) alert(zh?@"无法写入剪贴板":@"Clipboard unavailable");
                }
            });
        }
    });
}
@end

static NSArray *windowRects(NSScreen *screen) {
    NSArray *info=CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly|kCGWindowListExcludeDesktopElements,kCGNullWindowID));
    NSMutableArray *list=[NSMutableArray array];
    CGFloat height=NSHeight(NSScreen.screens.firstObject.frame);
    for(NSDictionary *w in info) {
        if ([w[(id)kCGWindowLayer] intValue]!=0 || [w[(id)kCGWindowAlpha] doubleValue]<=0) continue;
        CGRect r;
        if(!CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)w[(id)kCGWindowBounds],&r)) continue;
        r.origin.y=height-CGRectGetMaxY(r);
        r=NSIntersectionRect(r,screen.frame);
        if(NSWidth(r)>12&&NSHeight(r)>12)
            [list addObject:[NSValue valueWithRect:NSOffsetRect(r,-NSMinX(screen.frame),-NSMinY(screen.frame))]];
    }
    return list;
}

static void showPermissionGuide(void);

static void showShot(CGImageRef cg, NSScreen *screen, NSDictionary *options, NSUInteger token, NSError *error) {
    if(token!=generation) return;
    pending=NO;
    // A running process may still pass preflight after access was revoked.
    if (@available(macOS 12.3,*)) {
        if (!cg && [error.domain isEqual:SCStreamErrorDomain] && error.code==SCStreamErrorUserDeclined) {
            showPermissionGuide();
            return;
        }
    }
    if(!cg || ![NSScreen.screens containsObject:screen]) {
        alert(error.localizedDescription?:([options[@"zh"] boolValue]?@"未能读取显示器":@"Could not capture display"));
        return;
    }
    NSRect frame=screen.frame;
    NSImage *image=[[NSImage alloc] initWithCGImage:cg size:frame.size];
    MuxShotCanvas *canvas=[[MuxShotCanvas alloc] initWithFrame:frame image:image options:options];
    if (!canvas) {
        alert([options[@"zh"] boolValue]?@"无法读取截图像素":@"Could not read screenshot pixels");
        return;
    }
    if([options[@"smart_window"] boolValue]) canvas.windows=windowRects(screen);
    overlay=panel(frame);
    overlay.animationBehavior=NSWindowAnimationBehaviorNone;
    overlay.level=NSStatusWindowLevel+2;
    overlay.hasShadow=NO;
    overlay.acceptsMouseMovedEvents=YES;
    // Keep the immutable frame in the compositor. Mouse events invalidate
    // only the selection and annotation layer, never redraw the desktop.
    NSView *root=[[NSView alloc] initWithFrame:(NSRect){NSZeroPoint,frame.size}];
    root.wantsLayer=YES;
    background=[CALayer layer];
    background.frame=root.bounds;
    background.contents=(__bridge id)cg;
    background.contentsScale=screen.backingScaleFactor;
    [root.layer addSublayer:background];
    canvas.frame=root.bounds;
    canvas.wantsLayer=YES;
    [root addSubview:canvas];
    overlay.contentView=root;
    if (@available(macOS 10.14,*)) canvas.appearance=[NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
    [overlay setFrame:frame display:NO];
    [overlay makeFirstResponder:canvas];
    // Paint the transparent mask before ordering front. Let AppKit present
    // the window and frozen frame together, without an extra full-screen commit.
    [root layoutSubtreeIfNeeded];
    [canvas display];
    [overlay makeKeyAndOrderFront:nil];
}
bool mux_shot_authorized(void) {
    if (@available(macOS 10.15,*)) return CGPreflightScreenCaptureAccess();
    return true;
}
// The drag supplies the currently running bundle, even outside /Applications.
@interface MuxShotAppRow : NSView <NSDraggingSource>
@property(strong) NSImage *icon;
@end
@implementation MuxShotAppRow
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)resetCursorRects { [self addCursorRect:self.bounds cursor:NSCursor.openHandCursor]; }
- (void)drawRect:(NSRect)dirty {
    NSRect r=self.bounds;
    NSBezierPath *box=[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(r,.5,.5) xRadius:10 yRadius:10];
    [NSColor.controlBackgroundColor setFill];[box fill];
    if (@available(macOS 10.14,*)) { [NSColor.separatorColor setStroke];[box stroke]; }
    [_icon drawInRect:NSMakeRect(12,10,36,36)];
    [@"MuxLayer" drawAtPoint:NSMakePoint(58,19) withAttributes:@{
        NSFontAttributeName:[NSFont systemFontOfSize:14 weight:NSFontWeightMedium],
        NSForegroundColorAttributeName:NSColor.labelColor}];
    NSPoint hint=NSMakePoint(NSMaxX(r)-39,NSMidY(r));
    [NSCursor.openHandCursor.image drawInRect:NSMakeRect(hint.x-8,hint.y+1,16,16)];
    centerText(self.accessibilityLabel,NSMakePoint(hint.x,hint.y-9),
        [NSFont systemFontOfSize:11],NSColor.secondaryLabelColor);
}
- (void)mouseDown:(NSEvent *)event { }
- (void)mouseDragged:(NSEvent *)event {
    NSDraggingItem *item=[[NSDraggingItem alloc] initWithPasteboardWriter:NSBundle.mainBundle.bundleURL];
    NSPoint at=[self convertPoint:event.locationInWindow fromView:nil];
    [item setDraggingFrame:NSMakeRect(at.x-20,at.y-20,40,40) contents:_icon];
    [self beginDraggingSessionWithItems:@[item] event:event source:self];
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    return context==NSDraggingContextOutsideApplication?NSDragOperationCopy:NSDragOperationNone;
}
@end

// WindowServer uses the top-left of the primary display as its origin.
// Only inspect bounds belonging to System Settings. No accessibility access.
static NSRect settingsWindowRect(void) {
    NSRunningApplication *settings=[NSRunningApplication
        runningApplicationsWithBundleIdentifier:@"com.apple.systempreferences"].firstObject;
    if (!settings) return NSZeroRect;
    NSArray *windows=CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly|kCGWindowListExcludeDesktopElements,kCGNullWindowID));
    NSRect largest=NSZeroRect;
    for (NSDictionary *w in windows) {
        if ([w[(id)kCGWindowOwnerPID] intValue]!=settings.processIdentifier ||
            [w[(id)kCGWindowLayer] intValue]!=0 || [w[(id)kCGWindowAlpha] doubleValue]<=0) continue;
        CGRect r;
        NSDictionary *bounds=w[(id)kCGWindowBounds];
        if (!bounds || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bounds,&r)) continue;
        if (NSWidth(r)*NSHeight(r)>NSWidth(largest)*NSHeight(largest)) largest=r;
    }
    if (!NSIsEmptyRect(largest)) largest.origin.y=NSHeight(NSScreen.screens.firstObject.frame)-NSMaxY(largest);
    return largest;
}

static NSPoint guideOrigin(NSRect window, NSRect screen, NSSize size) {
    const CGFloat gap=12;
    NSRect area=NSInsetRect(screen,gap,gap);
    CGFloat x=NSMidX(area)-size.width/2,y=NSMinY(area);
    if (!NSIsEmptyRect(window)) {
        x=NSMidX(window)-size.width/2;
        y=NSMinY(window)-gap-size.height;
        if (y<NSMinY(area)) {
            CGFloat left=NSMinX(window)-NSMinX(area),right=NSMaxX(area)-NSMaxX(window);
            if (MAX(left,right)<size.width+gap && NSMaxY(window)+gap+size.height<=NSMaxY(area)) {
                y=NSMaxY(window)+gap;
            } else {
                // Keep the middle of the settings window clear for the authentication sheet.
                x=left>=right?NSMinX(window)-gap-size.width:NSMaxX(window)+gap;
                y=NSMidY(window)-size.height/2;
            }
        }
    }
    return NSMakePoint(clamp(x,NSMinX(area),NSMaxX(area)-size.width),
                       clamp(y,NSMinY(area),NSMaxY(area)-size.height));
}

@interface MuxShotPermissionPanel : NSPanel
- (void)placeBySettings;
@end
static MuxShotPermissionPanel *permissionPanel;

@implementation MuxShotPermissionPanel
// Nonactivating panels can still take key focus from a system password field.
- (BOOL)canBecomeKeyWindow { return NO; }
- (BOOL)canBecomeMainWindow { return NO; }
- (instancetype)init {
    BOOL zh=[NSLocale.preferredLanguages.firstObject hasPrefix:@"zh"];
    NSURL *app=NSBundle.mainBundle.bundleURL;
    BOOL bundled=[app.pathExtension.lowercaseString isEqual:@"app"];
    if (!(self=[super initWithContentRect:NSMakeRect(0,0,480,bundled?186:120)
        styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable|NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO])) return nil;
    self.title=zh?@"MuxLayer 截图授权":@"MuxLayer Screen Capture";
    self.releasedWhenClosed=NO;
    self.hidesOnDeactivate=NO;
    self.level=NSFloatingWindowLevel;
    self.collectionBehavior=NSWindowCollectionBehaviorMoveToActiveSpace|NSWindowCollectionBehaviorFullScreenAuxiliary;
    CGFloat top=NSHeight(self.contentView.bounds);
    NSTextField *heading=[NSTextField labelWithString:zh?@"允许 MuxLayer 截取屏幕":@"Allow MuxLayer to capture your screen"];
    heading.font=[NSFont systemFontOfSize:14 weight:NSFontWeightSemibold];
    heading.frame=NSMakeRect(20,top-35,440,20);
    [self.contentView addSubview:heading];
    NSString *text=zh?@"在系统设置中打开 MuxLayer 旁边的开关。":@"In System Settings, turn on the switch next to MuxLayer.";
    if (bundled) text=[text stringByAppendingString:zh?
        @"\n列表里没有？将下方应用拖进列表，或按「＋」添加。":
        @"\nIf missing, drag the app below into the list or click + to add it."];
    NSTextField *body=[NSTextField wrappingLabelWithString:text];
    body.font=[NSFont systemFontOfSize:13];
    body.textColor=NSColor.secondaryLabelColor;
    body.frame=NSMakeRect(20,top-81,440,40);
    [self.contentView addSubview:body];
    if (bundled) {
        MuxShotAppRow *row=[[MuxShotAppRow alloc] initWithFrame:NSMakeRect(20,44,440,56)];
        NSString *iconName=[NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleIconFile"];
        row.icon=[NSImage imageNamed:iconName] ?: NSApp.applicationIconImage;
        row.toolTip=app.path;
        row.accessibilityLabel=zh?@"拖动":@"Drag";
        [self.contentView addSubview:row];
        NSButton *reveal=[NSButton buttonWithTitle:zh?@"在访达中显示":@"Show in Finder" target:self action:@selector(revealApp:)];
        reveal.refusesFirstResponder=YES;
        reveal.bordered=NO;
        reveal.font=[NSFont systemFontOfSize:12];
        if (@available(macOS 10.14,*)) reveal.contentTintColor=NSColor.linkColor;
        [reveal sizeToFit];
        [reveal setFrameOrigin:NSMakePoint(18,12)];
        [self.contentView addSubview:reveal];
    }
    NSButton *done=[NSButton buttonWithTitle:zh?@"完成":@"Done" target:self action:@selector(performClose:)];
    done.refusesFirstResponder=YES;
    done.frame=NSMakeRect(386,6,81,30);
    [self.contentView addSubview:done];
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(checkAccess:)
        name:NSApplicationDidBecomeActiveNotification object:NSApp];
    [NSWorkspace.sharedWorkspace.notificationCenter addObserver:self selector:@selector(settingsActivated:)
        name:NSWorkspaceDidActivateApplicationNotification object:nil];
    return self;
}
- (void)placeBySettings {
    NSRect window=settingsWindowRect();
    NSScreen *screen=NSScreen.mainScreen?:NSScreen.screens.firstObject;
    CGFloat best=0;
    for (NSScreen *candidate in NSScreen.screens) {
        NSRect part=NSIntersectionRect(window,candidate.frame);
        CGFloat area=NSWidth(part)*NSHeight(part);
        if (area>best) { best=area;screen=candidate; }
    }
    [self setFrameOrigin:guideOrigin(window,screen.visibleFrame,self.frame.size)];
}
- (void)settingsActivated:(NSNotification *)notification {
    NSRunningApplication *app=notification.userInfo[NSWorkspaceApplicationKey];
    if ([app.bundleIdentifier isEqual:@"com.apple.systempreferences"]) [self placeBySettings];
}
- (void)revealApp:(id)sender {
    [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[NSBundle.mainBundle.bundleURL]];
}
- (void)checkAccess:(NSNotification *)notification {
    if (mux_shot_authorized()) [self close];
}
- (void)close {
    [NSNotificationCenter.defaultCenter removeObserver:self];
    [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:self];
    [super close];
    if (permissionPanel==self) permissionPanel=nil;
}
@end

static void showPermissionGuide(void) {
    if (!permissionPanel) permissionPanel=[MuxShotPermissionPanel new];
    if (![NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:
            @"x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"]]) {
        alert([NSLocale.preferredLanguages.firstObject hasPrefix:@"zh"]?
            @"无法打开录屏设置，请前往「系统设置 → 隐私与安全 → 录屏与系统录音」。":
            @"Open System Settings → Privacy & Security → Screen & System Audio Recording.");
    }
    [permissionPanel placeBySettings];
    [permissionPanel orderFrontRegardless];
}

void mux_shot_permission(void) {
    if (@available(macOS 10.15,*)) {
        if (mux_shot_authorized() || (!permissionPanel && CGRequestScreenCaptureAccess())) {
            [permissionPanel close];
            return;
        }
        showPermissionGuide();
    }
}
const char *mux_shot_folder(void) {
    NSOpenPanel *dialog=[NSOpenPanel openPanel];
    dialog.canChooseFiles=NO;
    dialog.canChooseDirectories=YES;
    dialog.canCreateDirectories=YES;
    if ([dialog runModal]!=NSModalResponseOK) return NULL;
    return dialog.URL.path.UTF8String;
}
void mux_shot_stop(void) {
    generation++;
    [permissionPanel close];
    [savePanel cancel:nil];
    pending=NO;
    dismiss();
    for(NSWindow *p in pins) [p close];
    [pins removeAllObjects];
}
void mux_shot_start(const char *json) {
    if(pending || overlay) return;
    NSMutableDictionary *options=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:json length:strlen(json)]
        options:NSJSONReadingMutableContainers error:NULL];
    options[@"zh"]=@([NSLocale.preferredLanguages.firstObject hasPrefix:@"zh"]);
    if (!mux_shot_authorized()) { mux_shot_permission();return; }
    [permissionPanel close];
    NSPoint cursor=NSEvent.mouseLocation;
    NSScreen *screen=NSScreen.mainScreen;
    for(NSScreen *s in NSScreen.screens) if(NSPointInRect(cursor,s.frame)){screen=s;break;}
    CGDirectDisplayID display=[screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
    NSUInteger token=++generation;
    pending=YES;
    if (@available(macOS 14,*)) {
        [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
            completionHandler:^(SCShareableContent *content,NSError *error) {
                SCDisplay *target=nil;
                for(SCDisplay *d in content.displays) if(d.displayID==display){target=d;break;}
                if(!target) {
                    dispatch_async(dispatch_get_main_queue(),^{showShot(NULL,screen,options,token,error);});
                    return;
                }
                SCContentFilter *filter=[[SCContentFilter alloc] initWithDisplay:target excludingWindows:@[]];
                SCStreamConfiguration *config=[SCStreamConfiguration new];
                config.width=round(filter.contentRect.size.width*filter.pointPixelScale);
                config.height=round(filter.contentRect.size.height*filter.pointPixelScale);
                config.showsCursor=[options[@"cursor"] boolValue];
                [SCScreenshotManager captureImageWithFilter:filter configuration:config
                    completionHandler:^(CGImageRef cg,NSError *err) {
                        CGImageRef frame=cg?CGImageRetain(cg):NULL;
                        dispatch_async(dispatch_get_main_queue(),^{
                            showShot(frame,screen,options,token,err);
                            if(frame) CGImageRelease(frame);
                        });
                    }];
            }];
    } else {
        // The legacy function is unavailable to new SDKs but provided by pre-14 macOS.
        CGImageRef (*legacy)(CGDirectDisplayID)=dlsym(RTLD_DEFAULT,"CGDisplayCreateImage");
        CGImageRef frame=legacy?legacy(display):NULL;
        showShot(frame,screen,options,token,nil);
        if(frame) CGImageRelease(frame);
    }
}
