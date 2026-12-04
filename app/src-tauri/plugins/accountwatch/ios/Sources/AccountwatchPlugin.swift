// "Check account connections" on iOS (best effort; the website also pushes its
// alerts through APNs to a signed build that registered, bots.app_push): the
// watched accounts (addresses and their last seen state; never a key) are kept
// in the app's user defaults; a BGAppRefreshTask reads each account's code when
// iOS lets it run, and an account that was delegated to one of the reviewed
// Diamonds and no longer is gets one local notification. Tapping it opens the
// website's dashboard. The app reads and writes the same list from Rust, and
// checks again whenever it comes to the foreground.
import BackgroundTasks
import Foundation
import ObjectiveC
import SwiftRs
import Tauri
import UIKit
import UserNotifications
import WebKit

struct ConfigureArgs: Decodable {
  let rpc: String
  let ours: [String]
  let dashboard: String
  let agent: String?
}

struct SaveArgs: Decodable {
  let json: String
}

struct TextsArgs: Decodable {
  let title: String
  let body: String
  let topUpTitle: String?
  let topUpBody: String?
}

struct UrlArgs: Decodable {
  let url: String
}

/// The list, the configuration and the check, shared by the plugin and the background task.
enum AccountWatch {
  /// Listed in Info.plist (BGTaskSchedulerPermittedIdentifiers).
  static let task = "com.sivilization.anubisauto.signer.accountwatch"
  static let list = "anubisauto-signer.accountwatch.list"
  static let rpc = "anubisauto-signer.accountwatch.rpc"
  static let ours = "anubisauto-signer.accountwatch.ours"
  static let dashboard = "anubisauto-signer.accountwatch.dashboard"
  static let agent = "anubisauto-signer.accountwatch.agent"
  static let title = "anubisauto-signer.accountwatch.title"
  static let body = "anubisauto-signer.accountwatch.body"
  static let topUpTitle = "anubisauto-signer.accountwatch.topUpTitle"
  static let topUpBody = "anubisauto-signer.accountwatch.topUpBody"
  /// The auto top-up facet's `totalCap | sent` word in the account's storage (ERC-7201 slot + 3).
  static let topUpTotalsSlot = "0x9ceee37686bdbae6fdd07693bfd4ff3bee7d787f8fab3c3ef52998526c1da03"
  static let defaultTopUpTitle = "Auto top-up sent"
  static let defaultTopUpBody = "{amount} DAI moved from account {address} to its gas wallet."
  static let defaultTitle = "Anubis Automation stopped"
  static let defaultBody = "Another platform changed the connection of account {address}. Tap here to reconnect it."
  static let defaultDashboard = "https://anubis.sivilization.com/dashboard"
  private static let queue = DispatchQueue(label: "com.sivilization.anubisauto.accountwatch")
  private static var registered = false

  static var defaults: UserDefaults { UserDefaults.standard }
  /// The APNs token of this install (the website pushes its alerts to it, bots.app_push).
  static let pushToken = "anubisauto-signer.accountwatch.pushToken"
  private static var hooked = false

  /// Keep the APNs device token. iOS hands it to the app delegate only, and
  /// Tauri's delegate does not pass it on, so this adds
  /// application(_:didRegisterForRemoteNotificationsWithDeviceToken:) to the
  /// delegate's class (calling the one it had, if any). Main thread, once.
  static func catchPushToken() {
    guard !hooked, let delegate = UIApplication.shared.delegate else { return }
    hooked = true
    let owner: AnyClass = type(of: delegate)
    let selector = #selector(UIApplicationDelegate.application(_:didRegisterForRemoteNotificationsWithDeviceToken:))
    typealias Handler = @convention(c) (AnyObject, Selector, UIApplication, Data) -> Void
    let method = class_getInstanceMethod(owner, selector)
    let previous: Handler? = method.map { unsafeBitCast(method_getImplementation($0), to: Handler.self) }
    let block: @convention(block) (AnyObject, UIApplication, Data) -> Void = { this, application, token in
      defaults.set(token.map { String(format: "%02x", $0) }.joined(), forKey: pushToken)
      previous?(this, selector, application, token)
    }
    let implementation = imp_implementationWithBlock(block)
    if let method = method {
      method_setImplementation(method, implementation)
    } else {
      class_addMethod(owner, selector, implementation, "v@:@@")
    }
  }

