#import <Carbon/Carbon.h>
#import <Foundation/Foundation.h>

// RegisterEventHotKey accepts shared registrations by default. Probe with the
// exclusive flag only while configuring the shortcut, never on a key press.
int mux_shot_check_key(const char *name, bool control, bool command, bool alt, bool shift) {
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
    else return paramErr;
    UInt32 mods=(control?controlKey:0)|(command?cmdKey:0)|(alt?optionKey:0)|(shift?shiftKey:0);
    CFArrayRef keys=NULL;
    OSStatus status=CopySymbolicHotKeys(&keys);
    if (status!=noErr) return status;
    for (NSDictionary *item in CFBridgingRelease(keys)) {
        if (![item[(__bridge NSString *)kHISymbolicHotKeyEnabled] boolValue]) continue;
        UInt32 keyCode=[item[(__bridge NSString *)kHISymbolicHotKeyCode] unsignedIntValue];
        UInt32 flags=[item[(__bridge NSString *)kHISymbolicHotKeyModifiers] unsignedIntValue];
        if (keyCode==code && (flags & (controlKey|cmdKey|optionKey|shiftKey))==mods) return 1;
    }
    EventHotKeyRef key=NULL;
    status=RegisterEventHotKey(code,mods,(EventHotKeyID){'MxSc',1},
        GetApplicationEventTarget(),kEventHotKeyExclusive,&key);
    if(status==eventHotKeyExistsErr) return 1;
    if(status!=noErr) return status;
    return UnregisterEventHotKey(key);
}
