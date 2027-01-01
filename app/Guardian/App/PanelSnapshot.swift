import AppKit
import SwiftUI

/// Draws a view to a PNG and exits, so the interface can be checked (and screenshotted for
/// docs) without clicking through the menu bar.
///
///     Guardian --render-panel <file.png> [--with-disk]
///     Guardian --render-dashboard <file.png> [--metric cpu|memory|swap] [--width <points>]
///
/// Both read the live `~/.guardian` state unless `--guardian-dir <dir>` names another
/// directory of the same files (a fixture). `--dark` and `--light` pick the appearance.
@MainActor
enum PanelSnapshot {
    static var links: [String: [CGFloat]] = [:]
    static let web = CommandLine.arguments.contains("--render-links")
    private static func value(after flag: String) -> String? {
        let args = CommandLine.arguments
        guard let index = args.firstIndex(of: flag), args.count > index + 1 else { return nil }
        return args[index + 1]
    }

    /// Draws the requested snapshot. Returns nil when the process was started normally.
    static func runIfRequested() -> Bool? {
        let panelPath = value(after: "--render-panel")
        let dashboardPath = value(after: "--render-dashboard")
        guard panelPath != nil || dashboardPath != nil else { return nil }

        let client = value(after: "--guardian-dir")
            .map { GuardianClient(directory: URL(fileURLWithPath: $0, isDirectory: true)) }
            ?? GuardianClient.shared
        client.refreshNow()

        if let panelPath {
            // Hook status and a disk scan come from the CLI looking at this machine,
            // so a fixture render leaves them empty.
            let live = value(after: "--guardian-dir") == nil
            if live { client.loadHookStatus() }
            if live && CommandLine.arguments.contains("--with-disk") {
                client.scanDisk()
                while client.diskScanning {
                    RunLoop.main.run(until: Date().addingTimeInterval(0.1))
                }
            }
            return draw(MenuBarView().environmentObject(client), width: nil, to: panelPath)
        }

        let metric = value(after: "--metric").flatMap(TrendMetric.init(rawValue:))
        let width = value(after: "--width").flatMap(Double.init) ?? 800
        guard let dashboardPath else { return false }
        if CommandLine.arguments.contains("--with-sidebar") {
            let height = value(after: "--height").flatMap(Double.init) ?? 760
            let dashboard = ContentView(previewMetric: metric)
                .frame(width: width, height: height)
                .environmentObject(client)
            return draw(dashboard, width: width, to: dashboardPath)
        }
        let dashboard = SystemDashboard(metric: metric, width: width - 32)
            .padding(16)
            .background(DashboardPalette.canvas)
            .tint(DashboardPalette.series)
            .buttonStyle(GuardianControlStyle())
            .environmentObject(client)
        return draw(dashboard, width: width, to: dashboardPath)
    }

    private static func draw(_ content: some View, width: Double?, to path: String) -> Bool {
        let appearance: NSAppearance? =
            CommandLine.arguments.contains("--dark") ? NSAppearance(named: .darkAqua)
            : CommandLine.arguments.contains("--light") ? NSAppearance(named: .aqua)
            : nil
        let root = content
            .frame(width: width.map { CGFloat($0) })
            .background(Color(nsColor: .windowBackgroundColor))
        let view = NSHostingView(rootView: root)
        view.frame = NSRect(origin: .zero, size: view.fittingSize)
        let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        if let appearance { window.appearance = appearance }
        window.contentView = view
        view.layoutSubtreeIfNeeded()
        // Give SwiftUI a moment to finish its first layout pass.
        RunLoop.main.run(until: Date().addingTimeInterval(0.6))
        view.frame = NSRect(origin: .zero, size: view.fittingSize)
        view.layoutSubtreeIfNeeded()

        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return false }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        guard let png = bitmap.representation(using: .png, properties: [:]) else { return false }
        do {
            if let file = value(after: "--render-links") {
                try JSONEncoder().encode(links).write(to: URL(fileURLWithPath: file))
            }
            try png.write(to: URL(fileURLWithPath: path))
            return true
        } catch {
            return false
        }
    }
}

/// Only the local, read-only web preview records these navigation targets.
/// Native layout supplies their positions even when the sidebar or text changes size.
extension View {
    @MainActor @ViewBuilder
    func previewLink(_ action: String) -> some View {
        if PanelSnapshot.web {
            background(GeometryReader { geometry in
                Color.clear.onChange(of: geometry.frame(in: .global), initial: true) { _, rect in
                    PanelSnapshot.links[action] = [rect.minX, rect.minY, rect.width, rect.height]
                }
            })
        } else {
            self
        }
    }
}