  /// Ask APNs for a token once notifications are allowed (a signed build with
  /// the aps-environment entitlement gets one; others are refused quietly).
  static func registerForPush() {
    DispatchQueue.main.async {
      catchPushToken()
      UNUserNotificationCenter.current().getNotificationSettings { settings in
        guard settings.authorizationStatus == .authorized || settings.authorizationStatus == .provisional else { return }
        DispatchQueue.main.async { UIApplication.shared.registerForRemoteNotifications() }
      }
    }
  }

  // Before 0.8.1 this plugin was "walletwatch" ("wallet" was taken out of the
  // app's names): its keys and background task had that name. migrate() moves
  // the keys over once and cancels the old task; the old task stays permitted
  // (Info.plist) and registered, so a request 0.8.0 made ends quietly.
  // Remove once no 0.8.0 or older app is left.
  static let legacyTask = "com.sivilization.anubisauto.signer.walletwatch"
  static let legacyPrefix = "anubisauto-signer.walletwatch."
  static let keyPrefix = "anubisauto-signer.accountwatch."

  /// Move the pre-0.8.1 keys (a newer value is never replaced); true when something moved.
  static func migrate() -> Bool {
    var moved = false
    for name in ["list", "rpc", "ours", "dashboard", "agent", "title", "body"] {
      let old = legacyPrefix + name
      guard let value = defaults.object(forKey: old) else { continue }
      if defaults.object(forKey: keyPrefix + name) == nil { defaults.set(value, forKey: keyPrefix + name) }
      defaults.removeObject(forKey: old)
      moved = true
    }
    if moved { BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: legacyTask) }
    return moved
  }

  static func parse(_ text: String?) -> [String: Any] {
    guard let data = (text ?? "").data(using: .utf8),
      let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    else { return [:] }
    return object
  }

  static func entries(_ list: [String: Any]) -> [[String: Any]] {
    return list["entries"] as? [[String: Any]] ?? []
  }

  static func active() -> Bool {
    let list = parse(defaults.string(forKey: AccountWatch.list))
    let enabled = list["enabled"] as? Bool ?? true
    return enabled && !entries(list).isEmpty && !(defaults.string(forKey: AccountWatch.rpc) ?? "").isEmpty
  }

  /// Register the background task's handler: must happen before the app
  /// finishes launching (the plugin is created while the app is built, before
  /// UIApplicationMain), and only once.
  static func register() {
    guard !registered else { return }
    registered = true
    _ = BGTaskScheduler.shared.register(forTaskWithIdentifier: task, using: nil) { task in
      guard let refresh = task as? BGAppRefreshTask else {
        task.setTaskCompleted(success: false)
        return
      }
      handle(refresh)
    }
    _ = BGTaskScheduler.shared.register(forTaskWithIdentifier: legacyTask, using: nil) { task in
      task.setTaskCompleted(success: true)
    }
    if migrate() { schedule() }
  }

  /// Ask iOS for the next background check (at the earliest in 15 minutes), or cancel it.
  static func schedule() {
    guard active() else {
      BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: task)
      return
    }
    let request = BGAppRefreshTaskRequest(identifier: task)
    request.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
    // Fails on the simulator and when background refresh is off: the app still checks in the foreground.
    try? BGTaskScheduler.shared.submit(request)
  }

  private static func handle(_ task: BGAppRefreshTask) {
    schedule()
    var finished = false
    let finish: (Bool) -> Void = { success in
      queue.async {
        if finished { return }
        finished = true
        task.setTaskCompleted(success: success)
      }
    }
    task.expirationHandler = { finish(false) }
    check { finish(true) }
  }

  /// Read each watched account's code. An account that was "ours" (delegated to a
  /// reviewed Diamond) and no longer is becomes "lost": one notification per
  /// change, never one per check. An account that cannot be read keeps its state.
  static func check(done: @escaping () -> Void) {
    let url = defaults.string(forKey: AccountWatch.rpc) ?? ""
    let connected = (defaults.string(forKey: AccountWatch.ours) ?? "").split(separator: ",").map { String($0) }
    let list = parse(defaults.string(forKey: AccountWatch.list))
    guard (list["enabled"] as? Bool ?? true), let endpoint = URL(string: url), !connected.isEmpty else {
      done()
      return
    }
    let addresses = entries(list).compactMap { $0["address"] as? String }
    var seen: [String: (String, String)] = [:]
    var sentNow: [String: Decimal] = [:]
    let group = DispatchGroup()
    for address in addresses {
      // The auto top-up's total sent, read from the account (never from the website).
      group.enter()
      rpc(endpoint, "eth_getStorageAt", [address, topUpTotalsSlot, "latest"]) { word in
        queue.async {
          if let word = word, let sent = sentOf(word) { sentNow[address.lowercased()] = sent }
          group.leave()
        }
      }
      group.enter()
      code(endpoint, address) { code in
        queue.async {
          if let code = code {
            var target = ""
            if code.hasPrefix("0xef0100") && code.count == 48 { target = "0x" + String(code.dropFirst(8)) }
            seen[address.lowercased()] = connected.contains(code) ? ("ours", "") : ("lost", target)
          }
          group.leave()
        }
      }
    }
    group.notify(queue: queue) {
      // The app may have changed the list meanwhile: apply the readings to the list as it is now.
      var now = parse(defaults.string(forKey: AccountWatch.list))
      var lost: [String] = []
      var topUps: [(String, Decimal)] = []
      var updated: [[String: Any]] = []
      for var entry in entries(now) {
        let address = entry["address"] as? String ?? ""
        if let sent = sentNow[address.lowercased()] {
          // The first reading only sets the baseline; a larger total later is a top-up.
          if let text = entry["topUpSent"] as? String, let before = Decimal(string: text), sent > before {
            topUps.append((address, sent - before))
          }
          entry["topUpSent"] = NSDecimalNumber(decimal: sent).stringValue
        }
        if let reading = seen[address.lowercased()] {
          if reading.0 == "lost" && (entry["state"] as? String) == "ours" { lost.append(address) }
          entry["state"] = reading.0
          entry["target"] = reading.1
          entry["checked"] = Int(Date().timeIntervalSince1970)
        }
        updated.append(entry)
      }
      now["entries"] = updated
      if let data = try? JSONSerialization.data(withJSONObject: now), let text = String(data: data, encoding: .utf8) {
        defaults.set(text, forKey: AccountWatch.list)
      }
      for address in lost { notify(address) }
      for (address, amount) in topUps { notifyTopUp(address, amount) }
      done()
    }
  }

  /// DAI (wei) sent in all: the high 128 bits of the totals word, as a Decimal (38 digits).
  static func sentOf(_ word: String) -> Decimal? {
    var hex = word.lowercased()
    if hex.hasPrefix("0x") { hex.removeFirst(2) }
    hex = String(repeating: "0", count: max(0, 64 - hex.count)) + hex
    var value = Decimal(0)
    for character in hex.prefix(32) {
      guard let digit = character.hexDigitValue else { return nil }
      value = value * 16 + Decimal(digit)
    }
    return value
  }

  /// One local notification per auto top-up; tapping it opens the dashboard.
  static func notifyTopUp(_ address: String, _ amount: Decimal) {
    let short = address.count > 12 ? String(address.prefix(6)) + "…" + String(address.suffix(4)) : address
    let dai = NSDecimalNumber(decimal: amount / Decimal(sign: .plus, exponent: 18, significand: 1)).stringValue
    let content = UNMutableNotificationContent()
    let title = defaults.string(forKey: AccountWatch.topUpTitle) ?? ""
    let body = defaults.string(forKey: AccountWatch.topUpBody) ?? ""
    content.title = title.isEmpty ? defaultTopUpTitle : title
    content.body = (body.isEmpty ? defaultTopUpBody : body)
      .replacingOccurrences(of: "{address}", with: short)
      .replacingOccurrences(of: "{amount}", with: dai)
    content.sound = .default
    content.userInfo = ["url": defaults.string(forKey: AccountWatch.dashboard) ?? defaultDashboard]
    let identifier = "topup-" + address.lowercased() + "-" + NSDecimalNumber(decimal: amount).stringValue
    UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: identifier, content: content, trigger: nil), withCompletionHandler: nil)
  }

  private static func code(_ endpoint: URL, _ address: String, _ done: @escaping (String?) -> Void) {
    rpc(endpoint, "eth_getCode", [address, "latest"], done)
  }

  private static func rpc(_ endpoint: URL, _ method: String, _ params: [String], _ done: @escaping (String?) -> Void) {
    var request = URLRequest(url: endpoint, timeoutInterval: 20)
    request.httpMethod = "POST"
    request.setValue("application/json", forHTTPHeaderField: "Content-Type")
    request.setValue("application/json", forHTTPHeaderField: "Accept")
    if let value = defaults.string(forKey: AccountWatch.agent), !value.isEmpty {
      request.setValue(value, forHTTPHeaderField: "User-Agent")
    }
    let body: [String: Any] = ["jsonrpc": "2.0", "id": 1, "method": method, "params": params]
    request.httpBody = try? JSONSerialization.data(withJSONObject: body)
    URLSession.shared.dataTask(with: request) { data, response, error in
      guard error == nil, (response as? HTTPURLResponse)?.statusCode == 200, let data = data,
        let answer = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
        answer["error"] == nil, let result = answer["result"] as? String
      else {
        done(nil)
        return
      }
      done(result.lowercased())
    }.resume()
  }

  /// One local notification for an account another platform took; tapping it opens the dashboard.
  static func notify(_ address: String) {
    let short = address.count > 12 ? String(address.prefix(6)) + "…" + String(address.suffix(4)) : address
    let content = UNMutableNotificationContent()
    content.title = defaults.string(forKey: AccountWatch.title) ?? defaultTitle
    content.body = (defaults.string(forKey: AccountWatch.body) ?? defaultBody).replacingOccurrences(of: "{address}", with: short)
    content.sound = .default
    content.userInfo = ["url": defaults.string(forKey: AccountWatch.dashboard) ?? defaultDashboard]
    let request = UNNotificationRequest(identifier: "accountwatch-" + address.lowercased(), content: content, trigger: nil)
    UNUserNotificationCenter.current().add(request, withCompletionHandler: nil)
  }
}

