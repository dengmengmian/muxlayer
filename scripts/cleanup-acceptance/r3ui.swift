import Foundation
import ApplicationServices
import CoreGraphics
import AppKit

func axErrorName(_ e: AXError) -> String { return "\(e.rawValue)" }

func copyAttr(_ el: AXUIElement, _ attr: String) -> AnyObject? {
    var value: CFTypeRef?
    let err = AXUIElementCopyAttributeValue(el, attr as CFString, &value)
    if err != .success { return nil }
    return value
}

func stringAttr(_ el: AXUIElement, _ attr: String) -> String? {
    guard let v = copyAttr(el, attr) else { return nil }
    if let s = v as? String { return s }
    return nil
}

func pointAttr(_ el: AXUIElement, _ attr: String) -> CGPoint? {
    guard let v = copyAttr(el, attr) else { return nil }
    guard CFGetTypeID(v) == AXValueGetTypeID() else { return nil }
    var p = CGPoint.zero
    if AXValueGetValue(v as! AXValue, .cgPoint, &p) { return p }
    return nil
}
func sizeAttr(_ el: AXUIElement, _ attr: String) -> CGSize? {
    guard let v = copyAttr(el, attr) else { return nil }
    guard CFGetTypeID(v) == AXValueGetTypeID() else { return nil }
    var s = CGSize.zero
    if AXValueGetValue(v as! AXValue, .cgSize, &s) { return s }
    return nil
}

func dumpElement(_ el: AXUIElement, depth: Int, path: String, maxDepth: Int) {
    let role = stringAttr(el, kAXRoleAttribute) ?? "?"
    let sub = stringAttr(el, kAXSubroleAttribute) ?? ""
    let title = stringAttr(el, kAXTitleAttribute) ?? ""
    let desc = stringAttr(el, kAXDescriptionAttribute) ?? ""
    let value = stringAttr(el, kAXValueAttribute) ?? ""
    let ident = stringAttr(el, kAXIdentifierAttribute) ?? ""
    let help = stringAttr(el, kAXHelpAttribute) ?? ""
    var flags: [String] = []
    if let en = copyAttr(el, kAXEnabledAttribute) as? Bool { flags.append("en=\(en ? 1 : 0)") }
    if let foc = copyAttr(el, kAXFocusedAttribute) as? Bool { flags.append("foc=\(foc ? 1 : 0)") }
    if let sel = copyAttr(el, kAXSelectedAttribute) as? Bool { flags.append("sel=\(sel ? 1 : 0)") }
    if let chk = copyAttr(el, kAXMenuItemMarkCharAttribute) as? String, !chk.isEmpty { flags.append("mark=\(chk)") }
    if let v = copyAttr(el, kAXValueAttribute) as? NSNumber { flags.append("num=\(v)") }
    if let p = pointAttr(el, kAXPositionAttribute), let s = sizeAttr(el, kAXSizeAttribute) {
        flags.append("pos=\(Int(p.x)),\(Int(p.y)) size=\(Int(s.width))x\(Int(s.height))")
    }
    func clean(_ s: String, _ max: Int = 160) -> String {
        let t = s.replacingOccurrences(of: "\n", with: "\\n").replacingOccurrences(of: "\t", with: "\\t")
        if t.count > max { return String(t.prefix(max)) + "…" }
        return t
    }
    var line = "\(String(repeating: "  ", count: depth))[\(path)] \(role)"
    if !sub.isEmpty { line += " sub=\(sub)" }
    if !title.isEmpty { line += " title=\"\(clean(title))\"" }
    if !desc.isEmpty { line += " desc=\"\(clean(desc, 100))\"" }
    if !ident.isEmpty { line += " id=\"\(clean(ident, 60))\"" }
    if !value.isEmpty { line += " value=\"\(clean(value))\"" }
    if !help.isEmpty { line += " help=\"\(clean(help, 80))\"" }
    if !flags.isEmpty { line += " \(flags.joined(separator: " "))" }
    print(line)
    if depth >= maxDepth { return }
    if let children = copyAttr(el, kAXChildrenAttribute) as? [AXUIElement] {
        for (i, c) in children.enumerated() {
            dumpElement(c, depth: depth + 1, path: "\(path).\(i)", maxDepth: maxDepth)
        }
    }
}

