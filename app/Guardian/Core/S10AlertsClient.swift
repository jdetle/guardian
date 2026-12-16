import Foundation
import Security

struct S10Alert: Decodable, Identifiable {
    let rule_id: String
    let tenant_id: String
    let title: String
    let severity: String
    let status: String
    let since_ms: Double
    let last_eval_ms: Double?

    var id: [String] { [tenant_id, rule_id] }
}

struct S10AlertsClient {
    struct DeviceCode: Decodable {
        let flowId: String
        let userCode: String
        let verificationUri: URL
    }

    struct SignInResult: Decodable {
        let status: String
        let token: String?
    }

    struct Feed: Decodable {
        let name: String
        let alerts: [S10Alert]
    }

    enum Failure: LocalizedError {
        case invalidURL, unavailable, signInRequired, signInFailed, keychain(OSStatus)

        var errorDescription: String? {
            switch self {
            case .invalidURL: return "Enter the HTTPS address of your S10 console."
            case .unavailable: return "Couldn’t reach S10. Check the console address and try again."
            case .signInRequired: return "Your S10 session expired. Sign in again."
            case .signInFailed: return "S10 sign-in didn’t finish. Try again with a new code."
            case .keychain(let status): return "Guardian couldn’t update your login Keychain (\(status))."
            }
        }
    }

    let origin: URL
    private let credentialService: String

    init(address: String, credentialService: String = "guardian.s10-alerts") throws {
        self.credentialService = credentialService
        let value = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard var parts = URLComponents(string: value),
              let host = parts.host?.lowercased(), !host.isEmpty,
              parts.user == nil, parts.password == nil, parts.query == nil, parts.fragment == nil,
              parts.path.isEmpty || parts.path == "/",
              parts.scheme?.lowercased() == "https" ||
                  (parts.scheme?.lowercased() == "http" && ["localhost", "127.0.0.1"].contains(host)) else {
            throw Failure.invalidURL
        }
        parts.host = host
        parts.scheme = parts.scheme?.lowercased()
        parts.path = ""
        if (parts.scheme == "https" && parts.port == 443) || (parts.scheme == "http" && parts.port == 80) {
            parts.port = nil
        }
        guard let url = parts.url else { throw Failure.invalidURL }
        origin = url
    }

    private var keychainQuery: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: credentialService,
            kSecAttrAccount as String: origin.absoluteString
        ]
    }

    func savedToken() -> String? {
        var query = keychainQuery
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    func saveToken(_ token: String) throws {
        let value = [kSecValueData as String: Data(token.utf8)]
        var status = SecItemUpdate(keychainQuery as CFDictionary, value as CFDictionary)
        if status == errSecItemNotFound {
            var item = keychainQuery.merging(value) { _, new in new }
            item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
            status = SecItemAdd(item as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw Failure.keychain(status) }
    }

    func removeToken() throws {
        let status = SecItemDelete(keychainQuery as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw Failure.keychain(status)
        }
    }

    func startSignIn() async throws -> DeviceCode {
        try await request("device", body: ["action": "start"])
    }

    func pollSignIn(flowID: String) async throws -> SignInResult {
        try await request("device", body: ["action": "poll", "flowId": flowID])
    }

    func fetchAlerts(token: String) async throws -> Feed {
        try await request("alerts", token: token)
    }

    private func request<T: Decodable>(
        _ path: String, body: [String: String]? = nil, token: String? = nil
    ) async throws -> T {
        let url = origin.appendingPathComponent("api/guardian").appendingPathComponent(path)
        var request = URLRequest(url: url, timeoutInterval: 30)
        if let body {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONEncoder().encode(body)
        }
        if let token {
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }

        let (data, response) = try await Self.session.data(for: request)
        guard let http = response as? HTTPURLResponse else { throw Failure.unavailable }
        if http.statusCode == 401 { throw Failure.signInRequired }
        guard http.statusCode == 200 else { throw Failure.unavailable }
        return try JSONDecoder().decode(T.self, from: data)
    }

    static let session = URLSession(configuration: .ephemeral, delegate: NoRedirects(), delegateQueue: nil)

    private final class NoRedirects: NSObject, URLSessionTaskDelegate {
        func urlSession(
            _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
        ) {
            completionHandler(nil)
        }
    }
}