class AccountwatchPlugin: Plugin, UNUserNotificationCenterDelegate {
  override init() {
    super.init()
    AccountWatch.register()
    UNUserNotificationCenter.current().delegate = self
    // Ask for the next background check whenever the app goes to the background.
    NotificationCenter.default.addObserver(
      forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: nil
    ) { _ in AccountWatch.schedule() }
  }

  // After launch (the app delegate exists): catch the APNs token.
  @objc public override func load(webview: WKWebView) {
    super.load(webview: webview)
    AccountWatch.registerForPush()
  }

  /// This install's APNs token, or none yet (it is asked for again).
  @objc public func pushToken(_ invoke: Invoke) {
    let stored = AccountWatch.defaults.string(forKey: AccountWatch.pushToken)
    AccountWatch.registerForPush()
    invoke.resolve(["platform": "ios", "token": stored as Any])
  }

  @objc public func configure(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(ConfigureArgs.self)
    let defaults = AccountWatch.defaults
    defaults.set(args.rpc, forKey: AccountWatch.rpc)
    defaults.set(args.ours.map { $0.lowercased() }.joined(separator: ","), forKey: AccountWatch.ours)
    defaults.set(args.dashboard, forKey: AccountWatch.dashboard)
    defaults.set(args.agent ?? "", forKey: AccountWatch.agent)
    AccountWatch.schedule()
    invoke.resolve()
  }

