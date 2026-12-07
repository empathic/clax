import Cocoa
import FlutterMacOS

@main
class AppDelegate: FlutterAppDelegate {
  private var bundles: FlutterMethodChannel?
  /// Files and links opened before Dart asked for them with `initial`, as
  /// {path} or {url}.
  private var pendingBundles: [[String: String]] = []
  private var bundlesReady = false

  private var intents: FlutterMethodChannel?
  private var pendingIntents: [String] = []
  private var intentsReady = false

  private var shortcuts: FlutterMethodChannel?
  private var shortcutApps: [(id: String, title: String, starred: Bool)] = []
  private static let maxDockApps = 8

  override func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
    return true
  }

  override func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool {
    return true
  }

  /// Clax › About Clax: the standard About panel, whose name, version and
  /// copyright are Info.plist's, with a haiku as its credits, a new one each
  /// time it opens.
  @IBAction func showAbout(_ sender: Any?) {
    NSApp.orderFrontStandardAboutPanel(options: [.credits: About.credits(seed: nil)])
  }

  /// Help › Clax Help: the documentation, in the person's browser.
  @IBAction func showClaxHelp(_ sender: Any?) {
    if let url = URL(string: "https://github.com/empathic/clax/tree/main/docs") {
      NSWorkspace.shared.open(url)
    }
  }

  override func applicationWillFinishLaunching(_ notification: Notification) {
    super.applicationWillFinishLaunching(notification)
    installBundles()
    installIntents()
    installShortcuts()
    installMenus()
    ClaxEngine.windows.open = { [weak self] kind in self?.openWindow(kind) ?? false }
  }

  /// The Settings and Inbox windows while they are open, by kind.
  private var further: [String: NSWindow] = [:]

  /// Makes and shows the window of [kind], a further view of the one
  /// engine that Dart draws by its kind (`ClaxViews`): `settings`, 600
  /// points wide, whose height Dart fits to each tab and whose toolbar is
  /// its tabs; or `inbox`, 900×640 at first, resizable, its frame kept as
  /// "ClaxInbox". When the window closes its view is let go of. False for
  /// another kind.
  private func openWindow(_ kind: String) -> Bool {
    let settings = kind == "settings"
    guard settings || kind == "inbox" else { return false }
    let controller = FlutterViewController(
      engine: ClaxEngine.shared, nibName: nil, bundle: nil)
    controller.backgroundColor = SidebarView.background
    let size = settings ? NSSize(width: 600, height: 420) : NSSize(width: 900, height: 640)
    let style: NSWindow.StyleMask =
      settings
      ? [.titled, .closable]
      : [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
    let window = NSWindow(
      contentRect: NSRect(origin: .zero, size: size), styleMask: style, backing: .buffered,
      defer: false)
    window.isReleasedWhenClosed = false
    window.contentViewController = controller
    window.setContentSize(size)
    window.title = settings ? "Settings" : "Inbox"
    if !settings {
      window.titlebarAppearsTransparent = true
      window.contentMinSize = NSSize(width: 640, height: 420)
    }
    let view = controller.viewIdentifier
    ClaxEngine.toolbars.attach(window, view: view, preference: settings)
    ClaxEngine.windows.register(
      window, view: view, kind: kind, sidebar: nil,
      onClose: { [weak self, weak window] in
        ClaxEngine.toolbars.detach(view)
        self?.further[kind] = nil
        // After the close, so the engine lets go of the view once the
        // window is done with it.
        DispatchQueue.main.async { window?.contentViewController = nil }
      })
    further[kind] = window
    let name = settings ? "ClaxSettings" : "ClaxInbox"
    if !window.setFrameUsingName(name) { window.center() }
    window.setFrameAutosaveName(name)
    if settings { window.setContentSize(size) }
    window.makeKeyAndOrderFront(nil)
    return true
  }

  private var menuBridge: MenuBridge?
  private var editBridge: EditBridge?

  /// The menu bar's two bridges: Clax's own items over
  /// `dev.empathic.clax/menu` (`MenuBridge`, `MacMenu` in
  /// `lib/ui/shortcuts.dart`), and Edit's items for Flutter fields over
  /// `dev.empathic.clax/edit` (`EditBridge`, `MacEdit` in
  /// `lib/ui/app_menu.dart`).
  ///
  /// Both act on a window by its Flutter view: the menu bar on the main
  /// window's, also while Settings or the Inbox is in front, Edit on the
  /// key window's.
  private func installMenus() {
    guard menuBridge == nil, let menu = NSApp.mainMenu else { return }
    let messenger = ClaxEngine.shared.binaryMessenger
    let windows = ClaxEngine.windows
    let menuChannel = FlutterMethodChannel(name: "dev.empathic.clax/menu", binaryMessenger: messenger)
    let menus = MenuBridge(
      send: { menuChannel.invokeMethod($0, arguments: $1) },
      currentView: { windows.mainView })
    menuChannel.setMethodCallHandler { call, result in
      let known = menus.handle(
        call.method, call.arguments, reply: result,
        fail: { result(FlutterError(code: "bad_arguments", message: $0, details: nil)) })
      if !known { result(FlutterMethodNotImplemented) }
    }
    menus.install(in: menu)
    menuBridge = menus

    let editChannel = FlutterMethodChannel(name: "dev.empathic.clax/edit", binaryMessenger: messenger)
    let edits = EditBridge(
      send: { editChannel.invokeMethod($0, arguments: ["view": $1]) },
      flutterView: { windows.view(of: $0) })
    edits.install(in: menu)
    editBridge = edits
  }

  /// `.clax` files the person opens in Clax (Finder, a double click, Open
  /// With), `clax:` app shortcut URLs (`clax:open/<aid>`, `clax:new`,
  /// `clax:comment`), and `clax:` Get-in-Clax links go to Dart; any other URL
  /// goes to the plugins as before.
  override func application(_ application: NSApplication, open urls: [URL]) {
    var rest: [URL] = []
    for url in urls {
      if url.isFileURL && url.pathExtension.lowercased() == "clax" {
        openedBundle(["path": url.path])
      } else if let token = Self.shortcutToken(for: url) {
        bringMainForward()
        postIntent(token)
      } else if url.scheme?.lowercased() == "clax" {
        openedBundle(["url": url.absoluteString])
      } else {
        rest.append(url)
      }
    }
    if !rest.isEmpty { super.application(application, open: rest) }
  }

  /// Right-clicking the Dock icon shows "New App" and the top synced apps.
  override func applicationDockMenu(_ sender: NSApplication) -> NSMenu? {
    let menu = NSMenu()
    let newItem = NSMenuItem(
      title: "New App", action: #selector(dockShortcut(_:)), keyEquivalent: "")
    newItem.target = self
    newItem.representedObject = "new"
    menu.addItem(newItem)
    if !shortcutApps.isEmpty {
      menu.addItem(.separator())
      for app in shortcutApps {
        let item = NSMenuItem(
          title: app.title, action: #selector(dockShortcut(_:)), keyEquivalent: "")
        item.target = self
        item.representedObject = "open:\(app.id)"
        menu.addItem(item)
      }
    }
    return menu
  }

  @objc private func dockShortcut(_ sender: NSMenuItem) {
    guard let token = sender.representedObject as? String else { return }
    bringMainForward()
    postIntent(token)
  }

  private func bringMainForward() {
    ClaxEngine.windows.window(kind: "main")?.makeKeyAndOrderFront(nil)
    NSApp.activate(ignoringOtherApps: true)
  }

  /// The `dev.empathic.clax/intents` channel for `ChannelIntents` in
  /// `lib/platform/intents.dart`.
  private func installIntents() {
    guard intents == nil else { return }
    let channel = FlutterMethodChannel(
      name: "dev.empathic.clax/intents",
      binaryMessenger: ClaxEngine.shared.binaryMessenger)
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self, call.method == "initial" else {
        result(FlutterMethodNotImplemented)
        return
      }
      self.intentsReady = true
      result(self.pendingIntents)
      self.pendingIntents.removeAll()
    }
    intents = channel
  }

  private func postIntent(_ token: String) {
    installIntents()
    if intentsReady, let channel = intents {
      channel.invokeMethod("intent", arguments: token)
    } else {
      pendingIntents.append(token)
    }
  }

  /// The `dev.empathic.clax/shortcuts` channel for `ChannelAppShortcuts` in
  /// `lib/platform/app_shortcuts.dart`. Keeps the top synced apps for the Dock
  /// menu.
  private func installShortcuts() {
    guard shortcuts == nil else { return }
    let channel = FlutterMethodChannel(
      name: "dev.empathic.clax/shortcuts",
      binaryMessenger: ClaxEngine.shared.binaryMessenger)
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self else {
        result(nil)
        return
      }
      switch call.method {
      case "sync":
        let rawApps = (call.arguments as? [String: Any])?["apps"] as? [[String: Any]] ?? []
        var seen = Set<String>()
        var next: [(id: String, title: String, starred: Bool)] = []
        for raw in rawApps {
          guard let id = raw["id"] as? String, Self.isArtifactId(id), seen.insert(id).inserted
          else { continue }
          let rawTitle = (raw["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
          let title = (rawTitle?.isEmpty == false) ? rawTitle! : "Untitled app"
          let starred = raw["starred"] as? Bool ?? false
          next.append((id: id, title: title, starred: starred))
          if next.count >= Self.maxDockApps { break }
        }
        self.shortcutApps = next
        result(nil)
      case "canPin":
        result(false)
      case "pin":
        result(false)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
    shortcuts = channel
  }

  private static func isArtifactId(_ value: String) -> Bool {
    let bytes = Array(value.utf8)
    guard bytes.count == 12 else { return false }
    return bytes.allSatisfy { b in
      (b >= 0x30 && b <= 0x39)
        || (b >= 0x61 && b <= 0x68)
        || b == 0x6a || b == 0x6b
        || b == 0x6d || b == 0x6e
        || (b >= 0x70 && b <= 0x74)
        || (b >= 0x76 && b <= 0x7a)
    }
  }

  /// Parses strict `clax:` shortcut URLs (`clax:open/<aid>`, `clax://open/<aid>`,
  /// `clax:new`, `clax://new`, `clax:comment`, `clax://comment`) into wire
  /// tokens; returns `nil` for `clax:get?url=...`, `clax:open?url=...`, or any
  /// malformed URL.
  private static func shortcutToken(for url: URL) -> String? {
    let raw = url.absoluteString
    guard raw.count >= 5, raw.prefix(5).lowercased() == "clax:" else { return nil }
    var rest = Substring(raw.dropFirst(5))
    if rest.contains("?") || rest.contains("#") || rest.contains("%") { return nil }
    if rest.hasPrefix("//") {
      rest = rest.dropFirst(2)
    }
    if rest.hasSuffix("/") {
      rest = rest.dropLast(1)
    }
    if rest == "new" { return "new" }
    if rest == "comment" { return "comment" }
    if rest.hasPrefix("open/") {
      let aid = String(rest.dropFirst(5))
      return isArtifactId(aid) ? "open:\(aid)" : nil
    }
    return nil
  }

  /// The `dev.empathic.clax/bundles` channel for `ChannelBundleIntake` in
  /// `lib/platform/bundle_intake.dart`. Dart's `initial` answers the files
  /// and links opened so far as a list of {path} or {url}; from then on
  /// each is sent as `opened` {path} or {url}. The paths are the person's
  /// own files, which the sandbox lets Clax read because the person opened
  /// them; a {url} is the link as macOS gave it, which Dart parses and
  /// drops when it does not accept it.
  private func installBundles() {
    guard bundles == nil else { return }
    let channel = FlutterMethodChannel(
      name: "dev.empathic.clax/bundles",
      binaryMessenger: ClaxEngine.shared.binaryMessenger)
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self, call.method == "initial" else {
        result(FlutterMethodNotImplemented)
        return
      }
      self.bundlesReady = true
      result(self.pendingBundles)
      self.pendingBundles.removeAll()
    }
    bundles = channel
  }

  private func openedBundle(_ event: [String: String]) {
    installBundles()
    if bundlesReady, let channel = bundles {
      channel.invokeMethod("opened", arguments: event)
    } else {
      pendingBundles.append(event)
    }
  }
}
