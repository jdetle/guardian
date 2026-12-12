import Charts
import SwiftUI

/// The reading a trend chart shows. One at a time: each has its own unit and its own limits.
enum TrendMetric: String, CaseIterable, Identifiable {
    case cpu
    case memory
    case swap

    var id: String { rawValue }

    var title: String {
        switch self {
        case .cpu: return "CPU"
        case .memory: return "Memory"
        case .swap: return "Swap"
        }
    }

    /// What the y axis measures.
    var axisTitle: String {
        switch self {
        case .cpu: return "CPU in use"
        case .memory: return "Memory available"
        case .swap: return "Swap in use"
        }
    }

    func value(_ point: HistoryPoint) -> Double {
        switch self {
        case .cpu: return point.cpuPercent
        case .memory: return point.memoryAvailableGb
        case .swap: return point.swapUsedPercent
        }
    }

    func text(_ value: Double) -> String {
        switch self {
        case .cpu, .swap: return DashboardFormat.percent(value)
        case .memory: return String(format: "%.2f GB", value)
        }
    }

    /// The strained and critical limits for this reading, when guardiand reports them.
    func limits(_ thresholds: Thresholds?) -> (strained: Double, critical: Double)? {
        guard let t = thresholds else { return nil }
        let pair: (Double, Double)
        switch self {
        case .cpu: pair = (t.strainedCpuPercent, t.criticalCpuPercent)
        case .memory: pair = (t.strainedMemoryGb, t.criticalMemoryGb)
        case .swap: pair = (t.strainedSwapPercent, t.criticalSwapPercent)
        }
        return pair.0 > 0 && pair.1 > 0 ? (pair.0, pair.1) : nil
    }

    /// "above 85%" for readings that rise toward trouble, "below 1.0 GB" for memory.
    func limitText(_ value: Double) -> String {
        switch self {
        case .cpu, .swap: return "above \(DashboardFormat.percent(value))"
        case .memory: return "below \(DashboardFormat.gb(value))"
        }
    }
}

/// The last hour of one reading, with guardiand's limits drawn in and the published level
/// along the top edge.
struct HistoryChart: View {
    let points: [HistoryPoint]
    let thresholds: Thresholds?
    private let metric: TrendMetric
    @State private var selection: Date?

    /// Consecutive points further apart than this are not joined: the daemon was stopped or
    /// the machine was asleep, and a line across the gap would invent data. It is longer than
    /// the daemon's save interval (about a minute), so the saved hour joins up with the
    /// samples the app reads after it starts.
    private var maxGap: TimeInterval { max(20, (thresholds?.sampleIntervalSeconds ?? 2) * 3) }

    init(points: [HistoryPoint], thresholds: Thresholds?, metric: TrendMetric = .cpu) {
        self.points = points
        self.thresholds = thresholds
        self.metric = metric
    }

