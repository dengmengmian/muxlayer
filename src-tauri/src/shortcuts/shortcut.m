#import <Carbon/Carbon.h>
#import <AppKit/AppKit.h>

#import <ApplicationServices/ApplicationServices.h>

// Only change the frontmost application's hotkey mode. The registrations stay
// intact, so an exclusive probe can still report the real owner conflict.
static void *recordingMode;
bool mux_shot_record(bool enable) {
    if (![NSThread isMainThread]) return false;
    if (!enable) {
        if (recordingMode) PopSymbolicHotKeyMode(recordingMode);
        recordingMode=NULL;
        return true;
    }
    // A token alone does not guarantee suppression without Accessibility.
    if (!NSApp.isActive || !NSApp.keyWindow || !AXIsProcessTrusted()) return false;
    if (!recordingMode) recordingMode=PushSymbolicHotKeyMode(kHIHotKeyModeAllDisabled);
    return recordingMode!=NULL;
}

bool mux_shot_record_permission(void) {
    if (AXIsProcessTrusted()) return true;
    NSDictionary *options=@{(__bridge NSString *)kAXTrustedCheckOptionPrompt:@YES};
    if (AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)options)) return true;
    NSURL *url=[NSURL URLWithString:@"x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"];
    return [NSWorkspace.sharedWorkspace openURL:url];
}

static int physicalCode(const char *name) {
    static const UInt32 letters[]={
        kVK_ANSI_A,kVK_ANSI_B,kVK_ANSI_C,kVK_ANSI_D,kVK_ANSI_E,kVK_ANSI_F,kVK_ANSI_G,
        kVK_ANSI_H,kVK_ANSI_I,kVK_ANSI_J,kVK_ANSI_K,kVK_ANSI_L,kVK_ANSI_M,kVK_ANSI_N,
        kVK_ANSI_O,kVK_ANSI_P,kVK_ANSI_Q,kVK_ANSI_R,kVK_ANSI_S,kVK_ANSI_T,kVK_ANSI_U,
        kVK_ANSI_V,kVK_ANSI_W,kVK_ANSI_X,kVK_ANSI_Y,kVK_ANSI_Z
    };
    static const UInt32 digits[]={kVK_ANSI_0,kVK_ANSI_1,kVK_ANSI_2,kVK_ANSI_3,kVK_ANSI_4,
        kVK_ANSI_5,kVK_ANSI_6,kVK_ANSI_7,kVK_ANSI_8,kVK_ANSI_9};
    static const UInt32 functions[]={kVK_F1,kVK_F2,kVK_F3,kVK_F4,kVK_F5,kVK_F6,kVK_F7,
        kVK_F8,kVK_F9,kVK_F10,kVK_F11,kVK_F12,kVK_F13,kVK_F14,kVK_F15,kVK_F16,
        kVK_F17,kVK_F18,kVK_F19,kVK_F20};
    UInt32 code;
    if (!strncmp(name,"Key",3) && name[3]>='A' && name[3]<='Z') code=letters[name[3]-'A'];
    else if (!strncmp(name,"Digit",5) && name[5]>='0' && name[5]<='9') code=digits[name[5]-'0'];
    else if (name[0]=='F' && atoi(name+1)>=1 && atoi(name+1)<=20) code=functions[atoi(name+1)-1];
    else {
        // Physical KeyboardEvent.code names must match global-hotkey's Carbon scancodes.
        static const struct { const char *name; UInt32 code; } keys[] = {
            {"Space", kVK_Space}, {"Enter", kVK_Return}, {"Tab", kVK_Tab},
            {"Backspace", kVK_Delete}, {"Delete", kVK_ForwardDelete}, {"Escape", kVK_Escape},
            {"Insert", kVK_Help}, {"Home", kVK_Home}, {"End", kVK_End},
            {"PageUp", kVK_PageUp}, {"PageDown", kVK_PageDown},
            {"ArrowLeft", kVK_LeftArrow}, {"ArrowRight", kVK_RightArrow},
            {"ArrowUp", kVK_UpArrow}, {"ArrowDown", kVK_DownArrow},
            {"Minus", kVK_ANSI_Minus}, {"Equal", kVK_ANSI_Equal},
            {"BracketLeft", kVK_ANSI_LeftBracket}, {"BracketRight", kVK_ANSI_RightBracket},
            {"Backslash", kVK_ANSI_Backslash}, {"Semicolon", kVK_ANSI_Semicolon},
            {"Quote", kVK_ANSI_Quote}, {"Comma", kVK_ANSI_Comma}, {"Slash", kVK_ANSI_Slash},
            {"Period", kVK_ANSI_Period}, {"Backquote", kVK_ANSI_Grave},
            {"Numpad0", kVK_ANSI_Keypad0}, {"Numpad1", kVK_ANSI_Keypad1},
            {"Numpad2", kVK_ANSI_Keypad2}, {"Numpad3", kVK_ANSI_Keypad3},
            {"Numpad4", kVK_ANSI_Keypad4}, {"Numpad5", kVK_ANSI_Keypad5},
            {"Numpad6", kVK_ANSI_Keypad6}, {"Numpad7", kVK_ANSI_Keypad7},
            {"Numpad8", kVK_ANSI_Keypad8}, {"Numpad9", kVK_ANSI_Keypad9},
            {"NumpadEnter", kVK_ANSI_KeypadEnter}, {"NumpadAdd", kVK_ANSI_KeypadPlus},
            {"NumpadSubtract", kVK_ANSI_KeypadMinus}, {"NumpadMultiply", kVK_ANSI_KeypadMultiply},
            {"NumpadDivide", kVK_ANSI_KeypadDivide}, {"NumpadDecimal", kVK_ANSI_KeypadDecimal},
            {"NumpadEqual", kVK_ANSI_KeypadEquals}, {"NumLock", kVK_ANSI_KeypadClear},
            {"CapsLock", kVK_CapsLock}, {"AudioVolumeMute", kVK_Mute},
            {"AudioVolumeUp", kVK_VolumeUp}, {"AudioVolumeDown", kVK_VolumeDown},
        };
        size_t i = 0;
        while (i < sizeof(keys) / sizeof(keys[0]) && strcmp(keys[i].name, name)) ++i;
        if (i == sizeof(keys) / sizeof(keys[0])) return paramErr;
        code = keys[i].code;
    }
    return (int)code;
}

