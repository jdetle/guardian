import SwiftUI

struct S10AlertsView: View {
    @Environment(\.openURL) private var openURL
    @AppStorage("guardian.s10-alerts.console") private var savedAddress = ""
    @State private var address = ""
    @State private var token: String?
    @State private var account: String?
    @State private var alerts: [S10Alert] = []
    @State private var device: S10AlertsClient.DeviceCode?
    @State private var message: String?
    @State private var signIn: Task<Void, Never>?
    @State private var refreshing = false
    @State private var loaded = false
    @State private var lastFetched: Date?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if let token {
                HStack {
                    Text(account ?? "S10 Alerts").font(.headline)
                    Spacer()
                    Button("Refresh") { Task { await refresh(token) } }.disabled(refreshing).keyboardShortcut("r")
                    Button("Sign Out") { signOut() }
                }
                if let lastFetched {
                    Text("Last successful refresh \(lastFetched.formatted(date: .omitted, time: .shortened))")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if let evaluated = alerts.compactMap(\.last_eval_ms).max(), evaluated > 0 {
                    let date = Date(timeIntervalSince1970: evaluated / 1000)
                    Text("Rules last evaluated \(date.formatted(date: .omitted, time: .shortened))")
                        .font(.caption)
                        .foregroundStyle(Date().timeIntervalSince(date) > 900 ? DashboardPalette.warning : .secondary)
                }
                if message != nil && alerts.isEmpty && !refreshing {
                    ContentUnavailableView("Alerts unavailable", systemImage: "exclamationmark.triangle")
                } else if refreshing && !loaded {
                    ProgressView("Loading alerts…")
                } else if loaded && alerts.isEmpty {
                    ContentUnavailableView("No S10 alert rules", systemImage: "bell.slash")
                } else if !alerts.isEmpty {
                    List(alerts) { alert in
                        HStack {
                            Image(systemName: alert.status == "firing" ? "bell.badge.fill" : "checkmark.circle")
                                .foregroundStyle(alert.status == "firing" ? DashboardPalette.warning : .secondary)
                            VStack(alignment: .leading) {
                                Text(alert.title.isEmpty ? alert.rule_id : alert.title).font(.headline)
                                Text(alert.tenant_id).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Text(alert.severity.capitalized)
                            Text(alert.status.capitalized)
                            Text(Date(timeIntervalSince1970: alert.since_ms / 1000), style: .relative)
                                .foregroundStyle(.secondary)
                        }
                    }
                }
            } else {
                Text("Connect to S10").font(.headline)
                TextField("Console URL", text: $address, prompt: Text("https://console.example.com"))
                    .disabled(signIn != nil)
                    .guardianField()
                if let device {
                    Text("Enter this code in Microsoft’s sign-in page.")
                    Text(device.userCode).font(.title.monospaced()).textSelection(.enabled)
                    Button("Open Microsoft Sign-In") { openURL(device.verificationUri) }
                }
                if signIn != nil {
                    Button("Cancel") { signIn?.cancel() }
                } else {
                    Button("Sign In with Microsoft") { beginSignIn() }
                        .disabled(address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            if let message { Text(message).foregroundStyle(.secondary) }
            Spacer(minLength: 0)
        }
        .padding()
        .onAppear {
            if address.isEmpty { address = savedAddress }
            if token == nil { token = (try? S10AlertsClient(address: savedAddress))?.savedToken() }
        }
        .onDisappear { signIn?.cancel() }
        .task(id: token) {
            guard let token else { return }
            while !Task.isCancelled && self.token == token {
                await refresh(token)
                try? await Task.sleep(for: .seconds(60))
            }
        }
    }

    private func beginSignIn() {
        message = nil
        signIn = Task {
            defer { device = nil; signIn = nil }
            do {
                let client = try S10AlertsClient(address: address)
                let code = try await client.startSignIn()
                guard code.verificationUri.scheme == "https" else { throw S10AlertsClient.Failure.signInFailed }
                try Task.checkCancellation()
                device = code
                let deadline = ContinuousClock.now + .seconds(900)
                while ContinuousClock.now < deadline {
                    try await Task.sleep(for: .seconds(5))
                    let result = try await client.pollSignIn(flowID: code.flowId)
                    try Task.checkCancellation()
                    if result.status == "pending" { continue }
                    guard result.status == "ok", let credential = result.token else {
                        throw S10AlertsClient.Failure.signInFailed
                    }
                    try client.saveToken(credential)
                    savedAddress = client.origin.absoluteString
                    token = credential
                    return
                }
                throw S10AlertsClient.Failure.signInFailed
            } catch {
                if !Task.isCancelled { message = error.localizedDescription }
            }
        }
    }

    private func refresh(_ credential: String) async {
        guard !refreshing else { return }
        refreshing = true
        defer { refreshing = false }
        do {
            let feed = try await S10AlertsClient(address: savedAddress).fetchAlerts(token: credential)
            guard !Task.isCancelled, token == credential else { return }
            account = feed.name
            alerts = feed.alerts.sorted { a, b in
                if a.status != b.status { return a.status == "firing" }
                return a.since_ms > b.since_ms
            }
            lastFetched = Date()
            loaded = true
            message = nil
        } catch {
            guard !Task.isCancelled, token == credential else { return }
            if case S10AlertsClient.Failure.signInRequired = error {
                signOut()
                if token == nil { message = error.localizedDescription }
            } else {
                message = error.localizedDescription
            }
        }
    }

    private func signOut() {
        do {
            try S10AlertsClient(address: savedAddress).removeToken()
            token = nil
            account = nil
            alerts = []
            lastFetched = nil
            loaded = false
            message = nil
        } catch {
            message = error.localizedDescription
        }
    }
}
