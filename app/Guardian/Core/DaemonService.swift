import AppKit
import Foundation
import SwiftUI

/// The guardiand launchd job: where it lives, how to restart it, and what to tell someone
/// when it has stopped reporting.
enum DaemonService {
    static let label = "com.guardian.guardiand"
    /// Shown to the user, so it keeps the `~`.
    static let plistDisplayPath = "~/Library/LaunchAgents/com.guardian.guardiand.plist"
    static let logDisplayPath = "~/.guardian/guardiand.stderr.log"

    /// Works from any directory, whether the job is loaded, crashed or was stopped.
    static let restartCommand =
        "launchctl unload \(plistDisplayPath) 2>/dev/null; launchctl load \(plistDisplayPath)"
    static let stopCommand = "launchctl unload \(plistDisplayPath) 2>/dev/null"
    /// Run from the clone of the Guardian repository; the app does not know where that is.
    static let installCommand = "bash scripts/install.sh"

    private static var home: URL { FileManager.default.homeDirectoryForCurrentUser }
    static var plistURL: URL { home.appendingPathComponent("Library/LaunchAgents/\(label).plist") }
    static var binaryURL: URL { home.appendingPathComponent(".guardian/guardiand") }
    static var logURL: URL { home.appendingPathComponent(".guardian/guardiand.stderr.log") }

    /// What to do about a daemon that is not reporting.
    struct Guidance: Equatable {
        /// False when the job or the binary is missing: only the install script can fix that.
        let canRestart: Bool
        /// One sentence on what to do first.
        let summary: String
        /// The Terminal command that does it.
        let command: String
        /// What to try when that does not work; nil when there is nothing further.
        let fallback: String?
    }

    static func guidance() -> Guidance {
        let files = FileManager.default
        return guidance(
            plistExists: files.fileExists(atPath: plistURL.path),
            binaryExists: files.fileExists(atPath: binaryURL.path)
        )
    }

    static func guidance(plistExists: Bool, binaryExists: Bool) -> Guidance {
        guard plistExists && binaryExists else {
            let missing = !binaryExists ? "~/.guardian/guardiand" : plistDisplayPath
            return Guidance(
                canRestart: false,
                summary: "guardiand is not installed (\(missing) is missing). "
                    + "In Terminal, cd to your clone of the Guardian repository and run:",
                command: installCommand,
                fallback: nil
            )
        }
        return Guidance(
            canRestart: true,
            summary: "Click Restart guardiand, or run this in Terminal from any folder. "
                + "Readings come back within about 15 seconds.",
            command: restartCommand,
            fallback: "Still offline after that? Read \(logDisplayPath) for the error, then reinstall: "
                + "cd to your clone of the Guardian repository and run \(installCommand)"
        )
    }

    @discardableResult
    static func restart() -> Bool { shell(restartCommand) }

    @discardableResult
    static func stop() -> Bool { shell(stopCommand) }

    static func openLog() { NSWorkspace.shared.open(logURL) }

    static func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    private static func shell(_ command: String) -> Bool {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/bash")
        process.arguments = ["-c", command]
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            process.waitUntilExit()
        } catch {
            return false
        }
        return process.terminationStatus == 0
    }
}

/// The restart steps for a daemon that is not reporting: a button, the command to copy, and
/// what to try next. Used by the menu bar panel and the dashboard.
struct DaemonRestartSteps: View {
    @State private var guidance = DaemonService.guidance()
    @State private var status: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(guidance.summary)
                .fixedSize(horizontal: false, vertical: true)
            Text(guidance.command)
                .font(.caption2.monospaced())
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                if guidance.canRestart {
                    Button("Restart guardiand") { restart() }
                }
                Button("Copy command") {
                    DaemonService.copy(guidance.command)
                    status = "Copied. Paste it into Terminal."
                }
                if guidance.canRestart {
                    Button("Open log") { DaemonService.openLog() }
                }
            }
            .controlSize(.small)
            if let status {
                Text(status).foregroundStyle(.secondary)
            }
            if let fallback = guidance.fallback {
                Text(fallback)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
        }
        .onAppear { guidance = DaemonService.guidance() }
    }

    private func restart() {
        status = DaemonService.restart()
            ? "Restart sent. This notice goes away once guardiand reports again."
            : "launchctl could not load \(DaemonService.plistDisplayPath)."
    }
}
