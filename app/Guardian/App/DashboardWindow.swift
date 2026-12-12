import AppKit
import SwiftUI

/// The full dashboard (System / Sessions / Prod Errors / Docker / Settings), opened from the menu.
/// It is an ordinary AppKit window rather than a SwiftUI `WindowGroup` scene, because a
/// scene would open at every launch and the app is meant to start silently in the menu bar.
@MainActor
final class DashboardWindow: NSObject, NSWindowDelegate {
    static let shared = DashboardWindow()

    private var window: NSWindow?

    func show(client: GuardianClient) {
        if window == nil {
            let hosting = NSHostingController(rootView: ContentView().environmentObject(client))
            let created = NSWindow(contentViewController: hosting)
            created.title = "Guardian"
            created.delegate = self
            created.styleMask = [.titled, .closable, .miniaturizable, .resizable]
            created.setContentSize(NSSize(width: 1060, height: 760))
            created.isReleasedWhenClosed = false
            created.center()
            created.setFrameAutosaveName("GuardianDashboard")
            window = created
        }
        NSApp.activate(ignoringOtherApps: true)
        let wasVisible = window?.isVisible == true
        window?.makeKeyAndOrderFront(nil)
        if !wasVisible, UserDefaults.standard.string(forKey: "guardian.dashboard.selection") == "errors" {
            ProdErrorsClient.shared.startPolling()
        }
    }

    func windowWillClose(_ notification: Notification) {
        ProdErrorsClient.shared.stopPolling()
    }
}