func findTextElement(_ el: AXUIElement, depth: Int, maxDepth: Int, needle: String) -> Bool {
    let role = stringAttr(el, kAXRoleAttribute) ?? ""
    let title = stringAttr(el, kAXTitleAttribute) ?? ""
    let desc = stringAttr(el, kAXDescriptionAttribute) ?? ""
    let value = stringAttr(el, kAXValueAttribute) ?? ""
    if role == "AXStaticText" || role == "AXButton" || role == "AXLink" || role == "AXHeading" {
        if title.contains(needle) || desc.contains(needle) || value.contains(needle) { return true }
    }
    if depth >= maxDepth { return false }
    if let children = copyAttr(el, kAXChildrenAttribute) as? [AXUIElement] {
        for c in children {
            if findTextElement(c, depth: depth + 1, maxDepth: maxDepth, needle: needle) { return true }
        }
    }
    return false
}

func findButtonElement(_ el: AXUIElement, depth: Int, maxDepth: Int, needle: String) -> AXUIElement? {
    let role = stringAttr(el, kAXRoleAttribute) ?? ""
    if role == "AXButton" || role == "AXLink" {
        let title = stringAttr(el, kAXTitleAttribute) ?? ""
        let desc = stringAttr(el, kAXDescriptionAttribute) ?? ""
        let value = stringAttr(el, kAXValueAttribute) ?? ""
        if title.contains(needle) || desc.contains(needle) || value.contains(needle) {
            return el
        }
    }
    if depth >= maxDepth { return nil }
    if let children = copyAttr(el, kAXChildrenAttribute) as? [AXUIElement] {
        for c in children {
            if let hit = findButtonElement(c, depth: depth + 1, maxDepth: maxDepth, needle: needle) {
                return hit
            }
        }
    }
    return nil
}

func trimWS(_ s: String) -> String {
    return s.trimmingCharacters(in: .whitespacesAndNewlines)
}

func findMainArea(_ el: AXUIElement, depth: Int, maxDepth: Int) -> AXUIElement? {
    let sub = stringAttr(el, kAXSubroleAttribute) ?? ""
    if sub == "AXLandmarkMain" { return el }
    if depth >= maxDepth { return nil }
    if let children = copyAttr(el, kAXChildrenAttribute) as? [AXUIElement] {
        for c in children {
            if let hit = findMainArea(c, depth: depth + 1, maxDepth: maxDepth) { return hit }
        }
    }
    return nil
}

func findExactRoleElement(_ el: AXUIElement, depth: Int, maxDepth: Int, role: String, needle: String, exact: Bool = true) -> AXUIElement? {
    let r = stringAttr(el, kAXRoleAttribute) ?? ""
    if r == role {
        let title = trimWS(stringAttr(el, kAXTitleAttribute) ?? "")
        let desc = trimWS(stringAttr(el, kAXDescriptionAttribute) ?? "")
        let value = trimWS(stringAttr(el, kAXValueAttribute) ?? "")
        let matched = exact
            ? (title == needle || desc == needle || value == needle)
            : (title.contains(needle) || desc.contains(needle) || value.contains(needle))
        if matched { return el }
    }
    if depth >= maxDepth { return nil }
    if let children = copyAttr(el, kAXChildrenAttribute) as? [AXUIElement] {
        for c in children {
            if let hit = findExactRoleElement(c, depth: depth + 1, maxDepth: maxDepth, role: role, needle: needle, exact: exact) { return hit }
        }
    }
    return nil
}

func getWindows() -> [[String: Any]] {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let info = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { return [] }
    return info
}

let args = CommandLine.arguments
let cmd = args.count > 1 ? args[1] : "help"

