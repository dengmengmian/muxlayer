import AppKit
import Foundation

/// Headless native host. It owns the Network Extension configuration and serves
/// the typed local control channel. It never runs remote commands or file access.
@main
final class MeshViaMacHostApp: NSObject, NSApplicationDelegate {
    private var server: ControlServer?
    private var statusItem: NSStatusItem?

    static func main() {
        let application = NSApplication.shared
        let delegate = MeshViaMacHostApp()
        application.delegate = delegate
        application.setActivationPolicy(.accessory)
        application.run()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let coordinator = ControlCoordinator()
        let server = ControlServer(coordinator: coordinator)
        do {
            try server.start()
            NSLog("MeshVia control server listening at %@", ControlServer.defaultSocketPath())
        } catch {
            NSLog("MeshVia control server failed: %@", String(describing: error))
        }
        self.server = server

        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.title = "MeshVia"
        let menu = NSMenu()
        menu.addItem(NSMenuItem(title: "MeshVia native VPN host (P0)", action: nil, keyEquivalent: ""))
        menu.addItem(.separator())
        menu.addItem(NSMenuItem(title: "Quit", action: #selector(quit), keyEquivalent: "q"))
        item.menu = menu
        statusItem = item
    }

    @objc private func quit() {
        server?.stop()
        NSApp.terminate(nil)
    }

    func applicationWillTerminate(_ notification: Notification) {
        server?.stop()
    }
}
