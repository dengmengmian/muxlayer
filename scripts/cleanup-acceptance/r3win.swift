import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

func copyAttr(_ el: AXUIElement, _ attr: String) -> AnyObject? {
    var value: CFTypeRef?
    let err = AXUIElementCopyAttributeValue(el, attr as CFString, &value)
    if err != .success { return nil }
    return value
}

func windowBounds(_ pid: pid_t) -> CGRect? {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { return nil }
    for info in list {
        guard let owner = info[kCGWindowOwnerPID as String] as? Int, owner == Int(pid),
              let layer = info[kCGWindowLayer as String] as? Int, layer == 0,
              let b = info[kCGWindowBounds as String] as? NSDictionary,
              let r = CGRect(dictionaryRepresentation: b)
        else { continue }
        if r.width > 300 && r.height > 200 {
            return r
        }
    }
    return nil
}

func postMouse(_ type: CGEventType, _ p: CGPoint) {
    if let e = CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: p, mouseButton: .left) {
        e.post(tap: .cghidEventTap)
    }
    usleep(15000)
}

func dragResize(_ pid: pid_t, _ w: Double, _ h: Double) -> Bool {
    guard let b = windowBounds(pid) else {
        fputs("window not found\n", stderr)
        return false
    }
    if abs(b.width - w) < 3 && abs(b.height - h) < 3 { return true }
    NSRunningApplication(processIdentifier: pid)?.activate(options: [.activateIgnoringOtherApps])
    usleep(250000)
    // Corner grab: try a few offsets from bottom-right corner in case the hit area differs.
    let offsets: [(Double, Double)] = [(-4, -4), (-8, -8), (-2, -2), (-10, -10)]
    for (dx, dy) in offsets {
        let start = CGPoint(x: b.maxX + dx, y: b.maxY + dy)
        let end = CGPoint(x: b.minX + w, y: b.minY + h)
        postMouse(.mouseMoved, start)
        postMouse(.leftMouseDown, start)
        let steps = 12
        for i in 1...steps {
            let t = Double(i) / Double(steps)
            let p = CGPoint(x: start.x + (end.x - start.x) * t, y: start.y + (end.y - start.y) * t)
            postMouse(.leftMouseDragged, p)
        }
        postMouse(.leftMouseUp, end)
        usleep(300000)
        if let nb = windowBounds(pid), abs(nb.width - w) < 5 && abs(nb.height - h) < 5 {
            return true
        }
        // If the first attempt didn't grab, move mouse away and retry from current bounds offset.
        if let nb = windowBounds(pid), abs(nb.width - b.width) > 20 || abs(nb.height - b.height) > 20 {
            return abs(nb.width - w) < 5 && abs(nb.height - h) < 5
        }
    }
    return false
}

let args = CommandLine.arguments
guard args.count >= 4, let pid = pid_t(args[2]) else {
    print("usage: r3win size <pid> | r3win resize <pid> <w> <h>")
    exit(2)
}
if args[1] == "move", args.count >= 6, let x = Double(args[3]), let y = Double(args[4]) {
    let appEl = AXUIElementCreateApplication(pid)
    if let ws = copyAttr(appEl, kAXWindowsAttribute) as? [AXUIElement], let w = ws.first {
        var pt = CGPoint(x: x, y: y)
        if let val = AXValueCreate(.cgPoint, &pt) {
            let err = AXUIElementSetAttributeValue(w, kAXPositionAttribute as CFString, val)
            print(err == .success ? "moved" : "failed")
            exit(err == .success ? 0 : 1)
        }
    }
    print("failed")
    exit(1)
}
if args[1] == "size" {
    if let b = windowBounds(pid) {
        print("x=\(Int(b.minX)) y=\(Int(b.minY)) w=\(Int(b.width)) h=\(Int(b.height))")
    } else {
        print("none")
    }
    exit(0)
}
guard args[1] == "resize", args.count >= 5, let w = Double(args[3]), let h = Double(args[4]) else {
    fputs("bad args\n", stderr)
    exit(2)
}
let ok = dragResize(pid, w, h)
print(ok ? "resized" : "failed")
exit(ok ? 0 : 1)
