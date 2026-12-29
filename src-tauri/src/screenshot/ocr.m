#import <Vision/Vision.h>

// NULL means the local engine failed. An empty JSON array is a successful blank scan.
char *mux_shot_ocr(const uint8_t *bytes,size_t length) {
    if (@available(macOS 10.15,*)) {
        @autoreleasepool {
            NSData *data=[NSData dataWithBytesNoCopy:(void *)bytes length:length freeWhenDone:NO];
            VNImageRequestHandler *handler=[[VNImageRequestHandler alloc] initWithData:data options:@{}];
            VNRecognizeTextRequest *request=[VNRecognizeTextRequest new];
            request.recognitionLevel=VNRequestTextRecognitionLevelAccurate;
            if (@available(macOS 13,*)) request.automaticallyDetectsLanguage=YES;
            else if (@available(macOS 11,*)) request.recognitionLanguages=@[@"zh-Hans",@"en-US"];
            NSError *error=nil;
            if (![handler performRequests:@[request] error:&error]) return NULL;
            NSMutableArray *lines=[NSMutableArray array];
            for (VNRecognizedTextObservation *observation in request.results) {
                NSString *text=[observation topCandidates:1].firstObject.string;
                if (!text.length) continue;
                CGRect r=observation.boundingBox;
                [lines addObject:@{@"text":text,@"rect":@[@(r.origin.x),@(1-CGRectGetMaxY(r)),
                    @(r.size.width),@(r.size.height)]}];
            }
            NSData *json=[NSJSONSerialization dataWithJSONObject:lines options:0 error:&error];
            NSString *value=[[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding];
            return value ? strdup(value.UTF8String) : NULL;
        }
    }
    return NULL;
}
