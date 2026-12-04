// "Check account connections" on iOS (best effort, no push server): the
// watched accounts (addresses and their last seen state; never a key) are kept
// in the app's user defaults; a BGAppRefreshTask reads each account's code when
// iOS lets it run, and an account that was delegated to one of the reviewed
// Diamonds and no longer is gets one local notification. Tapping it opens the
// website's dashboard. The app reads and writes the same list from Rust, and
// checks again whenever it comes to the foreground.
import BackgroundTasks
import Foundation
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
  static let defaultTitle = "Anubis Automation stopped"
  static let defaultBody = "Another platform changed the connection of account {address}. Tap here to reconnect it."
  static let defaultDashboard = "https://anubis.sivilization.com/dashboard"
  private static let queue = DispatchQueue(label: "com.sivilization.anubisauto.accountwatch")
  private static var registered = false

  static var defaults: UserDefaults { UserDefaults.standard }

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
    let group = DispatchGroup()
    for address in addresses {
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
      var updated: [[String: Any]] = []
      for var entry in entries(now) {
        let address = entry["address"] as? String ?? ""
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
      done()
    }
  }

  private static func code(_ endpoint: URL, _ address: String, _ done: @escaping (String?) -> Void) {
    var request = URLRequest(url: endpoint, timeoutInterval: 20)
    request.httpMethod = "POST"
    request.setValue("application/json", forHTTPHeaderField: "Content-Type")
    request.setValue("application/json", forHTTPHeaderField: "Accept")
    if let value = defaults.string(forKey: AccountWatch.agent), !value.isEmpty {
      request.setValue(value, forHTTPHeaderField: "User-Agent")
    }
    let body: [String: Any] = ["jsonrpc": "2.0", "id": 1, "method": "eth_getCode", "params": [address, "latest"]]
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
    invoke.resolve()
  }

  @objc public func requestPermission(_ invoke: Invoke) {
    UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { granted, _ in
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
