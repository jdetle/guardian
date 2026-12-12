import SwiftUI

struct ContentView: View {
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
            List(selection: Binding<Destination?>(
                get: { destination },
                set: { if let selection = $0 { destination = selection } }
            )) {
                Section("This Mac") {
                    entry(.system, shortcut: "1")
                    entry(.sessions, shortcut: "2")
                    entry(.docker, shortcut: "3")
                }
                Section("S10") {
                    entry(.errors, shortcut: "4")
                    entry(.alerts, shortcut: "5")
                }
                Section {
                    entry(.settings, shortcut: ",")
                }
            }
            .listStyle(.sidebar)
            .navigationSplitViewColumnWidth(min: 145, ideal: 175, max: 215)
        } detail: {
            Group {
                switch destination {
                case .system: SystemView()
                case .sessions: SessionsView()
                case .docker: DockerView()
                case .errors: ProdErrorsView().environmentObject(ProdErrorsClient.shared)
                case .alerts: S10AlertsView()
                case .settings: SettingsView()
                }
            }
            .navigationTitle(destination.title)
        }
        .frame(minWidth: 700, minHeight: 500)
    }

    private func entry(_ item: Destination, shortcut: KeyEquivalent) -> some View {
        Button {
            destination = item
        } label: {
            Label(item.title, systemImage: item.icon)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(.plain)
        .tag(item)
        .keyboardShortcut(shortcut, modifiers: .command)
    }
}
