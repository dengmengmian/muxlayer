// Synthetic frame, no real screen capture, file picker or system clipboard.
#import "../macos.m"
#undef assert
#define assert(condition) do { if (!(condition)) { fprintf(stderr,"Failed at line %d: %s\n",__LINE__,#condition); exit(1); } } while(0)

@interface TestCanvas : MuxShotCanvas
@property NSInteger requests;
@property(strong) NSURL *destination;
@end
@implementation TestCanvas
- (NSURL *)chooseSaveURL {
    self.requests++;
    return self.destination;
}
@end

static NSEvent *mouse(NSEventType type, CGFloat x, CGFloat y) {
    return [NSEvent mouseEventWithType:type location:NSMakePoint(x,y) modifierFlags:0
        timestamp:0 windowNumber:0 context:nil eventNumber:0 clickCount:1 pressure:1];
}

static void checkBrush(TestCanvas *view) {
    assert([view.result colorAtX:96 y:99].redComponent<.01);
    [view tool:@"mosaic"];
    [view mouseDown:mouse(NSEventTypeLeftMouseDown,60,260)];
    [view mouseDragged:mouse(NSEventTypeLeftMouseDragged,160,260)];
    [view mouseDragged:mouse(NSEventTypeLeftMouseDragged,160,360)];
    [view mouseUp:mouse(NSEventTypeLeftMouseUp,160,360)];
    // The inside of the L must remain untouched. Black lines turn gray only along the stroke.
    NSBitmapImageRep *crop=view.result;
    assert([crop colorAtX:96 y:139].redComponent>.1);
    assert([crop colorAtX:96 y:99].redComponent<.01);
    assert([crop colorAtX:160 y:99].redComponent>.1);
    [view tool:@"undo"];
    assert([view.result colorAtX:96 y:139].redComponent<.01);
    [view tool:@"redo"];
    assert([view.result colorAtX:96 y:139].redComponent>.1);
    [view mouseDown:mouse(NSEventTypeLeftMouseDown,256,320)];
    [view mouseUp:mouse(NSEventTypeLeftMouseUp,256,320)];
    assert([view.result colorAtX:256 y:79].redComponent>.1);
    NSRect bar=view.bar;
    assert([view clickBar:NSMakePoint(NSMinX(bar)+6+3*toolStep,NSMinY(bar)+17)]);
    [view mouseDown:mouse(NSEventTypeLeftMouseDown,60,260)];
    [view mouseDragged:mouse(NSEventTypeLeftMouseDragged,160,360)];
    [view mouseUp:mouse(NSEventTypeLeftMouseUp,160,360)];
    assert([view.result colorAtX:96 y:99].redComponent>.1);
    assert([view.result colorAtX:40 y:99].redComponent<.01);
}

static void checkSave(TestCanvas *view, NSURL *folder, NSString *format) {
    NSUInteger count=view.marks.count;
    [view tool:@"solid"];
    [view mouseDown:mouse(NSEventTypeLeftMouseDown,40,220)];
    [view mouseDragged:mouse(NSEventTypeLeftMouseDragged,120,260)];
    [view mouseUp:mouse(NSEventTypeLeftMouseUp,120,260)];
    [view clickBar:[view toolCenter:[view.tools indexOfObject:@"save"]]];
    assert(view.requests==1 && !pending && view.marks.count==count+1);
    assert([[NSFileManager.defaultManager contentsOfDirectoryAtPath:folder.path error:NULL] count]==0);
    view.destination=[folder URLByAppendingPathComponent:[@"选定文件." stringByAppendingString:format]];
    [view tool:@"save"];
    NSDate *end=[NSDate dateWithTimeIntervalSinceNow:5];
    while(pending && end.timeIntervalSinceNow>0)
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.01]];
    assert(view.requests==2 && !pending);
    NSData *data=[NSData dataWithContentsOfURL:view.destination];
    assert(data.length>2 && ((const unsigned char *)data.bytes)[0]==([format isEqual:@"jpg"]?0xff:0x89));
    NSBitmapImageRep *saved=[NSBitmapImageRep imageRepWithData:data];
    assert(saved.pixelsWide==500 && saved.pixelsHigh==200);
    assert([NSFileManager.defaultManager removeItemAtURL:view.destination error:NULL]);
}

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSRect frame=NSMakeRect(0,0,600,480);
        NSImage *image=[[NSImage alloc] initWithSize:frame.size];
        NSBitmapImageRep *pixels=[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nil pixelsWide:600 pixelsHigh:480
            bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bytesPerRow:0 bitsPerPixel:32];
        memset(pixels.bitmapData,255,pixels.bytesPerRow*480);
        for(int y=0;y<480;y++) for(int x=0;x<600;x+=8)
            memset(pixels.bitmapData+y*pixels.bytesPerRow+x*4,0,3);
        [image addRepresentation:pixels];
        NSURL *folder=[NSURL fileURLWithPath:[NSTemporaryDirectory() stringByAppendingPathComponent:NSUUID.UUID.UUIDString]];
        assert([NSFileManager.defaultManager createDirectoryAtURL:folder withIntermediateDirectories:NO attributes:nil error:NULL]);
        for(NSString *format in @[@"png",@"jpg"]) {
            TestCanvas *view=[[TestCanvas alloc] initWithFrame:frame image:image
                options:@{@"directory":folder.path,@"format":format,@"copy_on_save":@NO}];
            assert(view.scale==1);
            view.selection=NSMakeRect(0,200,500,200);
            checkBrush(view);
            checkSave(view,folder,format);
        }
        assert([NSFileManager.defaultManager removeItemAtURL:folder error:NULL]);
    }
}
