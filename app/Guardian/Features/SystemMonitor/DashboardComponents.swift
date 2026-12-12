import SwiftUI

/// The surface every dashboard section sits on.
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
        VStack(alignment: .leading, spacing: 12) {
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
        .padding(16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(DashboardPalette.card)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(DashboardPalette.hairline)
        )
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
    let title: String
    let value: String
    let status: ReadingStatus
    let statusText: String
    let details: [String]
    /// 0...1: how full the meter is.
    let fraction: Double
    /// 0...1 positions of the limits on the meter.
    var limits: [Double] = []
    /// 0...1 values, oldest first. Empty hides the sparkline.
    var trend: [Double] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Text(title)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 4)
                if status != .unknown {
                    StatusLabel(status: status, text: statusText)
                }
            }
            Text(value)
                .font(.system(size: 26, weight: .semibold))
                .lineLimit(1)
                .minimumScaleFactor(0.7)

            VStack(alignment: .leading, spacing: 1) {
                ForEach(details, id: \.self) { line in
                    Text(line)
                        .lineLimit(1)
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)

            if trend.count > 2 {
                Sparkline(values: trend)
                    .frame(height: 26)
            }
            // Tiles in a row share a height; the meter stays on the bottom edge.
            Spacer(minLength: 0)
            Meter(fraction: fraction, color: status.color, limits: limits)
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(DashboardPalette.card)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(DashboardPalette.hairline)
        )
        .accessibilityElement(children: .combine)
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
                Capsule()
                    .fill(DashboardPalette.track)
                Capsule()
                    .fill(color)
                    .frame(width: max(4, width * min(max(fraction, 0), 1)))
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

/// A small trend line on a fixed 0...1 scale, so tiles can be compared at a glance.
struct Sparkline: View {
    let values: [Double]

    var body: some View {
        GeometryReader { geo in
            let points = Self.points(values, in: geo.size)
            if points.count > 1 {
                ZStack {
                    Path { path in
                        path.move(to: CGPoint(x: points[0].x, y: geo.size.height))
                        points.forEach { path.addLine(to: $0) }
                        path.addLine(to: CGPoint(x: points[points.count - 1].x, y: geo.size.height))
                        path.closeSubpath()
                    }
                    .fill(DashboardPalette.series.opacity(0.12))
                    Path { path in
                        path.move(to: points[0])
                        points.dropFirst().forEach { path.addLine(to: $0) }
                    }
                    .stroke(DashboardPalette.series, style: StrokeStyle(lineWidth: 1.5, lineJoin: .round))
                }
            }
        }
        .accessibilityHidden(true)
    }

    private static func points(_ values: [Double], in size: CGSize) -> [CGPoint] {
        guard values.count > 1, size.width > 0 else { return [] }
        let step = size.width / CGFloat(values.count - 1)
        // Leave a pixel at each edge so the stroke is not clipped.
        let height = max(size.height - 2, 1)
        return values.enumerated().map { index, value in
            CGPoint(x: CGFloat(index) * step, y: 1 + height * (1 - min(max(value, 0), 1)))
        }
    }

    /// At most `count` values, evenly spaced, always keeping the newest.
    static func thin(_ values: [Double], to count: Int = 60) -> [Double] {
        guard values.count > count, count > 1 else { return values }
        let stride = Double(values.count - 1) / Double(count - 1)
        return (0..<count).map { values[Int((Double($0) * stride).rounded())] }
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
                .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
            }
            .frame(height: 14)

            VStack(spacing: 5) {
                ForEach(segments) { segment in
                    HStack(spacing: 8) {
                        RoundedRectangle(cornerRadius: 2)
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
                    Capsule().fill(DashboardPalette.track)
                    Capsule()
                        .fill(DashboardPalette.series)
                        .frame(width: max(3, geo.size.width * min(max(fraction, 0), 1)))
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
