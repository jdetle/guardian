import SwiftUI

struct SessionsView: View {
    @EnvironmentObject private var client: GuardianClient
    /// "all", or one agent: cursor | claude | codex.
    @State private var agent = "all"
    @State private var selectedID: String?

    private var shown: [SessionRecord] {
        agent == "all" ? client.sessions : client.sessions.filter { $0.client == agent }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text("Recent activity")
                    .font(.headline)
                Spacer()
                Picker("Agent", selection: $agent) {
                    Text("All agents").tag("all")
                    Text("Claude Code").tag("claude")
                    Text("Codex").tag("codex")
                    Text("Cursor").tag("cursor")
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
                Button("Refresh") {
                    client.loadSessions()
                }
                .keyboardShortcut("r")
            }
            .padding(.horizontal)
            .padding(.top)

            if shown.isEmpty {
                VStack(spacing: 8) {
                    Image(systemName: "tray")
                        .font(.largeTitle)
                        .foregroundStyle(.secondary)
                    Text("No Sessions Recorded")
                        .font(.headline)
                    Text("Sessions appear here as Cursor, Claude Code and Codex run with Guardian's hooks installed. Check them with: ~/.guardian/guardian hooks status")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                Table(shown, selection: $selectedID) {
                    TableColumn("Agent") { (session: SessionRecord) in
                        Text(session.clientLabel)
                            .font(.caption)
                    }
                    .width(min: 70, ideal: 85)

                    TableColumn("Project") { (session: SessionRecord) in
                        Text(session.project)
                            .font(.caption)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .help(session.cwd ?? "")
                    }
                    .width(min: 80, ideal: 130)

                    TableColumn("Now") { (session: SessionRecord) in
                        activityBadge(session.activity())
                    }
                    .width(min: 60, ideal: 75)

                    TableColumn("Last active") { (session: SessionRecord) in
                        Text(session.lastActiveText())
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    .width(min: 70, ideal: 90)

                    TableColumn("Duration") { (session: SessionRecord) in
                        Text(session.durationFormatted).monospacedDigit()
                    }
                    .width(min: 65, ideal: 85)
                }
                if let session = shown.first(where: { $0.id == selectedID }) {
                    sessionDetails(session)
                        .padding(.horizontal)
                        .padding(.bottom)
                }
            }
        }
        .onAppear {
            client.loadSessions()
        }
    }

    private func sessionDetails(_ session: SessionRecord) -> some View {
        DashboardCard(session.project, trailing: session.model) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    Text("\(session.turnCount ?? 0) turns")
                    Text("\(session.toolCallCount ?? 0) tools")
                    Text("\(session.subagentCount ?? 0) subagents")
                    Spacer()
                    statusBadge(session.status)
                    pressureBadge(session.pressureAvg ?? session.pressureAtStart)
                }
                VStack(alignment: .leading) {
                    Text("\(session.turnCount ?? 0) turns · \(session.toolCallCount ?? 0) tools · \(session.subagentCount ?? 0) subagents")
                    statusBadge(session.status)
                    pressureBadge(session.pressureAvg ?? session.pressureAtStart)
                }
            }
            HStack {
                if let cost = session.estimatedCostUsd {
                    Text(cost, format: .currency(code: "USD"))
                }
                Text("ROI")
                roiBar(session.roiScore)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder
    private func activityBadge(_ activity: SessionRecord.Activity) -> some View {
        let color: Color = {
            switch activity {
            case .working: return DashboardPalette.series
            case .idle: return DashboardPalette.good
            case .dormant, .ended: return DashboardPalette.inactive
            }
        }()
        Text(activity.rawValue.capitalized)
            .font(.caption)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(color.opacity(0.15))
            .foregroundStyle(color)
    }

    @ViewBuilder
    private func statusBadge(_ status: String?) -> some View {
        let text = status ?? "unknown"
        let color: Color = {
            switch text {
            case "completed": return DashboardPalette.good
            case "error": return DashboardPalette.critical
            case "aborted": return DashboardPalette.warning
            default: return DashboardPalette.inactive
            }
        }()
        Text(text.capitalized)
            .font(.caption)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(color.opacity(0.15))
            .foregroundStyle(color)
    }

    @ViewBuilder
    private func pressureBadge(_ pressure: String?) -> some View {
        let text = pressure ?? "unknown"
        let color: Color = {
            switch text {
            case "clear": return DashboardPalette.good
            case "strained": return DashboardPalette.warning
            case "critical": return DashboardPalette.critical
            default: return DashboardPalette.inactive
            }
        }()
        Text(text.capitalized)
            .font(.caption)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(color.opacity(0.15))
            .foregroundStyle(color)
    }

    @ViewBuilder
    private func roiBar(_ score: Double?) -> some View {
        if let score {
            HStack(spacing: 4) {
                Meter(fraction: score / 100, color: roiColor(score))
                    .accessibilityHidden(true)
                Text("\(Int(score))")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
        } else {
            Text("--")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private func roiColor(_ score: Double) -> Color {
        if score >= 70 { return DashboardPalette.good }
        if score >= 40 { return DashboardPalette.warning }
        return DashboardPalette.critical
    }
}