switch cmd {
case "trusted":
    print("trusted=\(AXIsProcessTrusted())")
case "windows":
    for w in getWindows() {
        let owner = w[kCGWindowOwnerName as String] as? String ?? ""
        let pid = w[kCGWindowOwnerPID as String] as? Int ?? 0
        let num = w[kCGWindowNumber as String] as? Int ?? 0
        let name = w[kCGWindowName as String] as? String ?? ""
        let layer = w[kCGWindowLayer as String] as? Int ?? 0
        let bounds = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
        let x = bounds["X"] as? Double ?? 0, y = bounds["Y"] as? Double ?? 0
        let wd = bounds["Width"] as? Double ?? 0, ht = bounds["Height"] as? Double ?? 0
        print("window id=\(num) pid=\(pid) layer=\(layer) owner=\"\(owner)\" name=\"\(name)\" bounds=\(Int(x)),\(Int(y)),\(Int(wd)),\(Int(ht))")
    }
case "hastext":
    guard args.count >= 4, let pid = pid_t(args[2]) else { fputs("usage: hastext <pid> <needle> [maxDepth]\n", stderr); exit(2) }
    let needle = args[3]
    let maxDepth = args.count > 4 ? Int(args[4]) ?? 16 : 16
    let app = AXUIElementCreateApplication(pid)
    var found = false
    if let windows = copyAttr(app, kAXWindowsAttribute) as? [AXUIElement] {
        for w in windows {
            if findTextElement(w, depth: 1, maxDepth: maxDepth, needle: needle) { found = true; break }
        }
    }
    print(found ? "found" : "notfound")
    exit(found ? 0 : 1)
case "press_text":
    guard args.count >= 4, let pid = pid_t(args[2]) else { fputs("usage: press_text <pid> <substr> [maxDepth]\n", stderr); exit(2) }
    let needle = args[3]
    let maxDepth = args.count > 4 ? Int(args[4]) ?? 16 : 16
    let app = AXUIElementCreateApplication(pid)
    var hit: AXUIElement? = nil
    if let windows = copyAttr(app, kAXWindowsAttribute) as? [AXUIElement] {
        for w in windows {
            if let f = findButtonElement(w, depth: 1, maxDepth: maxDepth, needle: needle) { hit = f; break }
        }
    }
    guard let btn = hit else { print("notfound"); exit(1) }
    let err = AXUIElementPerformAction(btn, kAXPressAction as CFString)
    print("press action=\(kAXPressAction) result=\(axErrorName(err))")
    exit(err == .success ? 0 : 1)
case "press_main", "press_main_contains":
    guard args.count >= 5, let pid = pid_t(args[2]) else { fputs("usage: press_main <pid> <role> <text> [maxDepth]\n", stderr); exit(2) }
    let exact = cmd == "press_main"
    let role = args[3]
    let needle = args[4]
    let maxDepth = args.count > 5 ? Int(args[5]) ?? 22 : 22
    let app = AXUIElementCreateApplication(pid)
    var hit: AXUIElement? = nil
    if let windows = copyAttr(app, kAXWindowsAttribute) as? [AXUIElement] {
        for w in windows {
            if let main = findMainArea(w, depth: 0, maxDepth: 8) {
                if let f = findExactRoleElement(main, depth: 0, maxDepth: maxDepth, role: role, needle: needle, exact: exact) {
                    hit = f
                    break
                }
            }
        }
    }
    guard let btn = hit else { print("notfound"); exit(1) }
    let err = AXUIElementPerformAction(btn, kAXPressAction as CFString)
    print("press action=\(kAXPressAction) result=\(axErrorName(err))")
    exit(err == .success ? 0 : 1)
case "dump":
    guard args.count >= 3, let pid = pid_t(args[2]) else { fputs("usage: dump <pid> [maxDepth] [maxChildren]\n", stderr); exit(2) }
    let maxDepth = args.count > 3 ? Int(args[3]) ?? 12 : 12
    let app = AXUIElementCreateApplication(pid)
    print("[app] pid=\(pid)")
    if let windows = copyAttr(app, kAXWindowsAttribute) as? [AXUIElement] {
        for (wi, w) in windows.enumerated() {
            print("[window \(wi)]")
            dumpElement(w, depth: 1, path: "w\(wi)", maxDepth: maxDepth)
        }
    }
case "menubar":
    guard args.count >= 3, let pid = pid_t(args[2]) else { exit(2) }
    let app = AXUIElementCreateApplication(pid)
    if let mb = copyAttr(app, kAXMenuBarAttribute) {
        dumpElement(mb as! AXUIElement, depth: 0, path: "mb", maxDepth: 6)
    }
case "press":
    guard args.count >= 4, let pid = pid_t(args[2]) else { fputs("usage: press <pid> <path> [action]\n", stderr); exit(2) }
    let targetPath = args[3]
    let action = args.count > 4 ? args[4] : kAXPressAction
    let parts = targetPath.split(separator: ".").map(String.init)
    guard let first = parts.first else { exit(2) }
    let app = AXUIElementCreateApplication(pid)
    var cur: AXUIElement? = nil
    if first == "w0" || first.hasPrefix("w") {
        if let windows = copyAttr(app, kAXWindowsAttribute) as? [AXUIElement] {
            let idx = Int(first.dropFirst()) ?? 0
            if idx < windows.count { cur = windows[idx] }
        }
    } else if first == "mb" {
        if let mb = copyAttr(app, kAXMenuBarAttribute) { cur = (mb as! AXUIElement) }
    } else if first == "app" {
        cur = app
    }
    if cur == nil { fputs("path root not found\n", stderr); exit(3) }
    if parts.count > 1 {
        var indexParts = parts
        if first == "app" || first.hasPrefix("w") || first == "mb" { indexParts = Array(parts.dropFirst()) }
        for part in indexParts {
            let idx = Int(part) ?? -1
            guard let children = copyAttr(cur!, kAXChildrenAttribute) as? [AXUIElement], idx >= 0, idx < children.count else {
                fputs("child path \(part) not found under \(targetPath)\n", stderr); exit(4)
            }
            cur = children[idx]
        }
    } else {
        // path like w0.3 -> handled above; if only root given, press root
        if first == "w0" && parts.count == 1 { /* root */ }
        if first == "app" { /* app root */ }
        else {
            // parts for w0.N handled by loop? first was consumed; redo for w root indexing
            let rest = parts.dropFirst()
            for part in rest {
                let idx = Int(part) ?? -1
                guard let children = copyAttr(cur!, kAXChildrenAttribute) as? [AXUIElement], idx >= 0, idx < children.count else { exit(4) }
                cur = children[idx]
            }
        }
    }
    let err = AXUIElementPerformAction(cur!, action as CFString)
    print("press action=\(action) result=\(axErrorName(err))")
    if err != .success { exit(1) }
case "get":
    guard args.count >= 4, let pid = pid_t(args[2]) else { exit(2) }
    // get <pid> <path> <attribute>
    let parts = args[3].split(separator: ".").map(String.init)
    let attr = args.count > 4 ? args[4] : kAXTitleAttribute
    let app = AXUIElementCreateApplication(pid)
    var cur: AXUIElement? = nil
    if let first = parts.first, first.hasPrefix("w") {
        if let windows = copyAttr(app, kAXWindowsAttribute) as? [AXUIElement] {
            let idx = Int(first.dropFirst()) ?? 0
            if idx < windows.count { cur = windows[idx] }
        }
        for part in parts.dropFirst() {
            let idx = Int(part) ?? -1
            guard let children = copyAttr(cur!, kAXChildrenAttribute) as? [AXUIElement], idx >= 0, idx < children.count else { exit(4) }
            cur = children[idx]
        }
    } else if parts.first == "app" {
        cur = app
        for part in parts.dropFirst() {
            let idx = Int(part) ?? -1
            guard let children = copyAttr(cur!, kAXChildrenAttribute) as? [AXUIElement], idx >= 0, idx < children.count else { exit(4) }
            cur = children[idx]
        }
    }
    if let cur = cur, let v = copyAttr(cur, attr) { print("\(v)") } else { exit(5) }
case "setvalue":
    guard args.count >= 6, let pid = pid_t(args[2]) else { fputs("usage: setvalue <pid> <path> <attr> <value>\n", stderr); exit(2) }
    let app = AXUIElementCreateApplication(pid)
    let parts = args[3].split(separator: ".").map(String.init)
    var cur: AXUIElement? = nil
    if let first = parts.first, first.hasPrefix("w") {
        if let windows = copyAttr(app, kAXWindowsAttribute) as? [AXUIElement] {
            let idx = Int(first.dropFirst()) ?? 0
            if idx < windows.count { cur = windows[idx] }
        }
        for part in parts.dropFirst() {
            let idx = Int(part) ?? -1
            guard let children = copyAttr(cur!, kAXChildrenAttribute) as? [AXUIElement], idx >= 0, idx < children.count else { exit(4) }
            cur = children[idx]
        }
    } else if parts.first == "app" {
        cur = app
        for part in parts.dropFirst() {
            let idx = Int(part) ?? -1
            guard let children = copyAttr(cur!, kAXChildrenAttribute) as? [AXUIElement], idx >= 0, idx < children.count else { exit(4) }
            cur = children[idx]
        }
    }
    guard let target = cur else { exit(3) }
    let err = AXUIElementSetAttributeValue(target, args[4] as CFString, args[5] as CFString)
    print("setvalue result=\(axErrorName(err))")
    if err != .success { exit(1) }
case "clickpath":
    guard args.count >= 4, let pid = pid_t(args[2]) else { fputs("usage: clickpath <pid> <path>\n", stderr); exit(2) }
    let app = AXUIElementCreateApplication(pid)
    let parts = args[3].split(separator: ".").map(String.init)
    var cur: AXUIElement? = nil
    if let first = parts.first, first.hasPrefix("w") {
        if let windows = copyAttr(app, kAXWindowsAttribute) as? [AXUIElement] {
            let idx = Int(first.dropFirst()) ?? 0
            if idx < windows.count { cur = windows[idx] }
        }
        for part in parts.dropFirst() {
            let idx = Int(part) ?? -1
            guard let children = copyAttr(cur!, kAXChildrenAttribute) as? [AXUIElement], idx >= 0, idx < children.count else { exit(4) }
            cur = children[idx]
        }
    }
    guard let target = cur, let p = pointAttr(target, kAXPositionAttribute), let sz = sizeAttr(target, kAXSizeAttribute) else { exit(3) }
    let cx = p.x + sz.width / 2
    let cy = p.y + sz.height / 2
    let pt = CGPoint(x: cx, y: cy)
    let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: pt, mouseButton: .left)
    let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: pt, mouseButton: .left)
    down?.post(tap: .cghidEventTap); usleep(60_000); up?.post(tap: .cghidEventTap)
    print("clicked path at \(Int(cx)),\(Int(cy))")