    var body: some View {
        DashboardCard {
            HStack(alignment: .center) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(metric.axisTitle)
                        .font(.headline)
                    Text(subtitle)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
            }

            if points.count > 2 {
                chart
                    .frame(height: 170)
                legend
            } else {
                Text("Collecting samples…")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, minHeight: 170)
            }
        }
    }

    private var subtitle: String {
        guard let first = points.first, let last = points.last, points.count > 2 else {
            return metric.axisTitle
        }
        let span = DashboardFormat.duration(last.date.timeIntervalSince(first.date))
        return "Last \(span) · last sample \(metric.text(metric.value(last)))"
    }

    // MARK: - Chart

    private var chart: some View {
        let runs = Self.runs(points, maxGap: maxGap)
        let limits = metric.limits(thresholds)
        let top = yTop(limits: limits)
        let selected = selectedPoint

        return Chart {
            ForEach(runs) { item in
                AreaMark(
                    x: .value("Time", item.point.date),
                    y: .value(metric.axisTitle, metric.value(item.point)),
                    series: .value("Run", item.run),
                    stacking: .unstacked
                )
                .foregroundStyle(
                    .linearGradient(
                        colors: [DashboardPalette.series.opacity(0.22), DashboardPalette.series.opacity(0.02)],
                        startPoint: .top,
                        endPoint: .bottom
                    )
                )
                LineMark(
                    x: .value("Time", item.point.date),
                    y: .value(metric.axisTitle, metric.value(item.point)),
                    series: .value("Run", item.run)
                )
                .foregroundStyle(DashboardPalette.series)
                .lineStyle(StrokeStyle(lineWidth: 2, lineJoin: .round))
            }

            if let limits {
                RuleMark(y: .value("Strained limit", limits.strained))
                    .foregroundStyle(DashboardPalette.warning)
                    .lineStyle(StrokeStyle(lineWidth: 1, dash: [5, 4]))
                RuleMark(y: .value("Critical limit", limits.critical))
                    .foregroundStyle(DashboardPalette.critical)
                    .lineStyle(StrokeStyle(lineWidth: 1, dash: [5, 4]))
            }

            if let selected {
                RuleMark(x: .value("Time", selected.date))
                    .foregroundStyle(Color.primary.opacity(0.25))
                    .lineStyle(StrokeStyle(lineWidth: 1))
                    .annotation(
                        position: .top,
                        spacing: 4,
                        overflowResolution: .init(x: .fit(to: .chart), y: .fit(to: .chart))
                    ) {
                        tooltip(selected)
                    }
                PointMark(
                    x: .value("Time", selected.date),
                    y: .value(metric.axisTitle, metric.value(selected))
                )
                .symbolSize(60)
                .foregroundStyle(DashboardPalette.series)
            }
        }
        // The scale stops short of the plot's top edge, leaving that strip for the level band.
        .chartXScale(domain: Date().addingTimeInterval(-3600)...Date())
        .chartYScale(domain: 0...top, range: .plotDimension(endPadding: 10))
        .chartXAxis {
            AxisMarks(preset: .aligned, values: .automatic(desiredCount: 6)) { _ in
                AxisGridLine(stroke: StrokeStyle(lineWidth: 0.5))
                    .foregroundStyle(Color.primary.opacity(0.08))
                AxisValueLabel(format: .dateTime.hour().minute())
            }
        }
        .chartYAxis {
            AxisMarks(values: .automatic(desiredCount: 4)) { value in
                AxisGridLine(stroke: StrokeStyle(lineWidth: 0.5))
                    .foregroundStyle(Color.primary.opacity(0.08))
                AxisValueLabel {
                    if let number = value.as(Double.self) {
                        Text(axisText(number))
                    }
                }
            }
        }
        .chartLegend(.hidden)
        .chartXSelection(value: $selection)
        .chartBackground { proxy in
            levelStrip(proxy)
        }
        .focusable()
        .onKeyPress(.leftArrow) {
            selectAdjacentPoint(offset: -1)
            return .handled
        }
        .onKeyPress(.rightArrow) {
            selectAdjacentPoint(offset: 1)
            return .handled
        }
        .accessibilityLabel("\(metric.axisTitle) over time")
        .accessibilityValue(selected.map { metric.text(metric.value($0)) } ?? subtitle)
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: selectAdjacentPoint(offset: 1)
            case .decrement: selectAdjacentPoint(offset: -1)
            @unknown default: break
            }
        }
    }

    private func selectAdjacentPoint(offset: Int) {
        guard !points.isEmpty else { return }
        let current = selectedPoint.flatMap { point in points.firstIndex { $0.date == point.date } }
        let next = current.map { min(points.count - 1, max(0, $0 + offset)) } ?? points.count - 1
        selection = points[next].date
    }

    private func axisText(_ value: Double) -> String {
        switch metric {
        case .cpu, .swap: return DashboardFormat.percent(value)
        case .memory: return value == value.rounded() ? String(format: "%.0f GB", value) : String(format: "%.1f GB", value)
        }
    }

    /// Percent readings use the whole scale. Memory is scaled to what was seen, with room
    /// for both limits, so a machine that sits at 1–2 GB free is not drawn as a flat line.
    private func yTop(limits: (strained: Double, critical: Double)?) -> Double {
        switch metric {
        case .cpu, .swap:
            return 100
        case .memory:
            let seen = points.map(\.memoryAvailableGb).max() ?? 1
            let needed = max(seen, (limits?.strained ?? 0) * 1.5, 0.5) * 1.15
            // Round up to a half so the axis ends on a tidy number.
            return (needed * 2).rounded(.up) / 2
        }
    }

    private var selectedPoint: HistoryPoint? {
        guard let selection else { return nil }
        return points.min {
            abs($0.date.timeIntervalSince(selection)) < abs($1.date.timeIntervalSince(selection))
        }
    }

    private func tooltip(_ point: HistoryPoint) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(metric.text(metric.value(point)))
                .font(.caption.weight(.semibold).monospacedDigit())
            HStack(spacing: 4) {
                Text(point.date.formatted(date: .omitted, time: .standard))
                Image(systemName: point.pressure.symbol)
                    .foregroundStyle(point.pressure.color)
                Text(point.pressure.title)
            }
            .font(.caption2)
            .foregroundStyle(.secondary)
        }
        .padding(.horizontal, 7)
        .padding(.vertical, 4)
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(Color(nsColor: .windowBackgroundColor))
                .shadow(color: .black.opacity(0.2), radius: 3, y: 1)
        )
    }

    // MARK: - Level strip

    /// The published level over time, as a thin band along the top edge of the plot.
    private func levelStrip(_ proxy: ChartProxy) -> some View {
        GeometryReader { geo in
            if let anchor = proxy.plotFrame {
                let plot = geo[anchor]
                ForEach(Self.levelSpans(points, maxGap: maxGap)) { span in
                    if let start = proxy.position(forX: span.start),
                       let end = proxy.position(forX: span.end) {
                        Rectangle()
                            .fill(span.level.color)
                            .frame(width: max(end - start, 1), height: 4)
                            .position(x: plot.minX + (start + end) / 2, y: plot.minY + 2)
                    }
                }
            }
        }
        .accessibilityHidden(true)
    }

    private var legend: some View {
        HStack(spacing: 14) {
            HStack(spacing: 5) {
                Text("Level")
                ForEach([PressureLevel.clear, .strained, .critical], id: \.self) { level in
                    HStack(spacing: 3) {
                        RoundedRectangle(cornerRadius: 1)
                            .fill(level.color)
                            .frame(width: 10, height: 4)
                        Text(level.rawValue)
                    }
                }
            }
            if let limits = metric.limits(thresholds) {
                limitKey(color: DashboardPalette.warning, text: "strained \(metric.limitText(limits.strained))")
                limitKey(color: DashboardPalette.critical, text: "critical \(metric.limitText(limits.critical))")
            }
            Spacer(minLength: 0)
        }
        .font(.caption)
        .foregroundStyle(.secondary)
        .lineLimit(1)
    }

    private func limitKey(color: Color, text: String) -> some View {
        HStack(spacing: 4) {
            Line()
                .stroke(color, style: StrokeStyle(lineWidth: 1.5, dash: [4, 3]))
                .frame(width: 16, height: 2)
            Text(text)
        }
    }

    private struct Line: Shape {
        func path(in rect: CGRect) -> Path {
            var path = Path()
            path.move(to: CGPoint(x: rect.minX, y: rect.midY))
            path.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
            return path
        }
    }

    // MARK: - Shaping the data

    struct RunPoint: Identifiable {
        var id: Date { point.date }
        /// Points with the same number are joined by one line.
        let run: Int
        let point: HistoryPoint
    }

    static func runs(_ points: [HistoryPoint], maxGap: TimeInterval) -> [RunPoint] {
        var run = 0
        var previous: Date?
        return points.map { point in
            if let previous, point.date.timeIntervalSince(previous) > maxGap { run += 1 }
            previous = point.date
            return RunPoint(run: run, point: point)
        }
    }

    struct LevelSpan: Identifiable {
        var id: Date { start }
        let start: Date
        let end: Date
        let level: PressureLevel
    }

    /// Stretches of time at one level. A span ends where the next point begins, unless that
    /// point is across a gap.
    static func levelSpans(_ points: [HistoryPoint], maxGap: TimeInterval) -> [LevelSpan] {
        var spans: [LevelSpan] = []
        var start: Date?
        for (index, point) in points.enumerated() {
            if start == nil { start = point.date }
            let next = index + 1 < points.count ? points[index + 1] : nil
            let joined = next.map { $0.date.timeIntervalSince(point.date) <= maxGap } ?? false
            if let next, joined, next.pressure == point.pressure { continue }
            let end = joined ? next!.date : point.date
            if let begun = start { spans.append(LevelSpan(start: begun, end: end, level: point.pressure)) }
            start = nil
        }
        return spans
    }
}

