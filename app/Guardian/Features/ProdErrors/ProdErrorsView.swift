import AppKit
import SwiftUI

/// Errors happening in prod right now, read from the s10 console.
struct ProdErrorsView: View {
    @EnvironmentObject private var s10: ProdErrorsClient
    @State private var showingConnect = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header
                .padding(.horizontal)
                .padding(.top)

            switch s10.status {
            case .notConfigured:
                placeholder(
                    icon: "link.badge.plus",
                    title: "Connect to s10",
                    detail: "Enter your s10 console URL and its Guardian feed token to see the errors happening in prod right now."
                ) {
                    Button("Connect…") { showingConnect = true }
                }
            case .loading where s10.feed == nil:
                ProgressView("Asking the console…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            case .failed(let message) where s10.feed == nil:
                placeholder(icon: "exclamationmark.triangle", title: "Couldn't load prod errors", detail: message) {
                    HStack {
                        Button("Retry") { s10.refresh() }
                        Button("Connection…") { showingConnect = true }
                    }
                }
            default:
                content
            }
        }
        .onAppear { s10.startPolling() }
        .onDisappear { s10.stopPolling() }
        .sheet(isPresented: $showingConnect) {
            ConnectSheet(isPresented: $showingConnect)
                .environmentObject(s10)
        }
    }

    private var header: some View {
        HStack {
            Text("Prod Errors")
                .font(.title2.bold())
            if let n = s10.feed?.errors.count, s10.status != .notConfigured {
                Text("\(n)")
                    .font(.caption.bold())
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(n == 0 ? Color.green.opacity(0.2) : Color.red.opacity(0.2))
                    .clipShape(Capsule())
            }
            Spacer()
            Picker("Window", selection: $s10.windowMinutes) {
                Text("15 min").tag(15)
                Text("1 hour").tag(60)
                Text("24 hours").tag(1440)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .fixedSize()
            Button("Refresh") { s10.refresh() }
                .disabled(s10.status == .notConfigured)
            Button {
                showingConnect = true
            } label: {
                Image(systemName: "gearshape")
            }
            .help("s10 console connection")
        }
    }

    @ViewBuilder
    private var content: some View {
        if let feed = s10.feed {
            VStack(alignment: .leading, spacing: 6) {
                statusLine(feed)
                    .padding(.horizontal)
                if feed.errors.isEmpty {
                    placeholder(
                        icon: "checkmark.seal",
                        title: "No open errors",
                        detail: "Nothing open has fired in prod in the last \(windowLabel(feed.windowMs)) across \(feed.tenantsChecked) tenant\(feed.tenantsChecked == 1 ? "" : "s")."
                    ) { EmptyView() }
                } else {
                    Table(feed.errors) {
                        TableColumn("Error") { (e: ProdError) in
                            HStack(spacing: 6) {
                                Circle()
                                    .fill(severityColor(e.severity))
                                    .frame(width: 7, height: 7)
                                Text(e.title)
                                    .lineLimit(1)
                                    .help(e.title)
                                if e.regressed {
                                    Text("regressed")
                                        .font(.caption2.bold())
                                        .foregroundStyle(.orange)
                                }
                            }
                        }
                        .width(min: 220, ideal: 340)
                        TableColumn("App") { (e: ProdError) in
                            Text(e.tenant).font(.caption)
                        }
                        .width(min: 70, ideal: 100)
                        TableColumn("Events") { (e: ProdError) in
                            Text("\(e.count)").monospacedDigit()
                        }
                        .width(min: 50, ideal: 60)
                        TableColumn("Users") { (e: ProdError) in
                            Text("\(e.affectedUsers)").monospacedDigit()
                        }
                        .width(min: 45, ideal: 55)
                        TableColumn("Last seen") { (e: ProdError) in
                            Text(e.lastSeen, style: .relative)
                                .font(.caption)
                                .help(e.lastSeen.formatted())
                        }
                        .width(min: 80, ideal: 100)
                        TableColumn("") { (e: ProdError) in
                            Button("Open") { open(e.url) }
                                .buttonStyle(.link)
                        }
                        .width(50)
                    }
                    .contextMenu(forSelectionType: ProdError.ID.self) { _ in
                    } primaryAction: { ids in
                        if let id = ids.first, let e = feed.errors.first(where: { $0.id == id }) {
                            open(e.url)
                        }
                    }
                    .padding(.horizontal)
                    .padding(.bottom)
                }
            }
        }
    }

    private func statusLine(_ feed: ProdErrorsFeed) -> some View {
        HStack(spacing: 8) {
            if case .failed(let message) = s10.status {
                Label(message, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
            } else if let t = s10.lastFetched {
                Text("Updated \(t.formatted(date: .omitted, time: .shortened)) · checks every minute while this tab is open")
            }
            if !feed.tenantFailures.isEmpty {
                Text("· couldn't read: \(feed.tenantFailures.joined(separator: ", "))")
                    .foregroundStyle(.orange)
            }
            Spacer()
            Button("Open console") { open(feed.consoleUrl + "/bug") }
                .buttonStyle(.link)
        }
        .font(.caption)
        .foregroundStyle(.secondary)
    }

    private func placeholder<A: View>(icon: String, title: String, detail: String, @ViewBuilder actions: () -> A) -> some View {
        VStack(spacing: 8) {
            Image(systemName: icon)
                .font(.largeTitle)
                .foregroundStyle(.secondary)
            Text(title).font(.headline)
            Text(detail)
                .font(.caption)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 420)
            actions()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func open(_ url: String) {
        // Only follow links on the configured console, whatever the feed says.
        guard let u = URL(string: url), url.hasPrefix(s10.consoleURL + "/") else { return }
        NSWorkspace.shared.open(u)
    }

    private func severityColor(_ severity: String) -> Color {
        switch severity.lowercased() {
        case "fatal", "critical": return .purple
        case "error": return .red
        case "warning", "warn": return .orange
        default: return .gray
        }
    }

    private func windowLabel(_ ms: Int64) -> String {
        let minutes = ms / 60_000
        return minutes >= 60 ? "\(minutes / 60) hour\(minutes / 60 == 1 ? "" : "s")" : "\(minutes) minutes"
    }
}

private struct ConnectSheet: View {
    @EnvironmentObject private var s10: ProdErrorsClient
    @Binding var isPresented: Bool
    @State private var url = ""
    @State private var token = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("s10 Console Connection").font(.headline)
            TextField("Console URL", text: $url, prompt: Text("https://console.example.com"))
            SecureField("Feed token", text: $token, prompt: Text(s10.hasToken ? "Saved in Keychain. Leave blank to keep it." : "S10_CONSOLE_GUARDIAN_TOKEN"))
            Text("The token is the console's S10_CONSOLE_GUARDIAN_TOKEN. Guardian keeps it in your login Keychain.")
                .font(.caption)
                .foregroundStyle(.secondary)
            HStack {
                if s10.hasToken {
                    Button("Disconnect", role: .destructive) {
                        s10.disconnect()
                        isPresented = false
                    }
                }
                Spacer()
                Button("Cancel") { isPresented = false }
                    .keyboardShortcut(.cancelAction)
                Button("Save") {
                    s10.configure(consoleURL: url, token: token)
                    isPresented = false
                }
                .keyboardShortcut(.defaultAction)
                .disabled(url.isEmpty || (token.isEmpty && !s10.hasToken))
            }
        }
        .padding(20)
        .frame(width: 440)
        .onAppear { url = s10.consoleURL }
    }
}