case "scroll":
    guard args.count >= 5, let x = Double(args[2]), let y = Double(args[3]), let dy = Int32(args[4]) else { fputs("usage: scroll x y dy\n", stderr); exit(2) }
    let move = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: CGPoint(x: x, y: y), mouseButton: .left)
    move?.post(tap: .cghidEventTap); usleep(40_000)
    if let ev = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: dy, wheel2: 0, wheel3: 0) {
        ev.post(tap: .cghidEventTap)
    }
    print("scrolled \(dy)")
case "front":
    let ws = NSWorkspace.shared.frontmostApplication
    print("frontmost pid=\(ws?.processIdentifier ?? -1) name=\(ws?.localizedName ?? "") bundle=\(ws?.bundleIdentifier ?? "")")
case "keyto":
    guard args.count >= 4, let pid = pid_t(args[2]), let code = UInt16(args[3]) else { exit(2) }
    var flags: CGEventFlags = []
    if args.count > 4 {
        for m in args[4].split(separator: ",") {
            switch m {
            case "cmd": flags.insert(.maskCommand)
            case "shift": flags.insert(.maskShift)
            case "alt": flags.insert(.maskAlternate)
            case "ctrl": flags.insert(.maskControl)
            default: break
            }
        }
    }
    let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true)
    down?.flags = flags
    let up = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false)
    up?.flags = flags
    if let d = down { d.postToPid(pid) }
    usleep(30_000)
    if let u = up { u.postToPid(pid) }
    print("keyto \(pid) \(code)")
