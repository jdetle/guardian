import Foundation
import XCTest
@testable import Guardian

final class DashboardStateTests: XCTestCase {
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

    func testHistorySplitsAtMissingSamples() {
        let points = [0.0, 10.0, 3600.0].map { instant in
            HistoryPoint(date: Date(timeIntervalSince1970: instant), cpuPercent: 10,
                         memoryAvailableGb: 2, swapUsedPercent: 0, pressure: .clear)
        }
        XCTAssertEqual(HistoryChart.runs(points, maxGap: 20).map(\.run), [0, 0, 1])
    }
}
