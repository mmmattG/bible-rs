import Foundation
import Security

/// Device-local Keychain storage for user-entered API keys.
///
/// Uses the app's default Keychain access group without iCloud Keychain synchronisation
/// (`kSecAttrSynchronizable` is omitted), so no Keychain or iCloud entitlements are required
/// and personal Apple ID / SideStore signing continues to work.
enum Keychain {
    static let esvAPIKeyAccount = "esv-api-key"
    static let nltAPIKeyAccount = "nlt-api-key"
    static let apiBibleAPIKeyAccount = "api-bible-key"
    static let youVersionAPIKeyAccount = "youversion-api-key"
    private static let service = "dev.bible-rs.ios"

    static func account(for provider: OnlineProvider) -> String? {
        switch provider {
        case .esv: esvAPIKeyAccount
        case .nlt: nltAPIKeyAccount
        case .net: nil
        case .apiBible: apiBibleAPIKeyAccount
        case .youVersion: youVersionAPIKeyAccount
        }
    }

    enum KeychainError: LocalizedError {
        case unhandled(OSStatus)

        var errorDescription: String? {
            switch self {
            case .unhandled(let status):
                (SecCopyErrorMessageString(status, nil) as String?) ?? "Keychain error (\(status))"
            }
        }
    }

    static func load(account: String) -> String? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: kCFBooleanTrue as Any,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        guard status == errSecSuccess, let data = result as? Data,
            let raw = String(data: data, encoding: .utf8)
        else {
            return nil
        }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    static func save(_ value: String, account: String) throws {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            try delete(account: account)
            return
        }
        let data = Data(trimmed.utf8)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        var add = query
        add[kSecValueData as String] = data
        add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly

        let status = SecItemAdd(add as CFDictionary, nil)
        if status == errSecDuplicateItem {
            let update: [String: Any] = [
                kSecValueData as String: data,
                kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            ]
            let updated = SecItemUpdate(query as CFDictionary, update as CFDictionary)
            guard updated == errSecSuccess else { throw KeychainError.unhandled(updated) }
        } else if status != errSecSuccess {
            throw KeychainError.unhandled(status)
        }
    }

    static func delete(account: String) throws {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        let status = SecItemDelete(query as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw KeychainError.unhandled(status)
        }
    }
}
