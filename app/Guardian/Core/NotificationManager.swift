import Foundation
import UserNotifications

/// Tells the person, not just the agent, when something needs them.
///
/// Disk alerts escalate at 15, 5 and 1 GB. Re-arm only after a 2 GB margin
/// above each threshold so swap fluctuations don't produce repeated alerts.
struct DiskAlerts {
    private var level = 0

    mutating func crossed(free: Double) -> Bool {
        let limits = [15.0, 5.0, 1.0]
        let next = limits.filter { free < $0 }.count
        if next > level {
            level = next
            return true
        }
        while level > 0 && free >= limits[level - 1] + 2 { level -= 1 }
        return false
    }
}

final class NotificationManager {
    private var diskAlerts = DiskAlerts()
    private var dockerAlerted = false
    private var lastPressure: PressureLevel?
    private var lastDiskLevel: String?

    /// Notifications need a real app bundle; a bare `swift run` binary has none.
    private var available: Bool { Bundle.main.bundleIdentifier != nil }

    func setup() {
        guard available else { return }
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    func observe(_ state: GuardianStateData) {
        // No sample yet: nothing to compare against.
        guard !state.sampledAt.isEmpty else { return }
        defer {
            lastPressure = state.pressure
            lastDiskLevel = state.disk.level
        }
        if let warning = state.docker.warning {
            if !dockerAlerted {
                post(id: "guardian-docker", title: "Guardian: Docker needs attention", body: warning)
                dockerAlerted = true
            }
        } else if state.docker.available {
            dockerAlerted = false
        }
        let disk = state.disk
        if disk.totalGb > 0 && (diskAlerts.crossed(free: disk.availableGb)
            || (disk.level == "critical" && lastDiskLevel != "critical")) {
            post(id: "guardian-disk-critical", title: "Guardian: low disk space",
                body: String(format: "%.1f GB free. Defer large builds to protect Docker and open Find space to free in Guardian.", disk.availableGb))
        }
        // Pressure transitions need a previous sample.
        guard let lastPressure else { return }

        if state.pressure == .critical && lastPressure != .critical {
            let why = state.pressureReasons.prefix(2).joined(separator: "; ")
            post(
                id: "guardian-pressure-critical",
                title: "Guardian: load is critical",
                body: why.isEmpty ? "Hold off on heavy work until it clears." : "\(why). Hold off on heavy work until it clears."
            )
        }
    }

    private func post(id: String, title: String, body: String) {
        guard available else { return }
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        UNUserNotificationCenter.current().add(
            UNNotificationRequest(identifier: id, content: content, trigger: nil)
        )
    }
}