case "typeto":
    guard args.count >= 4, let pid = pid_t(args[2]) else { exit(2) }
    let text = args[3]
    let chars = Array(text.utf16)
    for ch in chars {
        var c = ch
        let down = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: true)
        down?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &c)
        let up = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: false)
        up?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &c)
        if let d = down { d.postToPid(pid) }
        usleep(8_000)
        if let u = up { u.postToPid(pid) }
    }
    print("typedto \(text.count)")
case "movewin":
    guard args.count >= 5, let pid = pid_t(args[2]), let x = Double(args[3]), let y = Double(args[4]) else { exit(2) }
    let appEl = AXUIElementCreateApplication(pid)
    if let windows = copyAttr(appEl, kAXWindowsAttribute) as? [AXUIElement], let w = windows.first {
        var pt = CGPoint(x: x, y: y)
        if let v = AXValueCreate(.cgPoint, &pt) {
            let e = AXUIElementSetAttributeValue(w, kAXPositionAttribute as CFString, v)
            print("move result=\(axErrorName(e))")
        }
        if args.count >= 7, let wd = Double(args[5]), let ht = Double(args[6]) {
            var sz = CGSize(width: wd, height: ht)
            if let v = AXValueCreate(.cgSize, &sz) {
                let e = AXUIElementSetAttributeValue(w, kAXSizeAttribute as CFString, v)
                print("size result=\(axErrorName(e))")
            }
        }
    }
