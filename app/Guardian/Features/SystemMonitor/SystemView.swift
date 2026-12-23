import SwiftUI

/// The System tab: what the level is and why, the four readings it is judged by, how they
/// have moved over the last hour, and what is using the memory.
struct SystemView: View {
    var body: some View {
        ScrollView {
            SystemDashboard()
                .padding(20)
        }
    }
}

/// The tab's content without its scroll view, so it can also be drawn to an image.
struct SystemDashboard: View {
    @EnvironmentObject private var client: GuardianClient
    @State private var selectedMetric: TrendMetric?
    @State private var showAllApps = false
    @State private var showSystemDetails = false
    var metric: TrendMetric = .cpu

    private var activeMetric: TrendMetric {
        if let selectedMetric { return selectedMetric }
        let reasons = whyText.lowercased()
        if reasons.contains("swap") { return .swap }
        if reasons.contains("memory") { return .memory }
        return metric
    }

    private var state: GuardianStateData { client.state }
    private var hasSample: Bool { !state.sampledAt.isEmpty }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            statusHeader
            notices
            vitals
            if let budget = state.resourceBudget {
                BudgetPanel(budget: budget)
            }
            HistoryChart(points: client.timeline, thresholds: state.thresholds, metric: activeMetric)
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 16) {
                    topAppsCard.frame(minWidth: 260)
                    controls.frame(minWidth: 230)
                }
                VStack(spacing: 16) {
                    topAppsCard
                    controls
                }
            }
            DisclosureGroup("Memory breakdown") { memoryCard }
            DisclosureGroup("Today and the past week") { weekCard }
            DisclosureGroup("System and storage details", isExpanded: $showSystemDetails) { systemCard }
        }
    }

    private var controls: some View {
        DashboardCard {
            Text("Prompt controls").font(.headline)
            if client.isStale || !hasSample {
                Text("Inactive").foregroundStyle(.secondary)
            } else if client.snoozeUntil != nil {
                Button("Resume now") { client.runPromptControl(["clear-snooze"]) }
            } else if client.blockingOn {
                Text("Pausing enabled").foregroundStyle(.secondary)
                HStack {
                    Button("Snooze 15 min") { client.runPromptControl(["snooze", "15"]) }
                    Button(client.allowOncePending ? "Allow once armed" : "Allow once") {
                        client.runPromptControl(["once"])
                    }
                    .disabled(client.allowOncePending)
                }
            } else {
                Text("Warnings only · Prompts continue").foregroundStyle(.secondary)
            }
        }
    }

    // MARK: - Status

    private var statusHeader: some View {
        let live = hasSample && !client.isStale
        let color = live ? state.pressure.color : DashboardPalette.inactive
        return HStack(alignment: .top, spacing: 14) {
            Image(systemName: live ? state.pressure.symbol : "shield.slash")
                .font(.system(size: 17, weight: .medium))
                .foregroundStyle(color)
                .accessibilityHidden(true)
                .padding(.top, 4)
            VStack(alignment: .leading, spacing: 3) {
                Text(live ? state.pressure.title : hasSample ? "Guardian is offline" : "Waiting for the first sample")
                    .font(.title.weight(.semibold))
                Text(live ? whyText : hasSample ? "Showing last known readings. Prompt gates are inactive." : "Start guardiand to see live readings.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if live, let expiry = client.snoozeUntil {
                    Label(
                        "Gates snoozed until \(expiry.formatted(date: .omitted, time: .shortened))",
                        systemImage: "moon.zzz"
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.top, 2)
                }
            }
            Spacer(minLength: 12)
            VStack(alignment: .trailing, spacing: 3) {
                if let sampled = state.sampledDate {
                    Text("Sampled \(sampled.formatted(date: .omitted, time: .standard))")
                }
                if let today = client.today, today.totalSecs > 0 {
                    Text(todayText(today))
                }
            }
            .font(.caption.monospacedDigit())
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.trailing)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .leading) {
            Rectangle().fill(color).frame(width: 2)
        }
        .overlay(alignment: .bottom) {
            Rectangle().fill(DashboardPalette.hairline).frame(height: 1)
        }
        .accessibilityElement(children: .combine)
    }

    private var whyText: String {
        let reasons = state.pressureReasons
        if reasons.isEmpty {
            return state.pressure == .clear ? "Nothing is under pressure." : "No cause reported."
        }
        return reasons.prefix(3).joined(separator: " · ")
    }

    /// The largest share of today, e.g. "Today: 92% strained, 4 changes".
    private func todayText(_ today: DayStats) -> String {
        let shares = [
            ("clear", today.clearSecs),
            ("strained", today.strainedSecs),
            ("critical", today.criticalSecs),
        ]
        let parts = shares
            .filter { today.percent($0.1) > 0 }
            .map { "\(today.percent($0.1))% \($0.0)" }
        let changes = today.transitions == 1 ? "1 change" : "\(today.transitions) changes"
        return "Today: " + (parts.isEmpty ? "no samples" : parts.joined(separator: ", ")) + "\n\(changes) of level"
    }

    @ViewBuilder
    private var notices: some View {
        if client.isStale {
            VStack(alignment: .leading, spacing: 6) {
                Label("guardiand is not reporting, so these numbers are old and the prompt gates are off.",
                      systemImage: "info.circle")
                DaemonRestartSteps()
            }
            .font(.callout)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(DashboardPalette.card)
            .overlay { Rectangle().strokeBorder(DashboardPalette.hairline) }
        } else {
            if let problem = state.configProblems.first {
                notice("Config problem: \(problem)", command: "~/.guardian/guardian config check")
            }
            if hasSample && state.thresholds == nil {
                notice(
                    "This guardiand is older than 0.12: limits, the memory breakdown, top apps and the saved hour of history are missing.",
                    command: "bash scripts/install.sh"
                )
            }
        }
    }

    private func notice(_ text: String, command: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "info.circle")
                .foregroundStyle(.secondary)
            Text(text)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Text(command)
                .font(.caption.monospaced())
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
        }
        .font(.callout)
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(DashboardPalette.card)
        .overlay { Rectangle().strokeBorder(DashboardPalette.hairline) }
    }

    // MARK: - Readings

    private var vitals: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) {
                metricButton(.cpu, tile: cpuTile)
                metricButton(.memory, tile: memoryTile)
                metricButton(.swap, tile: swapTile)
                diskButton
            }
            .frame(minWidth: 640)
            VStack(spacing: 8) {
                HStack(spacing: 8) {
                    metricButton(.cpu, tile: cpuTile)
                    metricButton(.memory, tile: memoryTile)
                }
                HStack(spacing: 8) {
                    metricButton(.swap, tile: swapTile)
                    diskButton
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .opacity(client.isStale ? 0.66 : 1)
    }

    private func metricButton(_ reading: TrendMetric, tile: some View) -> some View {
        Button {
            selectedMetric = reading
        } label: {
            tile
                .background(activeMetric == reading ? DashboardPalette.selection : .clear)
                .overlay(alignment: .top) {
                    if activeMetric == reading {
                        Rectangle().fill(DashboardPalette.series).frame(height: 2)
                    }
                }
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(activeMetric == reading ? .isSelected : [])
        .accessibilityHint("Shows the \(reading.title) chart")
    }

    private static func word(_ status: ReadingStatus, high: String = "High", veryHigh: String = "Very high") -> String {
        switch status {
        case .unknown: return ""
        case .normal: return "Normal"
        case .high: return high
        case .veryHigh: return veryHigh
        }
    }

    private var cpuTile: some View {
        let t = state.thresholds
        let status = ReadingStatus.rising(state.cpuPercent, high: t?.strainedCpuPercent, veryHigh: t?.criticalCpuPercent)
        var details: [String] = []
        if let load = state.loadAverage?.first {
            let cores = state.cpuCores > 0 ? " on \(state.cpuCores) cores" : ""
            details.append(String(format: "Load %.2f", load) + cores)
        }
        details.append("Thermal: \(state.thermalState)")
        return VitalTile(
            title: "CPU",
            value: DashboardFormat.percent(state.cpuPercent),
            status: status,
            statusText: Self.word(status),
            details: details,
            fraction: state.cpuPercent / 100,
            limits: [t?.strainedCpuPercent, t?.criticalCpuPercent].compactMap { $0.map { $0 / 100 } }
        )
    }

    private var memoryTile: some View {
        let t = state.thresholds
        let total = max(state.memoryTotalGb, 0.1)
        let ownStatus = ReadingStatus.falling(state.memoryAvailableGb, low: t?.strainedMemoryGb, veryLow: t?.criticalMemoryGb)
        // macOS's own verdict counts as much as the headroom number.
        let kernelStatus: ReadingStatus
        switch state.memoryPressureLevel {
        case "normal": kernelStatus = .normal
        case "warn": kernelStatus = .high
        case "critical": kernelStatus = .veryHigh
        default: kernelStatus = .unknown
        }
        let status = max(ownStatus, kernelStatus)
        return VitalTile(
            title: "Memory",
            value: DashboardFormat.gb(state.memoryAvailableGb),
            status: status,
            statusText: Self.word(status, high: "Tight", veryHigh: "Very tight"),
            details: [
                "available of \(DashboardFormat.gb(state.memoryTotalGb))",
                "macOS pressure: \(state.memoryPressureLevel)",
            ],
            fraction: 1 - state.memoryAvailableGb / total,
            limits: [t?.strainedMemoryGb, t?.criticalMemoryGb].compactMap { $0.map { 1 - $0 / total } }
        )
    }

    private var swapTile: some View {
        let t = state.thresholds
        let status = ReadingStatus.rising(state.swapUsedPercent, high: t?.strainedSwapPercent, veryHigh: t?.criticalSwapPercent)
        var details: [String] = []
        if let swap = state.swap, swap.totalGb > 0 {
            details.append(String(format: "%.1f of %.1f GB used", swap.usedGb, swap.totalGb))
            details.append(
                swap.inMbPerSec + swap.outMbPerSec < 0.05
                    ? "Idle: nothing moving"
                    : String(format: "In %.1f, out %.1f MB/s", swap.inMbPerSec, swap.outMbPerSec)
            )
        } else {
            details.append("of swap space used")
        }
        return VitalTile(
            title: "Swap",
            value: DashboardFormat.percent(state.swapUsedPercent),
            status: status,
            statusText: Self.word(status),
            details: details,
            fraction: state.swapUsedPercent / 100,
            limits: [t?.strainedSwapPercent, t?.criticalSwapPercent].compactMap { $0.map { $0 / 100 } }
        )
    }

    private var diskButton: some View {
        Button {
            showSystemDetails.toggle()
        } label: {
            diskTile
        }
        .buttonStyle(.plain)
        .accessibilityHint("Toggles storage details")
    }

    private var diskTile: some View {
        let t = state.thresholds
        let disk = state.disk
        let status: ReadingStatus
        switch disk.level {
        case "critical": status = .veryHigh
        case "warn": status = .high
        default: status = disk.usedPercent > 0 ? .normal : .unknown
        }
        var details = [disk.totalGb > 0 ? "free of \(DashboardFormat.gb(disk.totalGb))" : "free"]
        details.append("\(DashboardFormat.percent(disk.usedPercent)) used")
        if let t, t.diskWarnUsedPercent > 0 {
            details.append("Limits: \(DashboardFormat.percent(t.diskWarnUsedPercent)) and \(DashboardFormat.percent(t.diskCriticalUsedPercent))")
        }
        return VitalTile(
            title: "Disk",
            value: DashboardFormat.gb(disk.availableGb),
            status: status,
            statusText: Self.word(status, high: "Low", veryHigh: "Nearly full"),
            details: details,
            fraction: disk.usedPercent / 100,
            limits: [t?.diskWarnUsedPercent, t?.diskCriticalUsedPercent].compactMap { $0.map { $0 / 100 } }
        )
    }

    // MARK: - Memory

    private var memoryCard: some View {
        DashboardCard("Where memory goes", trailing: DashboardFormat.gb(state.memoryTotalGb) + " installed") {
            if let b = state.memoryBreakdown, b.totalGb > 0 {
                SegmentedBar(segments: [
                    BarSegment(name: "Apps", value: b.appGb, color: DashboardPalette.series, label: DashboardFormat.gb(b.appGb)),
                    BarSegment(name: "Wired (system)", value: b.wiredGb, color: DashboardPalette.wired, label: DashboardFormat.gb(b.wiredGb)),
                    BarSegment(name: "Compressed", value: b.compressedGb, color: DashboardPalette.compressed, label: DashboardFormat.gb(b.compressedGb)),
                    BarSegment(name: "Cached files", value: b.cachedGb, color: DashboardPalette.neutralStrong, label: DashboardFormat.gb(b.cachedGb)),
                    BarSegment(name: "Free", value: b.freeGb, color: DashboardPalette.neutralSoft, label: DashboardFormat.gb(b.freeGb)),
                ])
            } else {
                let used = max(state.memoryTotalGb - state.memoryAvailableGb, 0)
                SegmentedBar(segments: [
                    BarSegment(name: "In use", value: used, color: DashboardPalette.series, label: DashboardFormat.gb(used)),
                    BarSegment(name: "Available", value: state.memoryAvailableGb, color: DashboardPalette.neutralSoft, label: DashboardFormat.gb(state.memoryAvailableGb)),
                ])
            }
            if state.agents.totalMb > 0 {
                Divider()
                Text(agentsText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var agentsText: String {
        let a = state.agents
        let parts = [("Claude", a.claudeMb), ("Codex", a.codexMb), ("Cursor", a.cursorMb)]
            .filter { $0.1 > 0 }
            .map { "\($0.0) \(DashboardFormat.megabytes($0.1))" }
        return "Coding agents hold \(DashboardFormat.megabytes(a.totalMb)) of it: " + parts.joined(separator: ", ") + "."
    }

    private var topAppsCard: some View {
        DashboardCard("Top apps by memory") {
            let apps = showAllApps ? state.topApps : Array(state.topApps.prefix(4))
            if apps.isEmpty {
                Text("Listed by guardiand 0.12 and newer.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                let largest = Double(apps.map(\.memoryMb).max() ?? 1)
                VStack(spacing: 9) {
                    ForEach(apps) { app in
                        RankedRow(
                            name: app.name,
                            detail: appDetail(app),
                            value: DashboardFormat.megabytes(app.memoryMb),
                            fraction: Double(app.memoryMb) / max(largest, 1)
                        )
                    }
                }
                if state.topApps.count > 4 {
                    Button(showAllApps ? "Show fewer apps" : "Show all apps") { showAllApps.toggle() }
                        .buttonStyle(.link)
                }
                Text("Resident memory, added up over each app's processes.")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
            }
        }
    }

    private func appDetail(_ app: TopApp) -> String? {
        var parts: [String] = []
        if app.processes > 1 { parts.append("\(app.processes) processes") }
        if app.cpuPercent >= 1 { parts.append("\(DashboardFormat.percent(app.cpuPercent)) CPU") }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    // MARK: - Week and system

    private var weekCard: some View {
        DashboardCard("Last 7 days", trailing: "hours at each level") {
            if client.recentDays.isEmpty {
                Text("No days recorded yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                WeekChart(days: client.recentDays)
                    .frame(height: 150)
            }
        }
    }

    private var systemCard: some View {
        DashboardCard("System") {
            VStack(spacing: 8) {
                if let load = state.loadAverage {
                    FactRow(
                        label: "Load, 1 · 5 · 15 min",
                        value: load.map { String(format: "%.2f", $0) }.joined(separator: " · ")
                    )
                }
                FactRow(
                    label: "Processes",
                    value: state.maxProcPerUid > 0
                        ? "\(state.processCount) of \(state.maxProcPerUid) allowed"
                        : "\(state.processCount)"
                )
                FactRow(label: "Thermal", value: state.thermalState.capitalized)
                FactRow(label: "Docker", value: dockerText)
                if let sampled = state.sampledDate {
                    FactRow(label: "Last sample", value: sampled.formatted(date: .abbreviated, time: .standard))
                }
            }
        }
    }

    private var dockerText: String {
        let d = state.docker
        guard d.runningContainers > 0 else { return "Nothing running" }
        let containers = d.runningContainers == 1 ? "1 container" : "\(d.runningContainers) containers"
        return "\(containers) · \(DashboardFormat.percent(d.totalCpuPercent)) CPU · \(DashboardFormat.megabytes(d.totalMemoryMb))"
    }
}

private struct BudgetPanel: View {
    @EnvironmentObject private var client: GuardianClient
    let budget: ResourceBudget

    private var mode: String {
        if client.isStale { return "Inactive · stale sample" }
        if client.snoozeUntil != nil { return "Snoozed" }
        if budget.profile == "legacy" { return "Existing hook policy" }
        if !client.blockingOn || budget.profile == "advisory" { return "Warnings only" }
        return "Limits enabled"
    }

    var body: some View {
        DashboardCard {
            HStack {
                Text("Agent resources").font(.headline)
                Spacer()
                Text(mode).foregroundStyle(.secondary)
            }
            HStack(spacing: 0) {
                ForEach(["legacy", "advisory", "balanced", "responsive"], id: \.self) { name in
                    Button {
                        client.runPromptControl(["budget", "--profile", name])
                    } label: {
                        Text(name.capitalized).frame(maxWidth: .infinity).padding(.vertical, 6)
                            .background(name == budget.profile ? Color.primary.opacity(0.13) : .clear)
                            .fontWeight(name == budget.profile ? .semibold : .regular)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(name == budget.profile ? .isSelected : [])
                }
            }
            .overlay(Rectangle().strokeBorder(Color.primary.opacity(0.25)))
            if budget.profile != "legacy" && !client.isStale {
                Grid(alignment: .leading, horizontalSpacing: 22, verticalSpacing: 5) {
                    GridRow {
                        Text("Heavy jobs")
                        Text("\(budget.active) / \(budget.heavy_limit)")
                        Text("Subagents")
                        Text("\(budget.subagents) / \(budget.legacy_deny ? 0 : budget.subagent_limit)")
                    }
                    GridRow {
                        Text("CPU")
                        Text(budget.cpu.capitalized)
                        Text("Memory")
                        Text(budget.memory.capitalized)
                    }
                    GridRow {
                        Text("Paging")
                        Text(budget.paging.capitalized)
                        Text("Disk")
                        Text(budget.disk.capitalized)
                    }
                }
                .monospacedDigit()
                ForEach(budget.reasons, id: \.self) { reason in Text(reason).foregroundStyle(.secondary) }
                if budget.recovering { Text("Recovering · limits ease after 10 stable seconds") }
                if budget.legacy_deny { Text("Existing subagent policy also requests a pause.") }
                Divider()
                ForEach(client.hookStatus, id: \.client) { hook in
                    let age = Int(Date().timeIntervalSince1970) - (budget.seen[hook.client] ?? 0)
                    HStack {
                        Text(hook.label)
                        Spacer()
                        Text(!hook.installed ? "Not installed" : (0...900).contains(age)
                             ? "Tool hook observed · last 15 min" : "Installed · unverified")
                            .foregroundStyle(.secondary)
                    }
                }
                DisclosureGroup("Recent hook activity") {
                    if budget.activity.isEmpty { Text("No recent decisions") }
                    ForEach(budget.activity.indices, id: \.self) { i in
                        Text(budget.activity[i]).monospacedDigit().frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                if client.blockingOn && budget.profile != "advisory" {
                    if client.snoozeUntil != nil {
                        Button("Resume restrictions") { client.runPromptControl(["clear-snooze"]) }
                    } else {
                        Button("Pause restrictions for 15 min") { client.runPromptControl(["snooze", "15"]) }
                    }
                }
            }
        }
        .onAppear { client.loadHookStatus() }
    }
}
