import SwiftUI

struct DockerView: View {
    @EnvironmentObject private var client: GuardianClient
    @State private var containers: [ContainerInfo] = []
    @State private var isRefreshing = false
    @State private var refreshError = false
    @State private var loaded = false
    @State private var pending: Set<String> = []
    @State private var failed: Set<String> = []

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text("Containers")
                    .font(.headline)
                Spacer()
                if loaded && !refreshError && !client.isStale && client.state.docker.available { dockerSummary }
                Button("Refresh") {
                    refreshContainers()
                }
                .disabled(isRefreshing)
                .keyboardShortcut("r")
            }
            .padding(.horizontal)
            .padding(.top)

            if let warning = client.state.docker.warning, !client.isStale {
                Label(warning, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
                    .padding(.horizontal)
            } else if refreshError {
                Label("Docker unavailable", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.secondary)
                    .padding(.horizontal)
            }
            if isRefreshing && !loaded {
                ProgressView("Loading containers…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if containers.isEmpty && loaded && !refreshError {
                VStack(spacing: 8) {
                    Image(systemName: "shippingbox")
                        .font(.largeTitle)
                        .foregroundStyle(.secondary)
                    Text("No Running Containers")
                        .font(.headline)
                    Text("Start Docker Compose to see container metrics here.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if !containers.isEmpty {
                Table(containers) {
                    TableColumn("Name") { container in
                        Text(container.name)
                            .font(.body.bold())
                    }
                    .width(min: 150, ideal: 200)

                    TableColumn("Status") { container in
                        HStack(spacing: 4) {
                            Rectangle()
                                .fill(container.state == "running" ? DashboardPalette.good : DashboardPalette.warning)
                                .frame(width: 6, height: 6)
                            Text(container.state.capitalized)
                                .font(.caption)
                        }
                    }
                    .width(min: 80, ideal: 100)

                    TableColumn("Actions") { container in
                        HStack(spacing: 4) {
                            if pending.contains(container.name) {
                                ProgressView().controlSize(.small)
                            } else if container.state == "running" {
                                Button(action: { setPaused(true, name: container.name) }) {
                                    Image(systemName: "pause.circle")
                                }
                                .buttonStyle(.borderless)
                                .accessibilityLabel("Pause \(container.name)")
                                .help("Pause container")
                            } else if container.state == "paused" {
                                Button(action: { setPaused(false, name: container.name) }) {
                                    Image(systemName: "play.circle")
                                }
                                .buttonStyle(.borderless)
                                .accessibilityLabel("Resume \(container.name)")
                                .help("Resume container")
                            }
                            if failed.contains(container.name) {
                                Image(systemName: "exclamationmark.triangle")
                                    .accessibilityLabel("Action failed for \(container.name)")
                            }
                        }
                    }
                    .width(min: 50, ideal: 60)
                }
            }
        }
        .onAppear { refreshContainers() }
    }

    private var dockerSummary: some View {
        HStack(spacing: 12) {
            Label("\(client.state.docker.runningContainers) running", systemImage: "shippingbox")
            Label(String(format: "CPU: %.1f%%", client.state.docker.totalCpuPercent), systemImage: "cpu")
            Label("\(client.state.docker.totalMemoryMb) MB", systemImage: "memorychip")
        }
        .font(.caption)
        .foregroundStyle(.secondary)
    }

    private func refreshContainers() {
        guard !isRefreshing else { return }
        isRefreshing = true
        DispatchQueue.global().async {
            let output = runDocker(["ps", "--format", "{{.Names}}\t{{.State}}"])
            let parsed = (output ?? "").split(separator: "\n").compactMap { line -> ContainerInfo? in
                let parts = line.split(separator: "\t", maxSplits: 2)
                guard parts.count >= 2 else { return nil }
                return ContainerInfo(
                    name: String(parts[0]),
                    state: String(parts[1])
                )
            }

            DispatchQueue.main.async {
                if output != nil { containers = parsed }
                loaded = output != nil
                refreshError = output == nil
                isRefreshing = false
            }
        }
    }

    private func setPaused(_ paused: Bool, name: String) {
        guard pending.insert(name).inserted else { return }
        failed.remove(name)
        DispatchQueue.global().async {
            let success = runDocker([paused ? "pause" : "unpause", "--", name]) != nil
            DispatchQueue.main.async {
                pending.remove(name)
                if !success { failed.insert(name) }
                refreshContainers()
            }
        }
    }

    private func runDocker(_ arguments: [String]) -> String? {
        let process = Process()
        let pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        process.arguments = ["docker"] + arguments
        var environment = ProcessInfo.processInfo.environment
        environment["PATH", default: "/usr/bin:/bin"] += ":/usr/local/bin:/opt/homebrew/bin"
        process.environment = environment
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            // Bound read-only refreshes if Docker Desktop stops responding.
            // Leave explicit pause/resume operations alone.
            if arguments.first == "ps" {
                DispatchQueue.global().asyncAfter(deadline: .now() + 5) {
                    if process.isRunning { process.terminate() }
                }
            }
            let output = pipe.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            return process.terminationStatus == 0 ? String(decoding: output, as: UTF8.self) : nil
        } catch {
            return nil
        }
    }

}

struct ContainerInfo: Identifiable {
    var id: String { name }
    let name: String
    let state: String
}