/// Hours at each level for the last seven days, from guardiand's per-day accounting.
struct WeekChart: View {
    let days: [DayEntry]

    private struct Slice: Identifiable {
        var id: String { "\(day.timeIntervalSince1970)-\(level)" }
        let day: Date
        let level: String
        let hours: Double
    }

    /// Stacking order, bottom to top. The names are also the legend.
    private static let levels = ["Clear", "Strained", "Critical"]

    private var slices: [Slice] {
        days.flatMap { entry in
            [
                Slice(day: entry.date, level: "Clear", hours: entry.stats.clearSecs / 3600),
                Slice(day: entry.date, level: "Strained", hours: entry.stats.strainedSecs / 3600),
                Slice(day: entry.date, level: "Critical", hours: entry.stats.criticalSecs / 3600),
            ]
        }
    }

    /// Always a full week ending today, so one day of data is one bar, not a wall.
    private var week: ClosedRange<Date> {
        let calendar = Calendar.current
        let today = calendar.startOfDay(for: Date())
        let start = calendar.date(byAdding: .day, value: -6, to: today) ?? today
        let end = calendar.date(byAdding: .day, value: 1, to: today) ?? today
        return start...end
    }

    /// The y axis ends on a multiple of four hours at or above the busiest day.
    private var topHours: Double {
        let busiest = days.map { $0.stats.totalSecs / 3600 }.max() ?? 0
        return max((busiest / 4).rounded(.up) * 4, 4)
    }

