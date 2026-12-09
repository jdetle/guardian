import Foundation
import Security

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
    private static let keychainAccount = "guardian-feed-token"

    @Published private(set) var feed: ProdErrorsFeed?
    @Published private(set) var status: Status = .notConfigured
    @Published private(set) var lastFetched: Date?
    @Published var windowMinutes: Int = 60 {
        didSet { if oldValue != windowMinutes { refresh() } }
    }

    @Published private(set) var consoleURL: String
    private var timer: Timer?
    private var inFlight: Task<Void, Never>?

    init() {
        consoleURL = UserDefaults.standard.string(forKey: Self.urlKey) ?? ""
        status = isConfigured ? .loading : .notConfigured
    }

    var isConfigured: Bool { !consoleURL.isEmpty && Self.readToken() != nil }
    var hasToken: Bool { Self.readToken() != nil }

    /// Save the connection. An empty token keeps the stored one.
    func configure(consoleURL raw: String, token: String) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        consoleURL = trimmed.hasSuffix("/") ? String(trimmed.dropLast()) : trimmed
        UserDefaults.standard.set(consoleURL, forKey: Self.urlKey)
        let t = token.trimmingCharacters(in: .whitespacesAndNewlines)
        if !t.isEmpty { Self.writeToken(t) }
        feed = nil
        refresh()
    }

    func disconnect() {
        Self.deleteToken()
        feed = nil
        status = .notConfigured
    }

    func startPolling() {
        refresh()
        guard timer == nil else { return }
        let t = Timer(timeInterval: Self.pollSeconds, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
        RunLoop.main.add(t, forMode: .common)
        timer = t
    }

    func stopPolling() {
        timer?.invalidate()
        timer = nil
    }

    func refresh() {
        guard let token = Self.readToken(), !consoleURL.isEmpty else {
            status = .notConfigured
            return
        }
        guard var components = URLComponents(string: consoleURL + "/api/guardian/prod-errors"),
              components.scheme == "https" || components.host == "localhost" || components.host == "127.0.0.1"
        else {
            status = .failed("The console URL must start with https:// (or be localhost).")
            return
        }
        components.queryItems = [URLQueryItem(name: "window_min", value: String(windowMinutes))]
        guard let url = components.url else { return }

        inFlight?.cancel()
        if feed == nil { status = .loading }
        var request = URLRequest(url: url, timeoutInterval: 30)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        inFlight = Task { [weak self] in
            do {
                let (data, response) = try await URLSession.shared.data(for: request)
                let code = (response as? HTTPURLResponse)?.statusCode ?? 0
                guard let self, !Task.isCancelled else { return }
                switch code {
                case 200:
                    self.feed = try ProdErrorsFeed.decode(data)
                    self.lastFetched = Date()
                    self.status = .ok
                case 401:
                    self.status = .failed("The console rejected the token.")
                case 404:
                    self.status = .failed("The console has no Guardian feed. Set S10_CONSOLE_GUARDIAN_TOKEN on the console.")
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

    // MARK: Keychain

    private static func baseQuery() -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: keychainService,
            kSecAttrAccount as String: keychainAccount,
        ]
    }

    static func readToken() -> String? {
        var query = baseQuery()
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &out) == errSecSuccess,
              let data = out as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    private static func writeToken(_ token: String) {
        let data = Data(token.utf8)
        let status = SecItemUpdate(baseQuery() as CFDictionary, [kSecValueData as String: data] as CFDictionary)
        if status == errSecItemNotFound {
            var add = baseQuery()
            add[kSecValueData as String] = data
            add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            SecItemAdd(add as CFDictionary, nil)
        }
    }

    private static func deleteToken() {
        SecItemDelete(baseQuery() as CFDictionary)
    }
}