case "activate":
    guard args.count >= 3, let pid = pid_t(args[2]) else { exit(2) }
    if let app = NSRunningApplication(processIdentifier: pid) {
        let ok = app.activate(options: [.activateIgnoringOtherApps])
        print("activate=\(ok)")
    }
case "click":
    guard args.count >= 4, let x = Double(args[2]), let y = Double(args[3]) else { exit(2) }
    let pt = CGPoint(x: x, y: y)
    let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: pt, mouseButton: .left)
    let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: pt, mouseButton: .left)
    down?.post(tap: .cghidEventTap); usleep(60_000); up?.post(tap: .cghidEventTap)
    print("clicked \(x),\(y)")
case "clickto":
    guard args.count >= 5, let pid = pid_t(args[2]), let x = Double(args[3]), let y = Double(args[4]) else { exit(2) }
    let pt = CGPoint(x: x, y: y)
    let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: pt, mouseButton: .left)
    let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: pt, mouseButton: .left)
    if let d = down { d.postToPid(pid) }
    usleep(60_000)
    if let u = up { u.postToPid(pid) }
    print("clickto \(pid) \(x),\(y)")
case "scrollto":
    guard args.count >= 6, let pid = pid_t(args[2]), let x = Double(args[3]), let y = Double(args[4]), let dy = Int32(args[5]) else { exit(2) }
    if let ev = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: dy, wheel2: 0, wheel3: 0) {
        ev.location = CGPoint(x: x, y: y)
        ev.postToPid(pid)
    }
    print("scrollto \(pid) \(dy)")
case "key":
    guard args.count >= 3, let code = UInt16(args[2]) else { exit(2) }
    var flags: CGEventFlags = []
    if args.count > 3 {
        for m in args[3].split(separator: ",") {
            switch m {
            case "cmd": flags.insert(.maskCommand)
            case "shift": flags.insert(.maskShift)
            case "alt": flags.insert(.maskAlternate)
            case "ctrl": flags.insert(.maskControl)
            default: break
            }
        }
    }
    let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true)
    down?.flags = flags
    let up = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false)
    up?.flags = flags
    down?.post(tap: .cghidEventTap); usleep(30_000); up?.post(tap: .cghidEventTap)
    print("key \(code) flags=\(flags.rawValue)")
case "type":
    guard args.count >= 3 else { exit(2) }
    let text = args[2]
    let chars = Array(text.utf16)
    for ch in chars {
        var c = ch
        let down = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: true)
        down?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &c)
        let up = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: false)
        up?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &c)
        down?.post(tap: .cghidEventTap); usleep(8_000); up?.post(tap: .cghidEventTap)
    }
    print("typed \(text.count) chars")
case "focuswin":
    guard args.count >= 3, let pid = pid_t(args[2]) else { exit(2) }
    if let app = NSRunningApplication(processIdentifier: pid) {
        app.activate(options: [.activateIgnoringOtherApps])
        let appEl = AXUIElementCreateApplication(pid)
        if let windows = copyAttr(appEl, kAXWindowsAttribute) as? [AXUIElement], let w = windows.first {
            AXUIElementPerformAction(w, kAXRaiseAction as CFString)
            AXUIElementSetAttributeValue(w, kAXMainAttribute as CFString, kCFBooleanTrue)
            print("focused")
        }
    }
case "screenshot":
    guard args.count >= 3 else { exit(2) }
    _ = args
    print("use screencapture command instead")
default:
    print("usage: r23ui trusted|windows|dump <pid> [depth]|menubar <pid>|press <pid> <path> [action]|get <pid> <path> <attr>|activate <pid>|focuswin <pid>|click x y|key code [mods]|type text")
}
