package dev.empathic.clax_app

import android.content.Context
import android.content.Intent
import android.net.Uri
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * The Android half of the `dev.empathic.clax/intents` channel for
 * `ChannelIntents` in `lib/platform/intents.dart`: launcher static/dynamic
 * shortcuts, pinned home-screen shortcuts, and `clax:` shortcut URLs
 * forwarded from [BundleReceiverActivity].
 *
 * Made once per engine ([EngineChannels]), so it outlives any one
 * [MainActivity]. Cold-start shortcut intents buffer in [pending] until Dart
 * calls `initial`; warm-start intents push immediately as `intent` with the
 * wire token (`"new"`, `"comment"`, or `"open:<aid>"`).
 */
class IntentsChannel(messenger: BinaryMessenger) {
    private val channel = MethodChannel(messenger, CHANNEL)

    // Main thread only.
    private var ready = false
    private val pending = mutableListOf<String>()

    init {
        channel.setMethodCallHandler { call, result ->
            if (call.method != "initial") {
                result.notImplemented()
                return@setMethodCallHandler
            }
            ready = true
            val names = pending.toList()
            pending.clear()
            result.success(names)
        }
    }

    /** An activity came on screen, launched by [launch]. */
    fun attach(launch: Intent?) {
        // A launch from recents redelivers the old intent; it runs no shortcut.
        if (launch != null && launch.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) {
            onNewIntent(launch)
        }
    }

    /** Takes a shortcut action from [intent] if it carries one; true when it did. */
    fun onNewIntent(intent: Intent?): Boolean {
        if (intent == null) return false
        val token = extract(intent) ?: return false
        forget(intent)
        deliver(token)
        return true
    }

    private fun deliver(token: String) {
        if (ready) channel.invokeMethod("intent", token) else pending.add(token)
    }

    companion object {
        const val CHANNEL = "dev.empathic.clax/intents"
        const val ACTION_SHORTCUT = "dev.empathic.clax.SHORTCUT"
        const val ACTION_SHORTCUT_NEW = "dev.empathic.clax.SHORTCUT_NEW"
        const val EXTRA_ACTION = "dev.empathic.clax.shortcut.action"
        const val EXTRA_ARTIFACT = "dev.empathic.clax.shortcut.artifact"

        private val ARTIFACT_ID = Regex("^[0-9a-hjkmnp-tv-z]{12}$")
        private val OPEN_URL = Regex("^[Cc][Ll][Aa][Xx]:(?://)?open/([0-9a-hjkmnp-tv-z]{12})/?$")
        private val NEW_URL = Regex("^[Cc][Ll][Aa][Xx]:(?://)?new/?$")
        private val COMMENT_URL = Regex("^[Cc][Ll][Aa][Xx]:(?://)?comment/?$")

        fun isArtifactId(value: String): Boolean = ARTIFACT_ID.matches(value)

        /**
         * Parses a strict `clax:` shortcut URI into a wire token (`"new"`,
         * `"comment"`, `"open:<aid>"`); returns null for Get-in-Clax links
         * (`clax:get?url=...`) or any malformed/unexpected URI.
         */
        fun shortcutFromUri(uri: Uri?): String? {
            val raw = uri?.toString() ?: return null
            OPEN_URL.matchEntire(raw)?.let { return "open:${it.groupValues[1]}" }
            if (NEW_URL.matches(raw)) return "new"
            if (COMMENT_URL.matches(raw)) return "comment"
            return null
        }

        /** Builds an explicit [MainActivity] intent for a shortcut action. */
        fun intentForAction(context: Context, action: String, artifact: String? = null): Intent =
            Intent(context, MainActivity::class.java)
                .setAction(ACTION_SHORTCUT)
                .putExtra(EXTRA_ACTION, action)
                .apply {
                    if (artifact != null) putExtra(EXTRA_ARTIFACT, artifact)
                }
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)

        /** Builds an explicit [MainActivity] intent from a validated wire [token]. */
        fun intentForToken(context: Context, token: String): Intent? = when {
            token == "new" -> intentForAction(context, "new")
            token == "comment" -> intentForAction(context, "comment")
            token.startsWith("open:") -> {
                val aid = token.removePrefix("open:")
                if (isArtifactId(aid)) intentForAction(context, "open", aid) else null
            }
            else -> null
        }

        /** Extracts the shortcut wire token from [intent], or null. */
        fun extract(intent: Intent?): String? {
            if (intent == null) return null
            return when (intent.action) {
                ACTION_SHORTCUT_NEW -> "new"
                ACTION_SHORTCUT -> when (intent.getStringExtra(EXTRA_ACTION)) {
                    "new" -> "new"
                    "comment" -> "comment"
                    "open" -> intent.getStringExtra(EXTRA_ARTIFACT)
                        ?.takeIf(::isArtifactId)
                        ?.let { "open:$it" }
                    else -> null
                }
                Intent.ACTION_VIEW -> shortcutFromUri(intent.data)
                else -> null
            }
        }

        /** Clears shortcut extras so activity recreation or Recents never replays it. */
        private fun forget(intent: Intent) {
            intent.action = Intent.ACTION_MAIN
            intent.data = null
            intent.removeExtra(EXTRA_ACTION)
            intent.removeExtra(EXTRA_ARTIFACT)
        }
    }
}
