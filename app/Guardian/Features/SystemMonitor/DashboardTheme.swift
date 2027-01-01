import AppKit
import SwiftUI

/// Adaptive surfaces, with separate colors for selection and severity.
enum DashboardPalette {
    static let canvas = Color(day: 0xFAFBFD, night: 0x14181F)
    static let sidebar = Color(day: 0xEEF2F7, night: 0x10141A)
    static let card = Color(day: 0xFFFFFF, night: 0x1B212B)
    static let hairline = Color(day: 0xD7DFE9, night: 0x343F50)
    static let selection = Color(day: 0xE6EFFE, night: 0x20344F)
    static let track = Color(day: 0xE5EAF0, night: 0x303B49)
    static let series = Color(day: 0x205DB5, night: 0x82B8FF)
    static let good = Color(day: 0x13765E, night: 0x63D4AA)
    static let warning = Color(day: 0xA45B08, night: 0xF7BB61)
    static let critical = Color(day: 0xBB394A, night: 0xFF8492)
    static let inactive = Color.secondary

    static let wired = Color.primary.opacity(0.64)
    static let compressed = Color.primary.opacity(0.45)
    static let neutralStrong = Color.primary.opacity(0.30)
    static let neutralSoft = Color.primary.opacity(0.16)
}

private extension Color {
    init(day: Int, night: Int) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            let rgb = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? night : day
            return NSColor(srgbRed: CGFloat(rgb >> 16) / 255,
                           green: CGFloat((rgb >> 8) & 255) / 255,
                           blue: CGFloat(rgb & 255) / 255, alpha: 1)
        })
    }
}

/// How one reading sits against its limits. The words differ from the overall pressure
/// level on purpose: one reading past its limit does not by itself make the machine critical.
enum ReadingStatus: Int, Comparable {
    case unknown = -1
    case normal = 0
    case high = 1
    case veryHigh = 2

    static func < (lhs: ReadingStatus, rhs: ReadingStatus) -> Bool { lhs.rawValue < rhs.rawValue }

    var color: Color {
        switch self {
        case .unknown: return DashboardPalette.series
        case .normal: return DashboardPalette.good
        case .high: return DashboardPalette.warning
        case .veryHigh: return DashboardPalette.critical
        }
    }

    var symbol: String {
        switch self {
        case .unknown: return "minus.circle"
        case .normal: return "checkmark.circle.fill"
        case .high: return "exclamationmark.triangle.fill"
        case .veryHigh: return "exclamationmark.octagon.fill"
        }
    }

    /// Rising readings (CPU, swap, disk used): at or past a limit counts.
    static func rising(_ value: Double, high: Double?, veryHigh: Double?) -> ReadingStatus {
        guard let high, let veryHigh, high > 0, veryHigh > 0 else { return .unknown }
        if value >= veryHigh { return .veryHigh }
        if value >= high { return .high }
        return .normal
    }

    /// Falling readings (memory available): at or under a limit counts.
    static func falling(_ value: Double, low: Double?, veryLow: Double?) -> ReadingStatus {
        guard let low, let veryLow, low > 0, veryLow > 0 else { return .unknown }
        if value <= veryLow { return .veryHigh }
        if value <= low { return .high }
        return .normal
    }
}

extension PressureLevel {
    var color: Color {
        switch self {
        case .clear: return DashboardPalette.good
        case .strained: return DashboardPalette.warning
        case .critical: return DashboardPalette.critical
        }
    }

    var symbol: String {
        switch self {
        case .clear: return "checkmark.shield.fill"
        case .strained: return "exclamationmark.shield.fill"
        case .critical: return "xmark.shield.fill"
        }
    }

    var title: String { rawValue.capitalized }
}

/// Sizes as people read them: "1.4 GB", "820 MB".
enum DashboardFormat {
    static func gb(_ value: Double) -> String {
        value >= 100 ? String(format: "%.0f GB", value) : String(format: "%.1f GB", value)
    }

    static func megabytes(_ mb: Int) -> String {
        mb >= 1024 ? String(format: "%.1f GB", Double(mb) / 1024) : "\(mb) MB"
    }

    static func percent(_ value: Double) -> String {
        String(format: "%.0f%%", value)
    }

    /// "2 h 5 min", "14 min", "under a minute".
    static func duration(_ seconds: Double) -> String {
        let minutes = Int((seconds / 60).rounded())
        if minutes < 1 { return "under a minute" }
        if minutes < 60 { return "\(minutes) min" }
        let rest = minutes % 60
        return rest == 0 ? "\(minutes / 60) h" : "\(minutes / 60) h \(rest) min"
    }
}

extension View {
    func guardianField() -> some View {
        self
            .textFieldStyle(.plain)
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .background(DashboardPalette.card)
            .overlay { Rectangle().strokeBorder(DashboardPalette.hairline).allowsHitTesting(false) }
    }
}

/// Bordered actions share the same square geometry as text fields and selection rows.
struct GuardianControlStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.callout)
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(configuration.isPressed ? DashboardPalette.selection : DashboardPalette.card)
            .overlay { Rectangle().strokeBorder(DashboardPalette.hairline).allowsHitTesting(false) }
            .contentShape(Rectangle())
            .opacity(isEnabled ? 1 : 0.5)
    }
}
