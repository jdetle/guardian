import AppKit
import SwiftUI

/// Colors for the dashboard. Chart series and status use separate sets, so a status color
/// never doubles as "the third series"; each has a light and a dark step.
enum DashboardPalette {
    /// The single-series color: trend lines, sparklines, ranked bars.
    static let series = Color(light: 0x2A78D6, dark: 0x3987E5)
    /// Second and third categorical colors, used where parts of a whole are told apart.
    static let seriesOrange = Color(light: 0xEB6834, dark: 0xD95926)
    static let seriesAqua = Color(light: 0x1BAF7A, dark: 0x199E70)
    /// Parts that are not "in use": cached and free memory.
    static let neutralStrong = Color.primary.opacity(0.30)
    static let neutralSoft = Color.primary.opacity(0.12)

    static let good = Color(light: 0x0CA30C, dark: 0x0CA30C)
    static let warning = Color(light: 0xFAB219, dark: 0xFAB219)
    static let critical = Color(light: 0xD03B3B, dark: 0xE66767)
    static let inactive = Color.gray

    static let card = Color(nsColor: .controlBackgroundColor)
    static let hairline = Color.primary.opacity(0.08)
    static let track = Color.primary.opacity(0.10)
}

extension Color {
    /// A color with separate light and dark values, given as 0xRRGGBB.
    init(light: UInt32, dark: UInt32) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            return NSColor(rgb: isDark ? dark : light)
        })
    }
}

private extension NSColor {
    convenience init(rgb: UInt32) {
        self.init(
            srgbRed: CGFloat((rgb >> 16) & 0xFF) / 255,
            green: CGFloat((rgb >> 8) & 0xFF) / 255,
            blue: CGFloat(rgb & 0xFF) / 255,
            alpha: 1
        )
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
