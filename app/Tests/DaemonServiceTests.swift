import XCTest
@testable import Guardian

final class DaemonServiceTests: XCTestCase {
    func testInstalledDaemonGetsACommandThatRunsFromAnyFolder() {
        let guidance = DaemonService.guidance(plistExists: true, binaryExists: true)
        XCTAssertTrue(guidance.canRestart)
        XCTAssertTrue(guidance.command.contains("launchctl load ~/Library/LaunchAgents/com.guardian.guardiand.plist"))
        XCTAssertFalse(guidance.command.contains("scripts/"))
        XCTAssertTrue(guidance.fallback?.contains("~/.guardian/guardiand.stderr.log") ?? false)
    }

    func testMissingDaemonPointsAtTheInstallScriptAndNamesWhatIsMissing() {
        let noBinary = DaemonService.guidance(plistExists: true, binaryExists: false)
        XCTAssertFalse(noBinary.canRestart)
        XCTAssertEqual(noBinary.command, "bash scripts/install.sh")
        XCTAssertTrue(noBinary.summary.contains("~/.guardian/guardiand is missing"))
        XCTAssertTrue(noBinary.summary.contains("clone of the Guardian repository"))

        let noJob = DaemonService.guidance(plistExists: false, binaryExists: true)
        XCTAssertFalse(noJob.canRestart)
        XCTAssertTrue(noJob.summary.contains("com.guardian.guardiand.plist is missing"))
    }
}
