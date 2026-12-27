#!/usr/bin/env python3
"""Regression: transparent host preference cache lifecycle invalidation.

Compiles the real Objective-C bridge with the test-only cache hooks enabled
and checks the generation guard used to stop stale async preference loads
from repopulating cache after a lifecycle operation, that a missing manager is
never cached, and that status remains callable without prefs.
"""
import pathlib
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
BRIDGE = ROOT / "src-tauri/native/transparent_host.m"
DRIVER = r'''
#import <Foundation/Foundation.h>
#include <stdio.h>
#include <stdint.h>
extern uint64_t mux_transparent_host_test_cache_generation(void);
extern BOOL mux_transparent_host_test_cache_generation_matches(uint64_t generation);
extern void mux_transparent_host_test_cache_clear(void);
extern BOOL mux_transparent_host_test_cache_set_nil(const char *extension_id);
extern BOOL mux_transparent_host_test_cache_get_loaded(const char *extension_id);
extern void mux_transparent_host_status(const char *extension_id,
                                        void (*callback)(void *, const char *), void *context);

static volatile int gDone = 0;
static void cb(void *context, const char *json) {
    (void)context;
    (void)json;
    gDone = 1;
}

int main(void) {
    uint64_t before = mux_transparent_host_test_cache_generation();
    mux_transparent_host_test_cache_clear();
    uint64_t after = mux_transparent_host_test_cache_generation();
    if (after <= before) {
        fprintf(stderr, "generation did not advance on clear: %llu -> %llu\n",
                before, after);
        return 1;
    }
    if (mux_transparent_host_test_cache_generation_matches(before)) {
        fprintf(stderr, "stale generation still matched after clear\n");
        return 1;
    }
    if (!mux_transparent_host_test_cache_generation_matches(after)) {
        fprintf(stderr, "current generation did not match\n");
        return 1;
    }
    if (!mux_transparent_host_test_cache_set_nil("com.mengmian.agentgate.transparent")) {
        fprintf(stderr, "set-nil hook failed\n");
        return 1;
    }
    if (mux_transparent_host_test_cache_get_loaded("com.mengmian.agentgate.transparent")) {
        fprintf(stderr, "missing manager was cached as loaded\n");
        return 1;
    }
    if (mux_transparent_host_test_cache_get_loaded("com.mengmian.other")) {
        fprintf(stderr, "cache leaked across extension ids\n");
        return 1;
    }
    for (int i = 0; i < 5; i++) {
        gDone = 0;
        mux_transparent_host_status("", cb, NULL);
        int spins = 0;
        while (!gDone && spins < 2000) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.001, false);
            spins++;
        }
        if (!gDone) {
            fprintf(stderr, "status callback did not fire\n");
            return 1;
        }
    }
    printf("{\"generation_before\":%llu,\"generation_after\":%llu,\"nil_cached\":false}\n",
           before, after);
    return 0;
}
'''
INFO = '''<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.mengmian.agentgate</string>
<key>CFBundleExecutable</key><string>CacheProbe</string>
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
    with tempfile.TemporaryDirectory(prefix="mux-host-cache-") as tmp:
        base = pathlib.Path(tmp)
        driver = base / "driver.m"
        driver.write_text(DRIVER)
        bundle = base / "CacheProbe.app"
        macos = bundle / "Contents/MacOS"
        ext = bundle / "Contents/Library/SystemExtensions/com.mengmian.agentgate.transparent.systemextension/Contents"
        macos.mkdir(parents=True)
        ext.mkdir(parents=True)
        binary = macos / "CacheProbe"
        (bundle / "Contents/Info.plist").write_text(INFO)
        (ext / "Info.plist").write_text(EXT_INFO)
        cmd = [
            "clang", "-fobjc-arc", "-fblocks", "-O1",
            "-DMUXLAYER_TRANSPARENT_HOST_TESTING",
            str(driver), str(BRIDGE),
            "-framework", "Foundation", "-framework", "NetworkExtension",
            "-framework", "Security", "-framework", "SystemExtensions",
            "-o", str(binary),
        ]
        built = subprocess.run(cmd, capture_output=True, text=True)
        if built.returncode != 0:
            print(built.stderr, file=sys.stderr)
            return 2
        run = subprocess.run([str(binary)], capture_output=True, text=True, timeout=120)
        if run.stdout.strip():
            print(run.stdout.strip())
        if run.returncode != 0:
            print(run.stderr, file=sys.stderr)
            return run.returncode
        print("PASS: cache generation guard and extension-id isolation verified")
        return 0


if __name__ == "__main__":
    raise SystemExit(main())