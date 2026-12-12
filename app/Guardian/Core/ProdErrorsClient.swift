import Foundation

/// One error group from the s10 console's Guardian feed (`GET /api/guardian/prod-errors`).
struct ProdError: Codable, Identifiable, Equatable {
    let tenant: String
    let fingerprint: String
    let title: String
    let severity: String
    let count: Int
    let affectedUsers: Int
    let firstSeenMs: Int64
    let lastSeenMs: Int64
    let regressed: Bool
    let url: String

    var id: String { "\(tenant)/\(fingerprint)" }
    var lastSeen: Date { Date(timeIntervalSince1970: TimeInterval(lastSeenMs) / 1000) }
    var firstSeen: Date { Date(timeIntervalSince1970: TimeInterval(firstSeenMs) / 1000) }
}

struct ProdErrorsFeed: Codable, Equatable {
    let generatedAtMs: Int64
    let windowMs: Int64
    let consoleUrl: String
    let tenantsChecked: Int
    let tenantFailures: [String]
    let errors: [ProdError]
    let environmentScope: String?
    let tenantsSucceeded: Int?
    let hasMore: Bool?

    var successfulTenants: Int { tenantsSucceeded ?? max(0, tenantsChecked - tenantFailures.count) }

    static func decode(_ data: Data) throws -> ProdErrorsFeed {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(ProdErrorsFeed.self, from: data)
    }
}

/// Reads live prod errors from the s10 console. The console URL is kept in
/// UserDefaults; the feed token is kept in the login Keychain, never on disk in
/// plain text. Polls only while the Prod errors tab is on screen.
@MainActor
final class ProdErrorsClient: ObservableObject {
    static let shared = ProdErrorsClient()

    enum Status: Equatable {
        case notConfigured
        case loading
        case ok
        case failed(String)
    }

    static let pollSeconds: TimeInterval = 60
    private static let urlKey = "s10ConsoleURL"
    private static let keychainService = "com.guardian.s10-console"

    @Published private(set) var feed: ProdErrorsFeed?
    @Published private(set) var status: Status = .notConfigured
    @Published private(set) var lastFetched: Date?
    @Published var windowMinutes: Int = 60 {
        didSet {
            guard oldValue != windowMinutes else { return }
            resetRequest()
            refresh()
        }
    }

    @Published private(set) var consoleURL: String
    private var timer: Timer?
    private var inFlight: Task<Void, Never>?

    init() {
        consoleURL = UserDefaults.standard.string(forKey: Self.urlKey) ?? ""
        status = isConfigured ? .loading : .notConfigured
    }

    private var connection: S10AlertsClient? {
        try? S10AlertsClient(address: consoleURL, credentialService: Self.keychainService)
    }

    var isConfigured: Bool { hasToken }
    var hasToken: Bool { connection?.savedToken() != nil }

    func configure(consoleURL raw: String, token: String) throws {
        let next = try S10AlertsClient(address: raw, credentialService: Self.keychainService)
        let credential = token.trimmingCharacters(in: .whitespacesAndNewlines)
        if credential.isEmpty {
            guard next.origin == connection?.origin, next.savedToken() != nil else {
                throw ConnectionError.tokenRequired
            }
        } else {
            try next.saveToken(credential)
        }
        resetRequest()
        consoleURL = next.origin.absoluteString
        UserDefaults.standard.set(consoleURL, forKey: Self.urlKey)
        startPolling()
    }

    func disconnect() throws {
        try connection?.removeToken()
        stopPolling()
        resetRequest()
        consoleURL = ""
        UserDefaults.standard.removeObject(forKey: Self.urlKey)
        status = .notConfigured
    }

    private func resetRequest() {
        inFlight?.cancel()
        inFlight = nil
        feed = nil
        lastFetched = nil
    }

    enum ConnectionError: LocalizedError {
        case tokenRequired
        var errorDescription: String? { "Enter a feed token for this console." }
    }

    func startPolling() {
        refresh()
        guard isConfigured, timer == nil else { return }
        let t = Timer(timeInterval: Self.pollSeconds, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
        RunLoop.main.add(t, forMode: .common)
        timer = t
    }

    func stopPolling() {
        timer?.invalidate()
        timer = nil
        inFlight?.cancel()
        inFlight = nil
    }

    func refresh() {
        guard inFlight == nil else { return }
        guard let connection, let token = connection.savedToken() else {
            status = .notConfigured
            return
        }
        guard var components = URLComponents(
            url: connection.origin.appending(path: "api/guardian/prod-errors"),
            resolvingAgainstBaseURL: false
        ) else { return }
        components.queryItems = [URLQueryItem(name: "window_min", value: String(windowMinutes))]
        guard let url = components.url else { return }

        if feed == nil {
            status = .loading
        } else if let lastFetched, Date().timeIntervalSince(lastFetched) > 180 {
            status = .failed("Refreshing stale production results…")
        }
        var request = URLRequest(url: url, timeoutInterval: 30)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        inFlight = Task { [weak self] in
            defer {
                if !Task.isCancelled { self?.inFlight = nil }
            }
            do {
                let (data, response) = try await S10AlertsClient.session.data(for: request)
                let code = (response as? HTTPURLResponse)?.statusCode ?? 0
                guard let self, !Task.isCancelled else { return }
                switch code {
                case 200:
                    let decoded = try ProdErrorsFeed.decode(data)
                    guard decoded.environmentScope == "production" else {
                        self.status = .failed("This console does not advertise production filtering. Update the S10 console and query service.")
                        return
                    }
                    self.feed = decoded
                    let age = Date().timeIntervalSince1970 - Double(decoded.generatedAtMs) / 1000
                    if !(-60...180).contains(age) {
                        self.status = .failed("The production feed returned stale results.")
                        return
                    }
                    if decoded.tenantsChecked > 0 && decoded.successfulTenants == 0 {
                        self.status = .failed("No tenant checks succeeded.")
                        return
                    }
                    self.lastFetched = Date()
                    self.status = .ok
                case 401:
                    self.status = .failed("The console rejected the token.")
                case 404:
                    self.status = .failed("The production feed is unavailable on this console.")
                default:
                    self.status = .failed("The console answered HTTP \(code).")
                }
            } catch is CancellationError {
            } catch {
                guard let self, !Task.isCancelled else { return }
                if (error as? URLError)?.code == .cancelled { return }
                self.status = .failed(error.localizedDescription)
            }
        }
    }
}