// KeyboardShortcuts stores a JSON key code and Carbon modifiers in app preferences.
// Only inspect shortcut entries of running GUI apps, never return preference contents.
static bool configured(id value, UInt32 code, UInt32 mods) {
    if (![value isKindOfClass:NSString.class] || [value length]>512) return false;
    id binding=[NSJSONSerialization JSONObjectWithData:[value dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
    if (![binding isKindOfClass:NSDictionary.class]) return false;
    NSNumber *key=binding[@"carbonKeyCode"], *flags=binding[@"carbonModifiers"];
    return [key isKindOfClass:NSNumber.class] && [flags isKindOfClass:NSNumber.class]
        && [key isEqualToNumber:@(code)] && [flags isEqualToNumber:@(mods)];
}

char *mux_shot_configured_owners(const char *name, bool control, bool command, bool alt, bool shift) {
    @autoreleasepool {
        int code=physicalCode(name);
        if (code<0) return NULL;
        UInt32 mods=(control?controlKey:0)|(command?cmdKey:0)|(alt?optionKey:0)|(shift?shiftKey:0);
        NSMutableArray *names=[NSMutableArray array];
        for (NSRunningApplication *app in NSWorkspace.sharedWorkspace.runningApplications) {
            if (app.activationPolicy==NSApplicationActivationPolicyProhibited ||
                !app.bundleIdentifier.length || !app.localizedName.length) continue;
            CFStringRef domain=(__bridge CFStringRef)app.bundleIdentifier;
            NSArray *keys=CFBridgingRelease(CFPreferencesCopyKeyList(domain,kCFPreferencesCurrentUser,kCFPreferencesAnyHost));
            for (NSString *key in keys) {
                if (![key hasPrefix:@"KeyboardShortcuts_"]) continue;
                id value=CFBridgingRelease(CFPreferencesCopyAppValue((__bridge CFStringRef)key,domain));
                if (configured(value,code,mods)) {
                    [names addObject:app.localizedName];
                    break;
                }
            }
        }
        return names.count ? strdup([names componentsJoinedByString:@"、"].UTF8String) : NULL;
    }
}

// RegisterEventHotKey accepts shared registrations by default. Probe with the
// exclusive flag only while configuring the shortcut, never on a key press.
int mux_shot_check_key(const char *name, bool control, bool command, bool alt, bool shift) {
    int physical=physicalCode(name);
    if (physical<0) return physical;
    UInt32 code=(UInt32)physical;
    UInt32 mods=(control?controlKey:0)|(command?cmdKey:0)|(alt?optionKey:0)|(shift?shiftKey:0);
    CFArrayRef keys=NULL;
    OSStatus status=CopySymbolicHotKeys(&keys);
    if (status!=noErr) return status;
    for (NSDictionary *item in CFBridgingRelease(keys)) {
        if (![item[(__bridge NSString *)kHISymbolicHotKeyEnabled] boolValue]) continue;
        UInt32 keyCode=[item[(__bridge NSString *)kHISymbolicHotKeyCode] unsignedIntValue];
        UInt32 flags=[item[(__bridge NSString *)kHISymbolicHotKeyModifiers] unsignedIntValue];
        if (keyCode==code && (flags & (controlKey|cmdKey|optionKey|shiftKey))==mods) return 2;
    }
    EventHotKeyRef key=NULL;
    status=RegisterEventHotKey(code,mods,(EventHotKeyID){'MxSc',1},
        GetApplicationEventTarget(),kEventHotKeyExclusive,&key);
    if(status==eventHotKeyExistsErr) return 1;
    if(status!=noErr) return status;
    return UnregisterEventHotKey(key);
}

// A tap is installed only for an explicitly saved conflict. Match the physical
// key before inspecting flags. No other keystrokes are forwarded or retained.
typedef struct {
    CFMachPortRef tap;
    CFRunLoopSourceRef source;
    int code;
    CGEventFlags flags;
    bool held;
    void (*fire)(void);
} ShotPriority;

static CGEventRef priorityKey(CGEventTapProxy proxy, CGEventType type, CGEventRef event, void *context) {
    (void)proxy;
    ShotPriority *binding=context;
    if (type==kCGEventTapDisabledByTimeout) {
        binding->held=false;
        CGEventTapEnable(binding->tap,true);
        return event;
    }
    if (type!=kCGEventKeyDown && type!=kCGEventKeyUp) return event;
    if (CGEventGetIntegerValueField(event,kCGKeyboardEventKeycode)!=binding->code) return event;
    if (type==kCGEventKeyUp) {
        bool consumed=binding->held;
        binding->held=false;
        return consumed ? NULL : event;
    }
    if (recordingMode) return event;
    if (CGEventGetIntegerValueField(event,kCGKeyboardEventAutorepeat))
        return binding->held ? NULL : event;
    const CGEventFlags mask=kCGEventFlagMaskControl|kCGEventFlagMaskCommand|
        kCGEventFlagMaskAlternate|kCGEventFlagMaskShift;
    binding->held=(CGEventGetFlags(event)&mask)==binding->flags;
    if (!binding->held) return event;
    binding->fire();
    return NULL;
}

void mux_shot_release(ShotPriority *binding) {
    if (!binding) return;
    if (binding->tap) {
        CFMachPortInvalidate(binding->tap);
        CFRelease(binding->tap);
    }
    if (binding->source) {
        CFRunLoopRemoveSource(CFRunLoopGetMain(),binding->source,kCFRunLoopCommonModes);
        CFRelease(binding->source);
    }
    free(binding);
}

ShotPriority *mux_shot_priority(const char *name, bool control, bool command, bool alt, bool shift,
                                void (*fire)(void)) {
    int code=physicalCode(name);
    if (![NSThread isMainThread] || code<0 || !AXIsProcessTrusted() || (!command&&!control&&!alt)) return NULL;
    ShotPriority *binding=calloc(1,sizeof(*binding));
    if (!binding) return NULL;
    binding->code=code;
    binding->flags=(control?kCGEventFlagMaskControl:0)|(command?kCGEventFlagMaskCommand:0)|
        (alt?kCGEventFlagMaskAlternate:0)|(shift?kCGEventFlagMaskShift:0);
    binding->fire=fire;
    binding->tap=CGEventTapCreate(kCGSessionEventTap,kCGHeadInsertEventTap,kCGEventTapOptionDefault,
        CGEventMaskBit(kCGEventKeyDown)|CGEventMaskBit(kCGEventKeyUp),priorityKey,binding);
    if (binding->tap) binding->source=CFMachPortCreateRunLoopSource(NULL,binding->tap,0);
    if (!binding->source || !CGEventTapIsEnabled(binding->tap)) {
        mux_shot_release(binding);
        return NULL;
    }
    CFRunLoopAddSource(CFRunLoopGetMain(),binding->source,kCFRunLoopCommonModes);
    return binding;
}
