// Exercise the native filter without posting any keystrokes to the system.
#import "../shortcut.m"

static int captures;
static void capture(void) { ++captures; }

static bool consumed(ShotPriority *binding, int key, CGEventFlags mods, bool down, bool repeat) {
    CGEventRef e=CGEventCreateKeyboardEvent(NULL,key,down);
    assert(e);
    CGEventSetFlags(e,mods);
    CGEventSetIntegerValueField(e,kCGKeyboardEventAutorepeat,repeat);
    bool filtered=!priorityKey(NULL,down?kCGEventKeyDown:kCGEventKeyUp,e,binding);
    CFRelease(e);
    return filtered;
}

int main(void) {
    CGEventFlags flags=kCGEventFlagMaskCommand|kCGEventFlagMaskShift;
    ShotPriority binding={.code=kVK_ANSI_A,.flags=flags,.fire=capture};
    assert(!consumed(&binding,kVK_ANSI_B,flags,true,false));
    assert(!consumed(&binding,kVK_ANSI_A,flags|kCGEventFlagMaskControl,true,false));
    assert(!consumed(&binding,kVK_ANSI_A,flags,false,false));
    recordingMode=&binding;
    assert(!consumed(&binding,kVK_ANSI_A,flags,true,false));
    recordingMode=NULL;
    assert(captures==0);
    assert(consumed(&binding,kVK_ANSI_A,flags,true,false));
    assert(consumed(&binding,kVK_ANSI_A,flags,true,true));
    assert(consumed(&binding,kVK_ANSI_A,0,false,false));
    assert(!consumed(&binding,kVK_ANSI_A,0,true,false));
    assert(captures==1);
}
