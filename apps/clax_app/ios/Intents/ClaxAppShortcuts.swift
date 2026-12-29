import AppIntents
import Foundation

/// One local Clax app persisted for Siri, Spotlight, and Apple Shortcuts.
public struct SyncedApp: Codable, Hashable, Sendable {
  public let id: String
  public let title: String
  public let starred: Bool

  public init(id: String, title: String, starred: Bool) {
    self.id = id
    self.title = title
    self.starred = starred
  }
}

/// Persists the synced list of local Clax apps at
/// `<container>/Library/Application Support/shortcuts.json` using
/// `FileManager` and `Data` (never `NSUserDefaults`, preserving
/// `PrivacyInfo.xcprivacy` exact symbol parity).
public enum ShortcutStore {
  private static let fileName = "shortcuts.json"

  private static func fileURL() -> URL? {
    FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)
      .first?
      .appendingPathComponent(fileName, isDirectory: false)
  }

  public static func load() -> [SyncedApp] {
    guard let url = fileURL(),
      let data = try? Data(contentsOf: url),
      let apps = try? JSONDecoder().decode([SyncedApp].self, from: data)
    else { return [] }
    return apps.filter { ShortcutLink.isArtifactId($0.id) }
  }

  public static func save(_ apps: [SyncedApp]) {
    guard let url = fileURL() else { return }
    let valid = apps.filter { ShortcutLink.isArtifactId($0.id) }
    guard let data = try? JSONEncoder().encode(valid) else { return }
    let dir = url.deletingLastPathComponent()
    do {
      try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
      #if os(iOS)
        try data.write(
          to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
      #else
        try data.write(to: url, options: [.atomic])
      #endif
    } catch {
      // Best-effort: never fail the app if writing the shortcut index fails.
    }
  }
}

/// Strict parser for `clax:` app shortcut URLs and iOS Home Screen Quick
/// Action identifiers, matching Dart's `AppIntent.parse` and Android's
/// `IntentsChannel.shortcutFromUri`.
public enum ShortcutLink {
  public static let newShortcutType = "dev.empathic.clax.new"
  public static let commentShortcutType = "dev.empathic.clax.comment"
  public static let openShortcutType = "dev.empathic.clax.open"

  /// Whether [value] is a valid 12-character lowercase Crockford base32
  /// artifact ID.
  public static func isArtifactId(_ value: String) -> Bool {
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

  /// Parses a strict `clax:` shortcut URL into a wire token (`"new"`,
  /// `"comment"`, `"open:<aid>"`); returns `nil` for `clax:get?url=...`,
  /// `clax:open?url=...`, or any malformed/unexpected URL.
  public static func parse(url: URL) -> String? {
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

  public static func isShortcut(_ url: URL) -> Bool {
    parse(url: url) != nil
  }

  public static func parse(shortcutType: String, artifactId: String?) -> String? {
    switch shortcutType {
    case newShortcutType:
      return "new"
    case commentShortcutType:
      return "comment"
    case openShortcutType:
      guard let aid = artifactId, isArtifactId(aid) else { return nil }
      return "open:\(aid)"
    default:
      return nil
    }
  }
}

/// One of the person's local Clax apps, exposed to Siri, Spotlight, and Apple
/// Shortcuts.
public struct ClaxAppEntity: AppEntity, Sendable {
  public static let typeDisplayRepresentation: TypeDisplayRepresentation = "Clax App"
  public static let defaultQuery = ClaxAppQuery()

  public let id: String
  public let title: String
  public let starred: Bool

  public init(id: String, title: String, starred: Bool = false) {
    self.id = id
    self.title = title
    self.starred = starred
  }

  public var displayRepresentation: DisplayRepresentation {
    DisplayRepresentation(
      title: LocalizedStringResource(stringLiteral: title),
      subtitle: starred ? "Starred" : nil)
  }
}

public struct ClaxAppQuery: EntityStringQuery {
  public init() {}

  public func entities(for identifiers: [String]) async throws -> [ClaxAppEntity] {
    let byId = Dictionary(uniqueKeysWithValues: ShortcutStore.load().map { ($0.id, $0) })
    return identifiers.compactMap { id in
      byId[id].map { ClaxAppEntity(id: $0.id, title: $0.title, starred: $0.starred) }
    }
  }

  public func entities(matching string: String) async throws -> [ClaxAppEntity] {
    let query = string.trimmingCharacters(in: .whitespacesAndNewlines)
    let all = ShortcutStore.load()
    let filtered = query.isEmpty
      ? all
      : all.filter { $0.title.localizedCaseInsensitiveContains(query) }
    return filtered.map { ClaxAppEntity(id: $0.id, title: $0.title, starred: $0.starred) }
  }

  public func suggestedEntities() async throws -> [ClaxAppEntity] {
    ShortcutStore.load().map { ClaxAppEntity(id: $0.id, title: $0.title, starred: $0.starred) }
  }

  public func defaultResult() async -> ClaxAppEntity? {
    ShortcutStore.load().first.map {
      ClaxAppEntity(id: $0.id, title: $0.title, starred: $0.starred)
    }
  }
}

/// "New App in Clax": opens Clax directly to the New app sheet.
public struct NewClaxAppIntent: AppIntent {
  public static let title: LocalizedStringResource = "New App in Clax"
  public static let description = IntentDescription(
    "Opens Clax directly to make a new app.")
  public static let openAppWhenRun = true

  public init() {}

  @MainActor
  public func perform() async throws -> some IntentResult {
    IntentInbox.shared.post("new")
    return .result()
  }
}

/// "Open App in Clax": opens a specific local Clax app directly.
public struct OpenClaxAppIntent: AppIntent {
  public static let title: LocalizedStringResource = "Open App in Clax"
  public static let description = IntentDescription(
    "Opens one of your local Clax apps directly.")
  public static let openAppWhenRun = true

  @Parameter(title: "App")
  public var app: ClaxAppEntity

  public static var parameterSummary: some ParameterSummary {
    Summary("Open \(\.$app) in Clax")
  }

  public init() {}

  public init(app: ClaxAppEntity) {
    self.app = app
  }

  @MainActor
  public func perform() async throws -> some IntentResult {
    if ShortcutLink.isArtifactId(app.id) {
      IntentInbox.shared.post("open:\(app.id)")
    }
    return .result()
  }
}
