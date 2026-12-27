#!/usr/bin/env python3
"""Regression: repeated transparent host status calls must not leak ObjC objects.

The Rust host calls the Objective-C status bridge from tokio worker threads.
That path reads the embedded extension identity and queries NetworkExtension
preferences on every takeover-view poll.  Foundation convenience objects are
autoreleased; without an explicit autorelease pool on those threads every call
leaks CFString/CFArray/NSDictionary/NETunnelProviderSession objects and the
desktop process footprint grows without bound.

This test compiles the real ObjC bridge into a synthetic app bundle with an
embedded extension descriptor and calls status repeatedly without an outer
autorelease pool (exactly like the Rust caller), measuring physical footprint.
"""
import pathlib
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
BRIDGE = ROOT / "src-tauri/native/transparent_host.m"
DRIVER = r'''
#import <Foundation/Foundation.h>
#import <CoreFoundation/CoreFoundation.h>
#import <mach/mach.h>
#include <stdlib.h>
extern void mux_transparent_host_status(const char *, void (*)(void *, const char *), void *);
static volatile int gDone = 0;
static void cb(void *ctx, const char *json) { (void)ctx; (void)json; gDone = 1; }
static unsigned long long fp(void) {
    task_vm_info_data_t info; mach_msg_type_number_t count = TASK_VM_INFO_COUNT;
    kern_return_t kr = task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &count);
    return kr == KERN_SUCCESS ? info.phys_footprint : 0;
}
int main(int argc, char **argv) {
    int n = argc > 1 ? atoi(argv[1]) : 420;
    unsigned long long at100 = 0;
    for (int i = 0; i < n; i++) {
        gDone = 0;
        mux_transparent_host_status("", cb, NULL);
        int spins = 0;
        while (!gDone && spins < 2000) { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.001, false); spins++; }
        if (i == 100) at100 = fp();
    }
    unsigned long long end = fp();
    printf("{\"samples\":%d,\"fp_after_100\":%llu,\"fp_end\":%llu,\"growth_bytes\":%lld}\n",
           n, at100, end, at100 ? (long long)(end - at100) : 0LL);
    return at100 ? 0 : 2;
}
'''
INFO = '''<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.mengmian.agentgate</string>
<key>CFBundleExecutable</key><string>HostProbe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>2.0.22</string>
<key>CFBundleVersion</key><string>2.0.22</string>
</dict></plist>
'''
EXT_INFO = '''<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.mengmian.agentgate.transparent</string>
<key>CFBundleShortVersionString</key><string>2.0.22</string>
<key>CFBundleVersion</key><string>2.0.22</string>
</dict></plist>
'''

def main() -> int:
    if sys.platform != "darwin":
        print("SKIP: macOS only")
        return 0
    if not BRIDGE.is_file():
        print(f"missing bridge: {BRIDGE}", file=sys.stderr)
        return 2
    with tempfile.TemporaryDirectory(prefix="mux-host-autorelease-") as tmp:
        base = pathlib.Path(tmp)
        driver = base / "driver.m"
        driver.write_text(DRIVER)
        bundle = base / "HostProbe.app"
        macos = bundle / "Contents/MacOS"
        ext = bundle / "Contents/Library/SystemExtensions/com.mengmian.agentgate.transparent.systemextension/Contents"
        macos.mkdir(parents=True)
        ext.mkdir(parents=True)
        binary = macos / "HostProbe"
        (bundle / "Contents/Info.plist").write_text(INFO)
        (ext / "Info.plist").write_text(EXT_INFO)
        cmd = [
            "clang", "-fobjc-arc", "-fblocks", "-O1", str(driver), str(BRIDGE),
            "-framework", "Foundation", "-framework", "NetworkExtension",
            "-framework", "Security", "-framework", "SystemExtensions",
            "-o", str(binary),
        ]
        built = subprocess.run(cmd, capture_output=True, text=True)
        if built.returncode != 0:
            print(built.stderr, file=sys.stderr)
            return 2
        run = subprocess.run([str(binary), "420"], capture_output=True, text=True, timeout=180)
        print(run.stdout.strip())
        if run.returncode != 0:
            print(run.stderr, file=sys.stderr)
            return run.returncode
        import json
        result = json.loads(run.stdout)
        growth = result["growth_bytes"]
        per_call = growth / 320.0
        print(f"per_call_bytes={per_call:.1f}")
        if growth > 1_500_000:
            print(f"FAIL: footprint grew {growth} bytes across 320 status calls ({per_call:.0f} B/call)")
            return 1
        print("PASS: footprint bounded across repeated status calls")
        return 0

if __name__ == "__main__":
    raise SystemExit(main())
