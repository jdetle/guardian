import Foundation
import XCTest
@testable import Guardian

final class DashboardStateTests: XCTestCase {
    func testSharedCopiesRankBelowSmallerPrivateBuilds() throws {
        let list = try JSONDecoder().decode([DiskTarget].self, from: Data("""
        [{"path":"/clone","bytes":900000000,"freed_bytes":0},
         {"path":"/build","bytes":50000000,"freed_bytes":50000000,"complete":false}]
        """.utf8))
        let ranked = DiskTarget.rankedForCleanup(list)
        XCTAssertEqual(ranked.map(\.path), ["/build", "/clone"])
        XCTAssertEqual(ranked.first?.sizeText, "48 MB+")
        XCTAssertNotNil(ranked.last?.sharedText)
    }

    func testDiskEscalationAndRearm() {
        var alerts = DiskAlerts()
        XCTAssertTrue(alerts.crossed(free: 12))
        XCTAssertFalse(alerts.crossed(free: 15.1))
        XCTAssertFalse(alerts.crossed(free: 14))
        XCTAssertTrue(alerts.crossed(free: 4))
        XCTAssertTrue(alerts.crossed(free: 0.9))
        XCTAssertFalse(alerts.crossed(free: 18))
        XCTAssertTrue(alerts.crossed(free: 14))
    }

    func testDockerAvailabilityAcrossDaemonVersions() throws {
        func decode(_ json: String) throws -> DockerState {
            try JSONDecoder().decode(DockerState.self, from: Data(json.utf8))
        }
        XCTAssertEqual(try decode(#"{"available":false,"warning":"Check Docker"}"#).warning, "Check Docker")
        XCTAssertFalse(try decode(#"{"available":false,"running_containers":0}"#).available)
        XCTAssertTrue(try decode(#"{"available":true,"running_containers":0}"#).available)
        XCTAssertTrue(try decode(#"{"running_containers":1}"#).available)
    }

    func testConsoleOriginCanonicalization() throws {
        let origin = try S10AlertsClient(address: " https://EXAMPLE.test:443/ ").origin
        XCTAssertEqual(origin.absoluteString, "https://example.test")
        XCTAssertNotEqual(try S10AlertsClient(address: "https://example.test:444").origin, origin)
        XCTAssertThrowsError(try S10AlertsClient(address: "https://example.test/?x=1"))
        XCTAssertThrowsError(try S10AlertsClient(address: "http://example.test"))
    }

    func testLegacyFeedReportsFailedCoverage() throws {
        let data = Data("""
        {"generated_at_ms":1000,"window_ms":60000,"console_url":"https://console.test",
         "tenants_checked":2,"tenant_failures":["a","b"],"errors":[]}
        """.utf8)
        let feed = try ProdErrorsFeed.decode(data)
        XCTAssertEqual(feed.successfulTenants, 0)
        XCTAssertNil(feed.hasMore)
    }

    func testUnusedThingsAreSuggestionsAndNothingElseIs() throws {
        func target(_ kind: String) throws -> DiskTarget {
            try JSONDecoder().decode(DiskTarget.self, from: Data("""
            {"path":"/x","kind":"\(kind)","safety":"review","age_days":40,"note":"your call"}
            """.utf8))
        }
        for kind in ["app", "appdata", "file"] {
            XCTAssertTrue(try target(kind).isSuggestion, kind)
            XCTAssertEqual(try target(kind).detailText, "no sign of use for 40 days; your call")
        }
        for kind in ["cache", "build", "worktree", "temp"] {
            XCTAssertFalse(try target(kind).isSuggestion, kind)
        }
    }

    func testLargestFirstKeepsArrivalOrderForEqualSizes() {
        let rows: [(name: String, shown: UInt64, whole: UInt64)] = [
            ("small", 65, 65), ("big", 6000, 6000), ("tie-a", 3400, 10), ("tie-b", 3400, 10),
            ("tie-larger", 3400, 20),
        ]
        XCTAssertEqual(
            rows.largestFirst { ($0.shown, $0.whole) }.map(\.name),
            ["big", "tie-larger", "tie-a", "tie-b", "small"]
        )
    }

    func testABundleWithNothingSafeInItTicksAllOfIt() throws {
        let bundle = { (safe: String) in
            try JSONDecoder().decode(DiskBundle.self, from: Data("""
            {"name":"~/app","freed_bytes":30,"deletable_freed_bytes":10,"delete_paths":[\(safe)],
             "members":[{"path":"/h/wt"},{"path":"/h/wt/target"},{"path":"/h/b"}]}
            """.utf8))
        }
        let safe = try bundle("\"/h/b\"")
        XCTAssertEqual(safe.tickPaths, ["/h/b"])
        XCTAssertEqual(safe.tickFreedBytes, 10)
        let none = try bundle("")
        XCTAssertEqual(none.tickPaths, ["/h/wt", "/h/b"])
        XCTAssertEqual(none.tickFreedBytes, 30)
    }

    func testDeletePlanDecodesBothOutcomes() throws {
        let plans = try JSONDecoder().decode([DeletePlan].self, from: Data("""
        [{"path":"/a","ok":true,"needs_force":true,"loses":["x"],"id":"1"},{"path":"/b","ok":false,"error":"no"}]
        """.utf8))
        XCTAssertEqual(plans[0].needsForce, true)
        XCTAssertEqual(plans[0].loses, ["x"])
        XCTAssertEqual(plans[1].error, "no")
    }

    func testHistorySplitsAtMissingSamples() {
        let points = [0.0, 10.0, 3600.0].map { instant in
            HistoryPoint(date: Date(timeIntervalSince1970: instant), cpuPercent: 10,
                         memoryAvailableGb: 2, swapUsedPercent: 0, pressure: .clear)
        }
        XCTAssertEqual(HistoryChart.runs(points, maxGap: 20).map(\.run), [0, 0, 1])
    }
}