  @objc public func load(_ invoke: Invoke) {
    invoke.resolve(["json": AccountWatch.defaults.string(forKey: AccountWatch.list) ?? ""])
  }

  @objc public func save(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(SaveArgs.self)
    AccountWatch.defaults.set(args.json, forKey: AccountWatch.list)
    AccountWatch.schedule()
    invoke.resolve()
  }

  @objc public func setTexts(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(TextsArgs.self)
    AccountWatch.defaults.set(args.title, forKey: AccountWatch.title)
    AccountWatch.defaults.set(args.body, forKey: AccountWatch.body)
    if let title = args.topUpTitle, !title.isEmpty { AccountWatch.defaults.set(title, forKey: AccountWatch.topUpTitle) }
    if let body = args.topUpBody, !body.isEmpty { AccountWatch.defaults.set(body, forKey: AccountWatch.topUpBody) }
    invoke.resolve()
  }

  @objc public func requestPermission(_ invoke: Invoke) {
    UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { granted, _ in
      if granted { AccountWatch.registerForPush() }
      invoke.resolve(["granted": granted])
    }
  }

  @objc public func openUrl(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(UrlArgs.self)
    guard let url = URL(string: args.url) else {
      invoke.reject("Not a web address.")
      return
    }
    DispatchQueue.main.async {
      UIApplication.shared.open(url)
      invoke.resolve()
    }
  }

  // Tapping the notification opens the website's dashboard.
  func userNotificationCenter(
    _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
    withCompletionHandler completionHandler: @escaping () -> Void
  ) {
    let text = response.notification.request.content.userInfo["url"] as? String ?? AccountWatch.defaultDashboard
    if let url = URL(string: text) {
      DispatchQueue.main.async { UIApplication.shared.open(url) }
    }
    completionHandler()
  }

  // Shown even while the app is open (it also shows its own notice then).
  func userNotificationCenter(
    _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
    withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
  ) {
    if #available(iOS 14.0, *) {
      completionHandler([.banner, .list, .sound])
    } else {
      completionHandler([.alert, .sound])
    }
  }
}

@_cdecl("init_plugin_accountwatch")
func initPlugin() -> Plugin {
  return AccountwatchPlugin()
}
