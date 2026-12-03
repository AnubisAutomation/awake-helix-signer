// The remembered key's biometric seal on iOS: a Keychain item readable only
// after Face ID / Touch ID on this device (.biometryCurrentSet: no passcode
// fallback, invalidated when the enrolled faces or fingers change). The
// sealed secret is a random password the app made, never the private key.
// `confirm` is a plain Face ID / Touch ID check that confirms a signature
// instead of its typed word.
import Foundation
import LocalAuthentication
import Security
import SwiftRs
import Tauri
import UIKit
import WebKit

struct PromptArgs: Decodable {
  let title: String
  let subtitle: String?
  let cancel: String
}

struct SealArgs: Decodable {
  let secret: String
  let title: String
  let subtitle: String?
  let cancel: String
}

class KeyvaultPlugin: Plugin {
  private let service = "com.sivilization.anubisauto.signer.keyvault"
  private let account = "remembered-key"
  /// The enrolled biometrics when the secret was sealed (a change invalidates it).
  private let domainStateKey = "anubisauto-signer.keyvault.domain-state"

  private func baseQuery() -> [String: Any] {
    return [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service,
      kSecAttrAccount as String: account,
    ]
  }

  private func context(cancel: String) -> LAContext {
    let context = LAContext()
    context.localizedCancelTitle = cancel
    // No "Enter Passcode" button: biometrics only.
    context.localizedFallbackTitle = ""
    return context
  }

  @objc public func status(_ invoke: Invoke) {
    let context = LAContext()
    var error: NSError?
    let available = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
    let kind: String
    switch context.biometryType {
    case .faceID: kind = "face"
    case .touchID: kind = "fingerprint"
    default: kind = ""
    }
    invoke.resolve(["available": available, "kind": kind])
  }

  @objc public func seal(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(SealArgs.self)
    let context = self.context(cancel: args.cancel)
    var error: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error) else {
      invoke.reject("Biometrics are not available.", code: KeyvaultPlugin.code(error))
      return
    }
    var accessError: Unmanaged<CFError>?
    guard
      let access = SecAccessControlCreateWithFlags(
        nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .biometryCurrentSet, &accessError)
    else {
      invoke.reject("Could not create the Keychain access control.", code: "failed")
      return
    }
    context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: args.title) { ok, evaluateError in
      guard ok else {
        invoke.reject(evaluateError?.localizedDescription ?? "Cancelled.", code: KeyvaultPlugin.code(evaluateError))
        return
      }
      self.clearAll()
      var query = self.baseQuery()
      query[kSecValueData as String] = Data(args.secret.utf8)
      query[kSecAttrAccessControl as String] = access
      query[kSecUseAuthenticationContext as String] = context
      let status = SecItemAdd(query as CFDictionary, nil)
      guard status == errSecSuccess else {
        invoke.reject("Keychain error \(status).", code: "failed")
        return
      }
      UserDefaults.standard.set(context.evaluatedPolicyDomainState?.base64EncodedString(), forKey: self.domainStateKey)
      invoke.resolve()
    }
  }

  @objc public func unseal(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(PromptArgs.self)
    let context = self.context(cancel: args.cancel)
    context.localizedReason = args.title
    var error: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error) else {
      invoke.reject("Biometrics are not available.", code: KeyvaultPlugin.code(error))
      return
    }
    if let saved = UserDefaults.standard.string(forKey: domainStateKey),
      saved != context.evaluatedPolicyDomainState?.base64EncodedString()
    {
      clearAll()
      invoke.reject("Biometrics changed.", code: "invalidated")
      return
    }
    var query = baseQuery()
    query[kSecReturnData as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    query[kSecUseAuthenticationContext as String] = context
    DispatchQueue.global(qos: .userInitiated).async {
      var item: CFTypeRef?
      let status = SecItemCopyMatching(query as CFDictionary, &item)
      switch status {
      case errSecSuccess:
        guard let data = item as? Data, let secret = String(data: data, encoding: .utf8) else {
          invoke.reject("The Keychain item is unreadable.", code: "failed")
          return
        }
        invoke.resolve(["secret": secret])
      case errSecUserCanceled:
        invoke.reject("Cancelled.", code: "cancelled")
      case errSecItemNotFound:
        self.clearAll()
        invoke.reject("Nothing is sealed.", code: "invalidated")
      default:
        invoke.reject("Keychain error \(status).", code: "failed")
      }
    }
  }

  /// A biometric check only, nothing sealed or read: the owner confirms a signature (instead of typing its word).
  @objc public func confirm(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(PromptArgs.self)
    let context = self.context(cancel: args.cancel)
    var error: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error) else {
      invoke.reject("Biometrics are not available.", code: KeyvaultPlugin.code(error))
      return
    }
    let detail = args.subtitle ?? ""
    let reason = detail.isEmpty ? args.title : "\(args.title)\n\(detail)"
    context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: reason) { ok, evaluateError in
      guard ok else {
        invoke.reject(evaluateError?.localizedDescription ?? "Cancelled.", code: KeyvaultPlugin.code(evaluateError))
        return
      }
      invoke.resolve()
    }
  }

  @objc public func clear(_ invoke: Invoke) {
    clearAll()
    invoke.resolve()
  }

  private func clearAll() {
    SecItemDelete(baseQuery() as CFDictionary)
    UserDefaults.standard.removeObject(forKey: domainStateKey)
  }

  private static func code(_ error: Error?) -> String {
    guard let error = error as? LAError else { return "failed" }
    switch error.code {
    case .userCancel, .appCancel, .systemCancel, .userFallback: return "cancelled"
    case .biometryLockout: return "lockout"
    case .biometryNotAvailable, .biometryNotEnrolled, .passcodeNotSet: return "unavailable"
    default: return "failed"
    }
  }
}

@_cdecl("init_plugin_keyvault")
func initPlugin() -> Plugin {
  return KeyvaultPlugin()
}
