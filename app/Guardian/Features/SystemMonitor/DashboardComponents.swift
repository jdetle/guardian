import SwiftUI

/// A dashboard section separated from its neighbors by a single rule.
struct DashboardCard<Content: View>: View {
    var title: String?
    var trailing: String?
    let content: Content

    init(_ title: String? = nil, trailing: String? = nil, @ViewBuilder content: () -> Content) {
        self.title = title
        self.trailing = trailing
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            if let title {
                HStack(alignment: .firstTextBaseline) {
                    Text(title)
                        .font(.headline)
                    Spacer()
                    if let trailing {
                        Text(trailing)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }
            content
        }
        .padding(.vertical, 9)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .overlay(alignment: .top) {
            Rectangle().fill(DashboardPalette.hairline).frame(height: 1)
        }
    }
}

/// A status word with its icon; the color never carries the meaning alone.
struct StatusLabel: View {
    let status: ReadingStatus
    let text: String

    var body: some View {
        HStack(spacing: 3) {
            Image(systemName: status.symbol)
                .foregroundStyle(status.color)
            Text(text)
                .foregroundStyle(.secondary)
        }
        .font(.caption)
        .accessibilityElement(children: .combine)
    }
}

/// One headline reading: value, what it is measured against, where it sits relative to
/// its limits, and how it has moved lately.
struct VitalTile: View {
    var compact = false
    let title: String
    let value: String
    let status: ReadingStatus
    let statusText: String
    let details: [String]
    /// 0...1: how full the meter is.
    let fraction: Double
    /// 0...1 positions of the limits on the meter.
    var limits: [Double] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
                Text(title)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 4)
                if status != .unknown {
                    if compact {
                        Image(systemName: status.symbol).foregroundStyle(status.color)
                    } else {
                        StatusLabel(status: status, text: statusText)
                    }
                }
            }
            Text(value)
                .font(.system(size: compact ? 20 : 24, weight: .semibold).monospacedDigit())
                .lineLimit(1)
                .minimumScaleFactor(0.7)

            VStack(alignment: .leading, spacing: 1) {
                ForEach(compact ? [statusText] : details, id: \.self) { line in
                    Text(line)
                        .lineLimit(1)
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)

            // Tiles in a row share a height; the meter stays on the bottom edge.
            Spacer(minLength: 0)
            Meter(fraction: fraction, color: status.color, limits: limits)
        }
        .padding(.horizontal, compact ? 8 : 12)
        .padding(.vertical, 9)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(DashboardPalette.card)
        .overlay { Rectangle().strokeBorder(DashboardPalette.hairline) }
        .accessibilityElement(children: .combine)
        .help(details.joined(separator: " · "))
        .accessibilityLabel("\(title): \(value), \(statusText). \(details.joined(separator: ". "))")
    }
}

/// A thin bar with tick marks where the limits are.
struct Meter: View {
    let fraction: Double
    let color: Color
    var limits: [Double] = []

    var body: some View {
        GeometryReader { geo in
            let width = geo.size.width
            ZStack(alignment: .leading) {
                Rectangle()
                    .fill(DashboardPalette.track)
                Rectangle()
                    .fill(color)
                    .frame(width: width * min(max(fraction, 0), 1))
                ForEach(limits.filter { $0 > 0.02 && $0 < 0.98 }, id: \.self) { limit in
                    Rectangle()
                        .fill(Color.primary.opacity(0.55))
                        .frame(width: 1.5, height: 10)
                        .offset(x: width * limit - 0.75)
                }
            }
            .frame(height: geo.size.height)
        }
        .frame(height: 6)
        .padding(.vertical, 2)
    }
}

/// One part of a whole, for `SegmentedBar`.
struct BarSegment: Identifiable {
    var id: String { name }
    let name: String
    let value: Double
    let color: Color
    /// The value as text, e.g. "2.0 GB".
    let label: String
}

/// A whole divided into parts, with every part named and valued beside it.
struct SegmentedBar: View {
    let segments: [BarSegment]

    private var total: Double { segments.reduce(0) { $0 + max($1.value, 0) } }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            GeometryReader { geo in
                let visible = segments.filter { $0.value > 0 }
                let gaps = CGFloat(max(visible.count - 1, 0)) * 2
                let usable = max(geo.size.width - gaps, 0)
                HStack(spacing: 2) {
                    ForEach(visible) { segment in
                        Rectangle()
                            .fill(segment.color)
                            .frame(width: max(2, usable * segment.value / max(total, 0.0001)))
                            .help("\(segment.name): \(segment.label)")
                    }
                }
                .frame(width: geo.size.width, alignment: .leading)
            }
            .frame(height: 14)

            VStack(spacing: 5) {
                ForEach(segments) { segment in
                    HStack(spacing: 8) {
                        Rectangle()
                            .fill(segment.color)
                            .frame(width: 10, height: 10)
                        Text(segment.name)
                        Spacer()
                        Text(segment.label)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                    .font(.callout)
                }
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// A named row with a bar scaled against the largest row, for ranked lists.
struct RankedRow: View {
    let name: String
    let detail: String?
    let value: String
    let fraction: Double

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(name)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if let detail {
                    Text(detail)
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                        .layoutPriority(-1)
                }
                Spacer(minLength: 6)
                Text(value)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
            .font(.callout)
            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Rectangle().fill(DashboardPalette.track)
                    Rectangle()
                        .fill(DashboardPalette.series)
                        .frame(width: geo.size.width * min(max(fraction, 0), 1))
                }
            }
            .frame(height: 4)
        }
        .accessibilityElement(children: .combine)
    }
}

/// A label and its value on one line, for the small facts at the end of a card.
struct FactRow: View {
    let label: String
    let value: String

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(label)
                .foregroundStyle(.secondary)
            Spacer(minLength: 8)
            Text(value)
                .monospacedDigit()
                .multilineTextAlignment(.trailing)
        }
        .font(.callout)
    }
}
