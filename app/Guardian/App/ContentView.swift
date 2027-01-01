import SwiftUI

struct ContentView: View {
    var previewMetric: TrendMetric?
    private enum Destination: String, Hashable {
        case system, sessions, docker, errors, alerts, settings

        var title: String {
            switch self {
            case .system: "System"
            case .sessions: "Sessions"
            case .docker: "Docker"
            case .errors: "Production Errors"
            case .alerts: "S10 Alerts"
            case .settings: "Settings"
            }
        }

        var icon: String {
            switch self {
            case .system: "gauge.with.dots.needle.33percent"
            case .sessions: "list.bullet.rectangle"
            case .docker: "shippingbox"
            case .errors: "exclamationmark.octagon"
            case .alerts: "bell"
            case .settings: "gear"
            }
        }
    }

    @AppStorage("guardian.dashboard.selection") private var destination: Destination = .system
    @EnvironmentObject private var client: GuardianClient

    var body: some View {
        NavigationSplitView {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    sidebarHeading("This Mac")
                    entry(.system, shortcut: "1")
                    entry(.sessions, shortcut: "2")
                    entry(.docker, shortcut: "3")
                    sidebarHeading("S10")
                    entry(.errors, shortcut: "4")
                    entry(.alerts, shortcut: "5")
                    Rectangle()
                        .fill(DashboardPalette.hairline)
                        .frame(height: 1)
                        .padding(.vertical, 10)
                    entry(.settings, shortcut: ",")
                }
                .padding(10)
            }
            .background(DashboardPalette.sidebar)
            .navigationSplitViewColumnWidth(min: 145, ideal: 175, max: 215)
        } detail: {
            Group {
                switch destination {
                case .system: SystemView(metric: previewMetric)
                case .sessions: SessionsView()
                case .docker: DockerView()
                case .errors: ProdErrorsView().environmentObject(ProdErrorsClient.shared)
                case .alerts: S10AlertsView()
                case .settings: SettingsView()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(DashboardPalette.canvas)
            .navigationTitle(destination.title)
        }
        .frame(minWidth: 700, minHeight: 500)
        .tint(DashboardPalette.series)
        .buttonStyle(GuardianControlStyle())
    }

    private func sidebarHeading(_ title: String) -> some View {
        Text(title)
            .font(.caption.weight(.semibold))
            .foregroundStyle(.secondary)
            .padding(.leading, 9)
            .padding(.top, 14)
            .padding(.bottom, 6)
            .accessibilityAddTraits(.isHeader)
    }

    private func entry(_ item: Destination, shortcut: KeyEquivalent) -> some View {
        Button {
            destination = item
        } label: {
            HStack(spacing: 8) {
                Image(systemName: item.icon)
                    .frame(width: 15)
                    .accessibilityHidden(true)
                Text(item.title)
            }
            .font(.callout.weight(destination == item ? .semibold : .regular))
            .padding(.horizontal, 9)
            .padding(.vertical, 7)
            .frame(maxWidth: .infinity, alignment: .leading)
            .foregroundStyle(destination == item ? DashboardPalette.series : Color.primary)
            .background(destination == item ? DashboardPalette.selection : .clear)
            .overlay(alignment: .leading) {
                if destination == item {
                    Rectangle().fill(DashboardPalette.series).frame(width: 2)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(destination == item ? .isSelected : [])
        .keyboardShortcut(shortcut, modifiers: .command)
        .previewLink("tab-" + item.rawValue)
    }
}