    var body: some View {
        let top = topHours
        return Chart(slices) { slice in
            BarMark(
                x: .value("Day", slice.day, unit: .day),
                y: .value("Hours", slice.hours),
                width: .ratio(0.55)
            )
            .foregroundStyle(by: .value("Level", slice.level))
            .cornerRadius(2)
        }
        .chartForegroundStyleScale(
            domain: Self.levels,
            range: [DashboardPalette.good, DashboardPalette.warning, DashboardPalette.critical]
        )
        .chartXScale(domain: week)
        .chartYScale(domain: 0...top)
        .chartXAxis {
            AxisMarks(values: .stride(by: .day)) { _ in
                AxisValueLabel(format: .dateTime.weekday(.abbreviated), centered: true)
            }
        }
        .chartYAxis {
            AxisMarks(values: [0, top / 2, top]) { value in
                AxisGridLine(stroke: StrokeStyle(lineWidth: 0.5))
                    .foregroundStyle(Color.primary.opacity(0.08))
                AxisValueLabel {
                    if let hours = value.as(Double.self) {
                        Text("\(Int(hours)) h")
                    }
                }
            }
        }
        .chartLegend(position: .bottom, alignment: .leading, spacing: 8)
        .accessibilityLabel("Hours at each pressure level, last seven days")
    }
}
