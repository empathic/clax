import ClaxIntents
import Flutter
import Foundation
import UIKit

/// The iOS half of `dev.empathic.clax/intents` (`ChannelIntents`) and
/// `dev.empathic.clax/shortcuts` (`ChannelAppShortcuts`):
///
/// - Feeds App Intents (`ClaxIntents`), Home Screen Quick Actions
///   (`UIApplicationShortcutItem`), and `clax:` shortcut URLs into
///   `IntentInbox.shared`, buffering cold-start launches until Dart asks
///   `initial`, then pushing each warm-start event as `intent`.
/// - Syncs the person's apps to `ShortcutStore` (backing `ClaxAppEntity` in
///   Siri/Spotlight/Shortcuts), refreshes `ClaxShortcuts.updateAppShortcutParameters()`,
///   and updates dynamic Home Screen Quick Actions (`UIApplication.shared.shortcutItems`,
///   top 3 apps beside the static "New App" item in `Info.plist`).
///
/// Conforms to `FlutterSceneLifeCycleDelegate` (matching `BundleIntake.swift`)
/// to receive cold-start and warm-start quick actions and shortcut URLs without
/// overriding Objective-C `FlutterSceneDelegate` methods on `SceneDelegate`.
/// Everything here runs on the main thread.
final class IntentsChannel: NSObject, FlutterSceneLifeCycleDelegate {
  private static var shared: IntentsChannel?
  private static let maxDynamicQuickActions = 3

  private let intentsChannel: FlutterMethodChannel
  private let shortcutsChannel: FlutterMethodChannel

  private init(
    intentsChannel: FlutterMethodChannel,
    shortcutsChannel: FlutterMethodChannel
  ) {
    self.intentsChannel = intentsChannel
    self.shortcutsChannel = shortcutsChannel
  }

  static func install(_ registrar: FlutterPluginRegistrar) {
    let messenger = registrar.messenger()
    let intentsChannel = FlutterMethodChannel(
      name: "dev.empathic.clax/intents", binaryMessenger: messenger)
    let shortcutsChannel = FlutterMethodChannel(
      name: "dev.empathic.clax/shortcuts", binaryMessenger: messenger)
    let handler = IntentsChannel(
      intentsChannel: intentsChannel, shortcutsChannel: shortcutsChannel)
    shared = handler

    intentsChannel.setMethodCallHandler { call, result in
      guard call.method == "initial" else {
        result(FlutterMethodNotImplemented)
        return
      }
      MainActor.assumeIsolated {
        result(
          IntentInbox.shared.take { name in
            intentsChannel.invokeMethod("intent", arguments: name)
          })
      }
    }

    shortcutsChannel.setMethodCallHandler { [weak handler] call, result in
      guard let handler else {
        result(nil)
        return
      }
      switch call.method {
      case "sync":
        let rawApps = (call.arguments as? [String: Any])?["apps"] as? [[String: Any]] ?? []
        handler.sync(rawApps)
        result(nil)
      case "canPin":
        result(false)
      case "pin":
        result(false)
      default:
        result(FlutterMethodNotImplemented)
      }
    }

    registrar.addSceneDelegate(handler)
  }

  func scene(
    _ scene: UIScene, willConnectTo session: UISceneSession,
    options connectionOptions: UIScene.ConnectionOptions?
  ) -> Bool {
    guard let options = connectionOptions else { return false }
    var handled = false
    if let item = options.shortcutItem, take(shortcutItem: item) {
      handled = true
    }
    if take(urlContexts: options.urlContexts) {
      handled = true
    }
    return handled
  }

  func scene(_ scene: UIScene, openURLContexts URLContexts: Set<UIOpenURLContext>) -> Bool {
    take(urlContexts: URLContexts)
  }

  func windowScene(
    _ windowScene: UIWindowScene,
    performActionFor shortcutItem: UIApplicationShortcutItem,
    completionHandler: @escaping (Bool) -> Void
  ) -> Bool {
    let ok = take(shortcutItem: shortcutItem)
    if ok {
      completionHandler(true)
    }
    return ok
  }

  private func take(shortcutItem: UIApplicationShortcutItem) -> Bool {
    let artifactId = shortcutItem.userInfo?["artifact"] as? String
    guard let token = ShortcutLink.parse(shortcutType: shortcutItem.type, artifactId: artifactId)
    else { return false }
    MainActor.assumeIsolated {
      IntentInbox.shared.post(token)
    }
    return true
  }

  private func take(urlContexts: Set<UIOpenURLContext>) -> Bool {
    let tokens = urlContexts.compactMap { ShortcutLink.parse(url: $0.url) }
    guard !tokens.isEmpty else { return false }
    MainActor.assumeIsolated {
      for token in tokens {
        IntentInbox.shared.post(token)
      }
    }
    return true
  }

  private func sync(_ rawApps: [[String: Any]]) {
    var seen = Set<String>()
    var apps: [SyncedApp] = []
    apps.reserveCapacity(rawApps.count)
    for raw in rawApps {
      guard let id = raw["id"] as? String, ShortcutLink.isArtifactId(id), seen.insert(id).inserted
      else { continue }
      let rawTitle = (raw["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
      let title = (rawTitle?.isEmpty == false) ? rawTitle! : "Untitled app"
      let starred = raw["starred"] as? Bool ?? false
      apps.append(SyncedApp(id: id, title: title, starred: starred))
    }

    ShortcutStore.save(apps)
    ClaxShortcuts.updateAppShortcutParameters()

    let quickActions = apps.prefix(Self.maxDynamicQuickActions).map { app in
      UIApplicationShortcutItem(
        type: ShortcutLink.openShortcutType,
        localizedTitle: app.title,
        localizedSubtitle: app.starred ? "Starred" : nil,
        icon: UIApplicationShortcutIcon(
          systemImageName: app.starred ? "star.fill" : "app.fill"),
        userInfo: ["artifact": app.id as NSSecureCoding])
    }
    UIApplication.shared.shortcutItems = quickActions
  }
}
