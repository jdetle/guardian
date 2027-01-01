import AppKit
import SwiftUI

/// The panel that opens from the menu bar item: what the level is and why, what is switched
/// off, how today has gone, and where disk space can be found.
struct MenuBarView: View {
    @EnvironmentObject private var client: GuardianClient
    @State private var copiedPath: String?
    /// Paths ticked for deletion in the disk list.
    @State private var selected: Set<String> = []
    /// The worktree whose save is being worked out before asking about it.
    @State private var planningPath: String?
    /// True while what a delete would lose is being worked out, before asking.
    @State private var checkingDelete = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header

            if client.isStale {
                VStack(alignment: .leading, spacing: 6) {
                    Text("guardiand is not reporting. The numbers below are old and the gates are off.")
                        .fixedSize(horizontal: false, vertical: true)
                    DaemonRestartSteps()
                }
                .font(.caption)
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Rectangle().fill(DashboardPalette.warning.opacity(0.15)))
            }
            if let problem = client.state.configProblems.first, !client.isStale {
                notice(
                    "Config problem: \(problem)",
                    detail: "Details: ~/.guardian/guardian config check",
                    color: DashboardPalette.warning
                )
            }

            Divider()
            promptControls

            Divider()
            metrics

            if let today = client.today, today.totalSecs > 0 {
                Divider()
                todayRow(today)
            }

            Divider()
            sessionsSection

            Divider()
            diskSection

            if !client.queueEntries.isEmpty {
                Divider()
                queueSection
            }

            Divider()
            HStack {
                Button("Open dashboard") { DashboardWindow.shared.show(client: client) }
                Spacer()
                Button("Quit") { NSApplication.shared.terminate(nil) }
            }
        }
        .padding()
        .frame(width: 360)
        .background(DashboardPalette.canvas)
        .tint(DashboardPalette.series)
        .buttonStyle(GuardianControlStyle())
        .onAppear {
            client.loadPromptControls()
            client.loadStats()
        }
        // A new scan can change what a row is (safe then, needing a look now), so ticks
        // made against the old one are dropped rather than carried over.
        .onChange(of: client.diskReport?.scannedAt) { _, _ in
            selected = []
        }
    }

    // MARK: - Header

    private var header: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Rectangle()
                    .fill(pressureColor)
                    .frame(width: 8, height: 8)
                Text("Guardian")
                    .font(.headline)
                Spacer()
                Text(client.isStale ? "Offline" : client.state.pressure.rawValue.capitalized)
                    .font(.caption)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(pressureColor.opacity(0.2))
                    .foregroundStyle(pressureColor)
            }
            if client.isStale {
                Text("Prompt gates are inactive.").font(.caption).foregroundStyle(.secondary)
            } else {
                Text(whyText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var whyText: String {
        let reasons = client.state.pressureReasons
        if reasons.isEmpty {
            return client.state.pressure == .clear ? "Nothing is under pressure." : "No cause reported."
        }
        return reasons.prefix(3).joined(separator: " · ")
    }

    private func notice(_ text: String, detail: String, color: Color) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(text)
                .font(.caption)
                .fixedSize(horizontal: false, vertical: true)
            Text(detail)
                .font(.caption2.monospaced())
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
        }
        .padding(8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Rectangle().fill(color.opacity(0.15)))
    }

    // MARK: - Overrides

    private var promptControls: some View {
        VStack(alignment: .leading, spacing: 6) {
            if !client.blockingOn {
                // Guardian starts out only warning. Snooze and allow-once lift pauses, so
                // there is nothing for them to do until pausing has been allowed.
                HStack(alignment: .firstTextBaseline) {
                    VStack(alignment: .leading, spacing: 1) {
                        Text("Warnings only")
                            .font(.caption)
                        Text("Guardian tells agents about load. It does not pause prompts or stop subagents.")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    Button("Allow pausing…") { confirmBlocking() }
                        .help("Lets Guardian pause prompts and deny subagents when your settings say to. You can turn it off again here.")
                }
            } else if let expiry = client.snoozeUntil {
                HStack {
                    VStack(alignment: .leading, spacing: 1) {
                        Text("Snoozed until \(expiry.formatted(date: .omitted, time: .shortened))")
                            .font(.caption)
                        Text("Prompt gates and subagent limits are off.")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Resume now") { client.runPromptControl(["clear-snooze"]) }
                }
            } else {
                HStack {
                    Button("Snooze 15 min") { client.runPromptControl(["snooze", "15"]) }
                    Menu {
                        Button("5 minutes") { client.runPromptControl(["snooze", "5"]) }
                        Button("30 minutes") { client.runPromptControl(["snooze", "30"]) }
                        Button("60 minutes") { client.runPromptControl(["snooze", "60"]) }
                        Button("2 hours (the most allowed)") { client.runPromptControl(["snooze", "120"]) }
                        Divider()
                        Button("Go back to warnings only") { client.runPromptControl(["blocking", "off"]) }
                    } label: {
                        Image(systemName: "ellipsis.circle")
                            .accessibilityLabel("More snooze durations, and turning pausing off")
                    }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                    Spacer()
                    Button(client.allowOncePending ? "Allow once armed" : "Allow once") {
                        client.runPromptControl(["once"])
                    }
                    .disabled(client.allowOncePending)
                    .help("Lets the next paused prompt through. Expires after 10 minutes.")
                }
            }

            if let error = client.promptControlError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(DashboardPalette.critical)
            }
        }
    }

    // MARK: - Numbers

    private var metrics: some View {
        let s = client.state
        return VStack(alignment: .leading, spacing: 6) {
            metricRow(
                label: "Memory free",
                value: String(format: "%.1f of %.0f GB", s.memoryAvailableGb, s.memoryTotalGb),
                progress: 1.0 - (s.memoryAvailableGb / max(s.memoryTotalGb, 1))
            )
            metricRow(label: "Swap used", value: String(format: "%.0f%%", s.swapUsedPercent), progress: s.swapUsedPercent / 100)
            metricRow(label: "CPU", value: String(format: "%.0f%%", s.cpuPercent), progress: s.cpuPercent / 100)
            metricRow(
                label: "Disk",
                value: String(format: "%.1f GB free", s.disk.availableGb),
                progress: s.disk.usedPercent / 100,
                tint: diskColor
            )
            HStack(spacing: 12) {
                tag("macOS memory", s.memoryPressureLevel)
                tag("Thermal", s.thermalState)
                Spacer()
            }
            if s.agents.totalMb > 0 {
                Text(agentsText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if s.docker.runningContainers > 0 {
                Text("Docker: \(s.docker.runningContainers) containers, \(String(format: "%.0f%%", s.docker.totalCpuPercent)) CPU")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private var agentsText: String {
        let a = client.state.agents
        var parts: [String] = []
        if a.claudeMb > 0 { parts.append("Claude \(a.claudeMb)") }
        if a.codexMb > 0 { parts.append("Codex \(a.codexMb)") }
        if a.cursorMb > 0 { parts.append("Cursor \(a.cursorMb)") }
        return String(format: "Agents use %.1f GB", Double(a.totalMb) / 1024)
            + (parts.isEmpty ? "" : " (\(parts.joined(separator: ", ")) MB)")
    }

    private func tag(_ label: String, _ value: String) -> some View {
        HStack(spacing: 4) {
            Text(label)
                .foregroundStyle(.secondary)
            Text(value)
        }
        .font(.caption)
    }

    private func metricRow(label: String, value: String, progress: Double, tint: Color? = nil) -> some View {
        HStack {
            Text(label)
                .font(.caption)
                .frame(width: 80, alignment: .leading)
            Meter(fraction: progress, color: tint ?? progressColor(progress))
                .accessibilityHidden(true)
            Text(value)
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
                .frame(width: 104, alignment: .trailing)
        }
    }

    private func todayRow(_ today: DayStats) -> some View {
        let changes = today.transitions == 1 ? "1 change" : "\(today.transitions) changes"
        return VStack(alignment: .leading, spacing: 2) {
            Text("Today")
                .font(.caption.weight(.semibold))
            Text(
                "\(today.percent(today.clearSecs))% clear · \(today.percent(today.strainedSecs))% strained · "
                    + "\(today.percent(today.criticalSecs))% critical · \(changes)"
            )
            .font(.caption.monospacedDigit())
            .foregroundStyle(.secondary)
        }
    }

    /// Pausing is an opt-in: say what it means before turning it on. Cancel is the default.
    private func confirmBlocking() {
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = "Let Guardian pause prompts?"
        alert.informativeText = "Until now Guardian has only warned. With this on, its hooks in Cursor, Claude Code and Codex may pause a prompt, or deny a new subagent, when your settings in ~/.guardian/config.toml say to. With the defaults that is a prompt asking for heavy local work (a full build, a full test run) while the machine is under critical pressure; subagents are never denied unless you set that too.\n\nA paused prompt can be let through with Allow once or Snooze. You can go back to warnings only from the menu next to Snooze, or with: guardian blocking off"
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Allow pausing")
        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertSecondButtonReturn {
            client.runPromptControl(["blocking", "on", "--yes"])
        }
    }

    // MARK: - Agent sessions

    /// Which agents have sessions open and what they are doing, from the sessions.db that
    /// the hooks for Cursor, Claude Code and Codex write to; and a way to put those hooks
    /// right when an agent's are missing or from an older Guardian.
    private var sessionsSection: some View {
        let live = AgentSessions.live(client.sessions)
        // Hooks from an older Guardian are something to update. An agent with none may have
        // been left without on purpose: that is said quietly, and adding them is asked for.
        let behind = client.hookStatus.filter { $0.installed && !$0.current }
        let without = client.hookStatus.filter { $0.present && !$0.installed }
        return VStack(alignment: .leading, spacing: 4) {
            Text("Agent sessions")
                .font(.caption.weight(.semibold))
            if live.isEmpty {
                Text("None open in the last 12 hours.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            ForEach(live) { agent in
                HStack(alignment: .firstTextBaseline) {
                    Text(agent.label)
                        .font(.caption)
                        .frame(width: 84, alignment: .leading)
                    Text(sessionsText(agent))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
            }
            if !behind.isEmpty {
                HStack(alignment: .firstTextBaseline) {
                    Text("Hooks from an older Guardian in \(behind.map(\.label).joined(separator: ", ")), so their sessions are not followed fully.")
                        .font(.caption2)
                        .foregroundStyle(DashboardPalette.warning)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    if client.installingHooks {
                        ProgressView()
                            .controlSize(.small)
                    } else {
                        Button("Update hooks") {
                            client.installHooks()
                        }
                        .controlSize(.small)
                        .help("Brings Guardian's hooks up to date in the agents that already have them. Other hooks in their settings are left alone.")
                    }
                }
            }
            if !without.isEmpty {
                HStack(alignment: .firstTextBaseline) {
                    Text("Not followed: \(without.map(\.label).joined(separator: ", ")) (no Guardian hooks).")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    if !client.installingHooks {
                        Button("Add hooks…") {
                            confirmAddHooks(without)
                        }
                        .controlSize(.small)
                    }
                }
            }
            if let message = client.hookMessage {
                Text(message)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    /// Adding Guardian to an agent that has none is asked for by name. Cancel is the default.
    private func confirmAddHooks(_ agents: [HookClientStatus]) {
        let names = agents.map(\.label).joined(separator: ", ")
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = "Add Guardian's hooks to \(names)?"
        alert.informativeText = "This adds entries to the hook settings of \(names): a line of load context when a session starts, warnings about load on prompts and before heavy tool calls, and records of what each session does, so that it can be followed here. Hooks already in those settings are left alone, and the file as it was is kept beside it. For Cursor it also adds the /guardian slash commands to ~/.cursor/commands, and the Guardian .command files and a default hook_policy.json (if there is none) to ~/.guardian.\n\nGuardian only warns unless you have allowed pausing. Codex runs new hooks only once you approve them: /hooks, or Settings > Hooks."
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Add hooks")
        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertSecondButtonReturn {
            client.installHooks(for: agents.map(\.client))
        }
    }

    /// "1 working in guardian · 2 idle"
    private func sessionsText(_ agent: AgentSessions) -> String {
        var parts: [String] = []
        if agent.working > 0 {
            var text = "\(agent.working) working"
            if !agent.workingOn.isEmpty {
                text += " in \(agent.workingOn.prefix(2).joined(separator: ", "))"
            }
            parts.append(text)
        }
        if agent.idle > 0 {
            parts.append("\(agent.idle) idle")
        }
        return parts.joined(separator: " · ")
    }

    // MARK: - Disk

    /// Height of the list of targets. Exact, not a maximum: a menu bar panel sizes itself to
    /// the least its content needs, which for a scroll view with only a maximum is nothing,
    /// and the rows vanished. Sized so the whole panel fits a 13-inch screen.
    private static let listHeight: CGFloat = 214

    private var diskSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Free up disk space")
                    .font(.caption.weight(.semibold))
                Spacer()
                if client.diskScanning {
                    ProgressView()
                        .controlSize(.small)
                    Text("Scanning…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    Button(client.diskReport == nil ? "Find space to free" : "Scan again") {
                        client.scanDisk()
                    }
                }
            }

            if let error = client.diskScanError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(DashboardPalette.critical)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let message = client.deleteMessage {
                Text(message)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let report = client.diskReport {
                if report.targets.isEmpty && report.bundles.isEmpty {
                    Text("Nothing large and easy to remove was found.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    Text(summary(report))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    targetList(report)
                }
            } else if !client.diskScanning {
                Text("Lists build output, dependency folders, unused worktrees and caches, with what deleting each would free. Finding them deletes nothing.")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func summary(_ report: DiskReport) -> String {
        var text = "\(report.reposScanned) git repositories scanned. "
            + "Deleting would free \(DiskTarget.sizeText(report.regeneratesBytes)) that comes back on its own, "
            + "\(DiskTarget.sizeText(report.reviewBytes)) that needs a look."
        if report.fromCache, let scannedAt = report.scannedAt {
            let formatter = RelativeDateTimeFormatter()
            formatter.unitsStyle = .full
            text = "Saved scan from \(formatter.localizedString(for: scannedAt, relativeTo: Date())). " + text
        }
        if report.unmeasured > 0 {
            text += " \(report.unmeasured) recently used places were not measured."
        }
        return text
    }

    /// Ticked rows that are still in the list, without any that sit inside another.
    private func picked(from targets: [DiskTarget]) -> [DiskTarget] {
        DiskTarget.withoutNested(targets.filter { selected.contains($0.path) })
    }

    /// Everything found, in one scrolling list: stale bundles first, then worktrees with
    /// unsaved work, then single folders, then what an ordinary delete
    /// keeps (temp files, toolchains, Docker's disk). Everything can be ticked. Each group lists what frees the most first.
    @ViewBuilder
    private func targetList(_ report: DiskReport) -> some View {
        // By the size each row shows; a bundle's detail line still says how stale it is.
        let bundles = report.bundles.largestFirst { ($0.tickFreedBytes, $0.freedBytes) }
        let members = bundles.flatMap(\.members)
        // Stale folders that can be deleted but need a look are offered one at a time.
        let singles = (members.filter { $0.deletable && !$0.regenerates } + report.targets.filter(\.deletable))
            .largestFirst { ($0.freedBytes, $0.bytes) }
        // Worktrees held back only by unsaved work: one button commits it, pushes its
        // branch and then removes the worktree.
        let unsaved = (members + report.targets).filter(\.saveable)
            .largestFirst { ($0.freedBytes, $0.bytes) }
        let manual = (members + report.targets).filter { !$0.deletable && !$0.saveable && !$0.isSuggestion }
            .largestFirst { ($0.freedBytes, $0.bytes) }
        let suggestions = report.targets.filter(\.isSuggestion)
            .largestFirst { ($0.freedBytes, $0.bytes) }
        let chosen = picked(from: members + report.targets)
        let old = Set(bundles.filter { $0.isOld && $0.isProject }.flatMap(\.deletePaths))
        let canDelete = !members.isEmpty || report.targets.contains { !$0.isSuggestion }

        if canDelete {
            Text((bundles.isEmpty ? "" : "Stale things come first, bundled by project; the largest lead each group. ")
                + "Tick what to delete, then press Delete selected. Nothing is removed until you confirm.")
                .font(.caption)
                .fixedSize(horizontal: false, vertical: true)
        }
        Text(counts(bundles: bundles.count, unsaved: unsaved.count, singles: singles.count, manual: manual.count, suggestions: suggestions.count))
            .font(.caption2)
            .foregroundStyle(.secondary)
        ScrollView {
            VStack(alignment: .leading, spacing: 4) {
                ForEach(bundles) { bundle in
                    bundleRow(bundle)
                }
                if !unsaved.isEmpty {
                    listLabel(
                        "Unsaved work: Save & delete commits and pushes it first. Ticking deletes it without saving. Both ask first.",
                        first: bundles.isEmpty
                    )
                    ForEach(unsaved) { target in
                        unsavedRow(target)
                    }
                }
                if !singles.isEmpty {
                    if !bundles.isEmpty || !unsaved.isEmpty {
                        listLabel("Single folders", first: false)
                    }
                    ForEach(singles) { target in
                        deletableRow(target)
                    }
                }
                if !manual.isEmpty {
                    listLabel(
                        "Look closely: temp files, toolchains and other things Guardian deletes only when you tick them. You are told what goes before anything does.",
                        first: bundles.isEmpty && singles.isEmpty && unsaved.isEmpty
                    )
                    ForEach(manual) { target in
                        commandRow(target)
                    }
                }
                if !suggestions.isEmpty {
                    listLabel(
                        "Not used lately: apps, their data and large files. Guardian never deletes these; show one in Finder, or copy its command.",
                        first: bundles.isEmpty && singles.isEmpty && unsaved.isEmpty && manual.isEmpty
                    )
                    ForEach(suggestions) { target in
                        suggestionRow(target)
                    }
                }
            }
        }
        .frame(height: Self.listHeight)
        if canDelete {
            HStack {
                Button(selected.isEmpty ? "Tick old and safe" : "Untick all") {
                    selected = selected.isEmpty ? old : []
                }
                .disabled(selected.isEmpty && old.isEmpty)
                .help(old.isEmpty
                    ? "No project has anything that both comes back on its own and has gone untouched for \(DiskTarget.oldDays) days. Tick rows yourself."
                    : "Ticks every bundle untouched for \(DiskTarget.oldDays) days or more: only what comes back on its own")
                Spacer()
                if checkingDelete {
                    ProgressView()
                        .controlSize(.small)
                }
                Button(chosen.isEmpty
                    ? "Delete selected…"
                    : "Delete \(chosen.count) selected (\(DiskTarget.sizeText(chosen.map(\.freedBytes).reduce(0, +))))…") {
                    beginDelete(chosen)
                }
                .disabled(chosen.isEmpty || checkingDelete || !client.deletingPaths.isEmpty)
                .help("Checks each one again, then says what would be lost and asks before deleting anything")
            }
        }
    }

    private func listLabel(_ text: String, first: Bool) -> some View {
        Text(text)
            .font(.caption2.weight(.semibold))
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, first ? 0 : 6)
    }

    private func counts(bundles: Int, unsaved: Int, singles: Int, manual: Int, suggestions: Int) -> String {
        let plural = { (n: Int, one: String, many: String) in n == 1 ? "1 \(one)" : "\(n) \(many)" }
        var parts: [String] = []
        if bundles > 0 { parts.append(plural(bundles, "stale bundle", "stale bundles")) }
        if unsaved > 0 { parts.append("\(unsaved) with unsaved work") }
        if singles > 0 { parts.append(plural(singles, "single folder", "single folders")) }
        if manual > 0 { parts.append("\(manual) to look at closely") }
        if suggestions > 0 { parts.append("\(suggestions) not used lately") }
        return parts.joined(separator: ", ") + ". Scroll for more."
    }

    /// A bundle as one row: ticking it ticks everything in it that can go without a look.
    private func bundleRow(_ bundle: DiskBundle) -> some View {
        let paths = Set(bundle.tickPaths)
        let isOn = Binding(
            get: { !paths.isEmpty && paths.isSubset(of: selected) },
            set: { on in
                if on { selected.formUnion(paths) } else { selected.subtract(paths) }
            }
        )
        let canTick = !paths.isEmpty && client.deletingPaths.isEmpty
        return HStack(alignment: .top, spacing: 8) {
            if !client.deletingPaths.isDisjoint(with: paths) {
                ProgressView()
                    .controlSize(.small)
                    .frame(width: 16)
            } else {
                Toggle("Delete the stale folders of \(bundle.name)", isOn: isOn)
                    .toggleStyle(.checkbox)
                    .labelsHidden()
                    .disabled(!client.deletingPaths.isEmpty)
            }
            Text(DiskTarget.sizeText(bundle.tickFreedBytes))
                .font(.caption.monospacedDigit().weight(.medium))
                .frame(width: 56, alignment: .trailing)
            VStack(alignment: .leading, spacing: 1) {
                Text(bundle.name)
                    .font(.caption)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(bundle.contents)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Text(bundle.detail)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(3)
                    .fixedSize(horizontal: false, vertical: true)
                    .help(bundle.members.prefix(12).map { "\($0.sizeText)  \($0.displayPath)" }.joined(separator: "\n"))
            }
            Spacer(minLength: 0)
        }
        .padding(6)
        .background(Rectangle().fill(Color.primary.opacity(isOn.wrappedValue ? 0.12 : 0.05)))
        .contentShape(Rectangle())
        .onTapGesture {
            if canTick { isOn.wrappedValue.toggle() }
        }
    }

    private func deletableRow(_ target: DiskTarget) -> some View {
        tickableRow(target) { EmptyView() }
    }

    /// A row with a checkbox, ticked by a click anywhere on it, and `trailing` at its end.
    private func tickableRow(_ target: DiskTarget, @ViewBuilder trailing: () -> some View) -> some View {
        let isOn = Binding(
            get: { selected.contains(target.path) },
            set: { on in
                if on { selected.insert(target.path) } else { selected.remove(target.path) }
            }
        )
        return HStack(alignment: .top, spacing: 8) {
            if client.deletingPaths.contains(target.path) {
                ProgressView()
                    .controlSize(.small)
                    .frame(width: 16)
            } else {
                Toggle("Delete \(target.displayPath)", isOn: isOn)
                    .toggleStyle(.checkbox)
                    .labelsHidden()
                    .disabled(!client.deletingPaths.isEmpty)
            }
            targetText(target)
            Spacer(minLength: 0)
            finderButton(target)
            trailing()
        }
        .padding(6)
        .background(Rectangle().fill(Color.primary.opacity(isOn.wrappedValue ? 0.12 : 0.05)))
        .contentShape(Rectangle())
        .onTapGesture {
            if client.deletingPaths.isEmpty { isOn.wrappedValue.toggle() }
        }
    }

    /// A worktree kept only by unsaved work, with the button that saves it and removes it.
    private func unsavedRow(_ target: DiskTarget) -> some View {
        tickableRow(target) {
            if planningPath == target.path {
                ProgressView()
                    .controlSize(.small)
            } else {
                Button("Save & delete…") {
                    beginSave(target)
                }
                .controlSize(.small)
                .disabled(!client.deletingPaths.isEmpty || planningPath != nil)
                .help("Commits its uncommitted files, pushes its branch, checks the remote has it, then removes the worktree")
            }
        }
    }

    /// Work out what a save would do, then ask. Nothing is changed before the answer.
    private func beginSave(_ target: DiskTarget) {
        planningPath = target.path
        client.planSave(target) { result in
            planningPath = nil
            guard let result, result.ok, let plan = result.plan else {
                let alert = NSAlert()
                alert.alertStyle = .informational
                alert.messageText = "Guardian will not save this one"
                alert.informativeText = "\(target.displayPath)\n\n"
                    + (result?.error ?? "The save command did not run. It needs guardian 0.12 or newer: bash scripts/install.sh")
                    + "\n\nNothing was changed."
                NSApp.activate(ignoringOtherApps: true)
                alert.runModal()
                return
            }
            confirmSave(target, plan)
        }
    }

    /// Say exactly what will be committed and pushed, and ask. Cancel is the default.
    private func confirmSave(_ target: DiskTarget, _ plan: SavePlan) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Commit, push, then remove this worktree?"
        var lines = [target.displayPath]
        let commit: String
        switch plan.files.count {
        case 0: commit = "Nothing is uncommitted"
        case 1: commit = "Commits 1 file"
        default: commit = "Commits \(plan.files.count) files"
        }
        let branch: String
        if let shared = plan.fromBranch {
            branch = "; \(shared) is a shared branch, so the work goes on a new one, \(plan.branch),"
        } else if plan.newBranch {
            branch = "; its detached HEAD goes on a new branch, \(plan.branch),"
        } else {
            branch = plan.files.isEmpty ? " on branch \(plan.branch);" : " to branch \(plan.branch)"
        }
        let push: String
        if plan.upToDate {
            push = " \(plan.remote)/\(plan.remoteBranch) already has it, so nothing is pushed."
        } else if plan.beside {
            push = " and pushes it to \(plan.remote) as a new branch, \(plan.remoteBranch). \(plan.remote)/\(plan.branch) is left as it is."
        } else {
            push = " and pushes it to \(plan.remote)/\(plan.remoteBranch), which is not on the remote yet."
        }
        lines.append("\(commit)\(branch)\(push) Then removes the worktree, freeing about \(target.sizeText).")
        if !plan.files.isEmpty {
            var files = plan.files.prefix(8).joined(separator: "\n")
            if plan.files.count > 8 { files += "\n…and \(plan.files.count - 8) more" }
            lines.append(files)
        }
        if !plan.ignored.isEmpty {
            lines.append("NOT saved, because git ignores \(plan.ignored.count == 1 ? "it" : "them"), and deleted with the worktree: "
                + plan.ignored.prefix(6).joined(separator: ", ")
                + (plan.ignored.count > 6 ? " and \(plan.ignored.count - 6) more" : ""))
        }
        lines.append("Your commit and push hooks run as usual, and nothing is force-pushed. If a hook refuses, the push does not go through, or anything here changes first, the worktree is kept.")
        alert.informativeText = lines.joined(separator: "\n\n")
        alert.addButton(withTitle: "Cancel")
        let save = alert.addButton(withTitle: "Save and delete")
        save.hasDestructiveAction = true
        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertSecondButtonReturn {
            client.saveAndDelete(target, plan: plan)
        }
    }

    private func commandRow(_ target: DiskTarget) -> some View {
        tickableRow(target) { copyButton(target) }
    }

    /// Something only the user can judge: no checkbox, since Guardian would refuse it.
    private func suggestionRow(_ target: DiskTarget) -> some View {
        HStack(alignment: .top, spacing: 8) {
            targetText(target)
            Spacer(minLength: 0)
            finderButton(target)
            copyButton(target)
        }
        .padding(6)
        .background(Rectangle().fill(Color.primary.opacity(0.05)))
    }

    private func copyButton(_ target: DiskTarget) -> some View {
        Button(copiedPath == target.path ? "Copied" : "Copy") {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(target.remove, forType: .string)
            copiedPath = target.path
        }
        .controlSize(.small)
        .help("Copy the command that does it by hand: \(target.remove)")
    }

    private func targetText(_ target: DiskTarget) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Text(target.sizeText)
                .font(.caption.monospacedDigit().weight(.medium))
                .frame(width: 56, alignment: .trailing)
            VStack(alignment: .leading, spacing: 1) {
                Text(target.what)
                    .font(.caption)
                    .lineLimit(1)
                Text(target.displayPath)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(target.detailText)
                    .font(.caption2)
                    .foregroundStyle(target.regenerates ? Color.secondary : DashboardPalette.warning)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                    .help(target.detailText)
            }
        }
    }

    private func finderButton(_ target: DiskTarget) -> some View {
        Button {
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: target.path)])
        } label: {
            Image(systemName: "folder")
        }
        .buttonStyle(.borderless)
        .help("Show in Finder")
    }

    /// Work out what deleting these would lose, then ask. Nothing is changed before the answer.
    private func beginDelete(_ targets: [DiskTarget]) {
        guard !targets.isEmpty else { return }
        checkingDelete = true
        client.planDelete(targets) { plans in
            checkingDelete = false
            guard let plans else {
                let alert = NSAlert()
                alert.messageText = "Nothing was deleted"
                alert.informativeText = "The check before deleting did not run. It needs guardian 0.18 or newer: bash scripts/install.sh"
                NSApp.activate(ignoringOtherApps: true)
                alert.runModal()
                return
            }
            confirmDelete(targets, plans: Dictionary(plans.map { ($0.path, $0) }, uniquingKeysWith: { first, _ in first }))
        }
    }

    /// Ask before deleting, naming everything that would be lost. Cancel is the default
    /// button; the delete button is marked destructive, so Return never deletes.
    private func confirmDelete(_ all: [DiskTarget], plans: [String: DeletePlan]) {
        let possible = all.filter { plans[$0.path]?.ok == true }
        let kept = all.filter { plans[$0.path]?.ok != true }
        let isForced = { (target: DiskTarget) in plans[target.path]?.needsForce == true }
        // What is lost for good is listed first, then what needs a look.
        let forced = possible.filter(isForced)
        let rest = possible.filter { !isForced($0) }
        let targets = forced + rest.filter { !$0.regenerates } + rest.filter(\.regenerates)
        let total = DiskTarget.sizeText(targets.map(\.freedBytes).reduce(0, +))

        var lines: [String] = []
        for target in targets {
            lines.append("\(target.sizeText)  \(target.displayPath)")
            let loses = plans[target.path]?.loses ?? []
            if !loses.isEmpty {
                lines += loses.map { "    Loses \($0)" }
            } else if !target.regenerates {
                lines.append("    Look first: \(target.detailText)")
            }
        }
        if !kept.isEmpty {
            if !lines.isEmpty { lines.append("") }
            lines.append("Will be kept:")
            lines += kept.map { "\($0.displayPath)\n    \(plans[$0.path]?.error ?? "it could not be checked")" }
        }

        let alert = NSAlert()
        alert.accessoryView = Self.scrollingText(lines.joined(separator: "\n"))
        guard !targets.isEmpty else {
            alert.messageText = "None of these can be deleted right now"
            NSApp.activate(ignoringOtherApps: true)
            alert.runModal()
            return
        }
        alert.alertStyle = !forced.isEmpty ? .critical : targets.allSatisfy(\.regenerates) ? .informational : .warning
        alert.messageText = targets.count == 1
            ? "Delete \(targets[0].what), freeing about \(total)?"
            : "Delete these \(targets.count) items, freeing about \(total)?"
        var notes: [String] = []
        if !forced.isEmpty {
            notes.append("\(forced.count == 1 ? "1 item is" : "\(forced.count) items are") normally kept. What each one loses is listed below, and it is not saved anywhere first.")
        }
        if targets.contains(where: { $0.kind == "worktree" }) {
            notes.append("Worktrees are removed with everything in them, such as .env files; their branches stay.")
        }
        notes.append("A worktree is kept if its unsaved or ignored files change before it is deleted. This cannot be undone.")
        alert.informativeText = notes.joined(separator: "\n\n")
        alert.addButton(withTitle: "Cancel")
        let delete = alert.addButton(withTitle: forced.isEmpty ? "Delete" : "Delete anyway")
        delete.hasDestructiveAction = true
        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertSecondButtonReturn {
            selected.subtract(targets.map(\.path))
            // Anything with something to lose goes only as it was described here.
            let ids = targets.compactMap { target -> (String, String)? in
                guard let plan = plans[target.path], let id = plan.id else { return nil }
                return plan.needsForce == true || plan.loses?.isEmpty == false ? (target.path, id) : nil
            }
            client.deleteTargets(targets, forced: Dictionary(ids, uniquingKeysWith: { first, _ in first }))
        }
    }

    /// Text for a dialog that may be long: every item is named, and it scrolls.
    private static func scrollingText(_ text: String) -> NSView {
        let scroll = NSTextView.scrollableTextView()
        let lines = CGFloat(text.split(separator: "\n", omittingEmptySubsequences: false).count)
        scroll.frame = NSRect(x: 0, y: 0, width: 440, height: min(260, max(56, lines * 22)))
        scroll.borderType = .lineBorder
        if let view = scroll.documentView as? NSTextView {
            view.string = text
            view.isEditable = false
            view.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
            view.textContainerInset = NSSize(width: 4, height: 4)
        }
        return scroll
    }

    // MARK: - Queue

    private var queueSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Queued jobs (\(client.queueEntries.count))")
                .font(.caption.weight(.semibold))
            ScrollView {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(client.queueEntries) { entry in
                        Button {
                            CursorWorkspaceOpener.open(workspacePath: entry.workspacePath)
                        } label: {
                            VStack(alignment: .leading, spacing: 1) {
                                Text(entry.title)
                                    .font(.caption)
                                    .lineLimit(2)
                                    .multilineTextAlignment(.leading)
                                if let workspace = entry.workspacePath, !workspace.isEmpty {
                                    Text(workspace)
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(6)
                            .background(Rectangle().fill(Color.primary.opacity(0.05)))
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .frame(maxHeight: 120)
        }
    }

    // MARK: - Colors

    private var pressureColor: Color {
        client.isStale ? DashboardPalette.inactive : client.state.pressure.color
    }

    private var diskColor: Color {
        switch client.state.disk.level {
        case "critical": return DashboardPalette.critical
        case "warn": return DashboardPalette.warning
        default: return DashboardPalette.good
        }
    }

    private func progressColor(_ value: Double) -> Color {
        if value > 0.9 { return DashboardPalette.critical }
        if value > 0.7 { return DashboardPalette.warning }
        return DashboardPalette.good
    }
}
