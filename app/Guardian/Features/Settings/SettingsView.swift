import SwiftUI

struct SettingsView: View {
    @State private var configText: String = ""
    @State private var isSaving = false
    @State private var statusMessage: String?
    @State private var savedText = ""
    @State private var confirmReload = false
    @State private var confirmStop = false
    @State private var advanced = false
    @EnvironmentObject private var client: GuardianClient
    @AppStorage("s10ConsoleURL") private var productionConsole = ""
    @AppStorage("guardian.s10-alerts.console") private var alertsConsole = ""

    private let configPath: String = {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".guardian/config.toml")
            .path
    }()

    var body: some View {
        Form {
            Section("Prompt policy") {
                LabeledContent("Mode", value: client.isStale ? "Inactive" :
                    client.snoozeUntil != nil ? "Snoozed" : client.blockingOn ? "Pausing enabled" : "Warnings only")
            }
            Section("Connections") {
                LabeledContent("Production errors · Feed token",
                               value: productionConsole.isEmpty ? "Not connected" : productionConsole)
                LabeledContent("S10 alerts · Microsoft sign-in",
                               value: alertsConsole.isEmpty ? "Not connected" : alertsConsole)
            }
            Section("Service management") {
                HStack {
                    Button("Restart daemon") { restartDaemon() }
                    Button("Stop daemon", role: .destructive) { confirmStop = true }
                    Button("Open logs") { openLogs() }
                }
                if let statusMessage {
                    Text(statusMessage).font(.caption).foregroundStyle(.secondary)
                }
            }
            Section {
                DisclosureGroup("Advanced configuration", isExpanded: $advanced) {
                    Text(configPath).font(.caption).foregroundStyle(.secondary)
                    TextEditor(text: $configText)
                        .font(.system(.body, design: .monospaced))
                        .frame(minHeight: 160)
                        .accessibilityLabel("Guardian TOML configuration")
                    HStack {
                        Button("Save") { saveConfig() }
                            .disabled(isSaving || configText == savedText)
                        Button("Reload") {
                            if configText == savedText { loadConfig() } else { confirmReload = true }
                        }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .onAppear { if configText.isEmpty { loadConfig() } }
        .confirmationDialog("Discard unsaved edits?", isPresented: $confirmReload) {
            Button("Discard and reload", role: .destructive) { loadConfig() }
        }
        .confirmationDialog("Stop the Guardian daemon?", isPresented: $confirmStop) {
            Button("Stop daemon", role: .destructive) { stopDaemon() }
        } message: {
            Text("Live readings and prompt gates will stop.")
        }
    }

    private func loadConfig() {
        do {
            configText = try String(contentsOfFile: configPath, encoding: .utf8)
            savedText = configText
            statusMessage = nil
        } catch {
            configText = """
            # Guardian config not found.
            # Run the install script to create a default config.
            """
            savedText = configText
            statusMessage = "Config not found"
        }
    }

    private func saveConfig() {
        isSaving = true
        do {
            try configText.write(toFile: configPath, atomically: true, encoding: .utf8)
            savedText = configText
            restartDaemon()
        } catch {
            statusMessage = "Save failed: \(error.localizedDescription)"
        }
        isSaving = false
    }

    private func restartDaemon() {
        let guidance = DaemonService.guidance()
        guard guidance.canRestart else {
            statusMessage = "\(guidance.summary) \(guidance.command)"
            return
        }
        statusMessage = DaemonService.restart()
            ? "Restart sent. Readings come back within about 15 seconds; if they don’t, open the logs."
            : "launchctl could not load \(DaemonService.plistDisplayPath). \(guidance.fallback ?? "")"
    }

    private func stopDaemon() {
        statusMessage = DaemonService.stop()
            ? "Daemon stopped. Restart daemon starts it again."
            : "Couldn’t stop the daemon"
    }

    private func openLogs() { DaemonService.openLog() }
}
