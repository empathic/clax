import AppIntents
import Foundation

/// The intents the person ran in Clax that the app has not taken yet.
///
/// An intent with `openAppWhenRun` runs in the app's process once iOS has
/// brought the app to the front, which on a cold launch is before Flutter's
/// engine and Dart are up. [post] keeps each until the runner's
/// `IntentsChannel` asks with [take] (when Dart asks `initial`), then hands
/// each later one straight to it.
@MainActor
public final class IntentInbox {
  public static let shared = IntentInbox()

  private var kept: [String] = []
  private var taker: ((String) -> Void)?

  private init() {}

  /// Hands the intent [name] to the taker, or keeps it until one asks.
  public func post(_ name: String) {
    if let taker {
      taker(name)
    } else {
      kept.append(name)
    }
  }

  /// The intents kept so far, oldest first; each later one goes to
  /// [taker], which replaces any earlier taker.
  public func take(then taker: @escaping (String) -> Void) -> [String] {
    self.taker = taker
    let names = kept
    kept.removeAll()
    return names
  }
}

/// "Comment in Clax": opens Clax in comment mode on the app on top, or on
/// the app used last (`lib/app.dart`'s comment intent). The Action Button,
/// Siri and Shortcuts reach it.
public struct CommentInClax: AppIntent {
  /// The name Dart knows the intent by (`Intents.comment`).
  public static let name = "comment"

  public static let title: LocalizedStringResource = "Comment in Clax"
  public static let description = IntentDescription(
    "Opens Clax in comment mode, on the app you have open or the one you used last.")
  public static let openAppWhenRun = true

  public init() {}

  @MainActor
  public func perform() async throws -> some IntentResult {
    IntentInbox.shared.post(Self.name)
    return .result()
  }
}

/// The app's App Shortcuts: Siri knows their phrases and Shortcuts and
/// Spotlight list them without the person adding them first.
public struct ClaxShortcuts: AppShortcutsProvider {
  public static var appShortcuts: [AppShortcut] {
    AppShortcut(
      intent: CommentInClax(),
      phrases: ["Comment in \(.applicationName)"],
      shortTitle: "Comment",
      systemImageName: "text.bubble")
    AppShortcut(
      intent: NewClaxAppIntent(),
      phrases: [
        "New app in \(.applicationName)",
        "Make a new app in \(.applicationName)",
      ],
      shortTitle: "New App",
      systemImageName: "plus")
    AppShortcut(
      intent: OpenClaxAppIntent(),
      phrases: ["Open \(\.$app) in \(.applicationName)"],
      shortTitle: "Open App",
      systemImageName: "square.grid.2x2")
  }
}
