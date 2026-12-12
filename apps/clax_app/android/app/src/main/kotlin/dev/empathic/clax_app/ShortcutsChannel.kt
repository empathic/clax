package dev.empathic.clax_app

import android.content.Context
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.Icon
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * The Android half of the `dev.empathic.clax/shortcuts` channel for
 * `ChannelAppShortcuts` in `lib/platform/app_shortcuts.dart`.
 *
 * Uses the framework [ShortcutManager] directly (API 25+, minSdk 29) with zero
 * AndroidX shortcut dependencies:
 * - `sync`: updates dynamic shortcuts up to `maxShortcutCountPerActivity -
 *   manifestShortcuts.size` and reconciles pinned home-screen shortcuts
 *   (updating renamed/re-iconed apps, disabling deleted ones with
 *   "That app was deleted", and re-enabling restored ones).
 * - `canPin`: whether the active launcher supports pinned shortcuts.
 * - `pin`: requests pinning a single Clax app to the home screen.
 */
class ShortcutsChannel(private val context: Context, messenger: BinaryMessenger) {
    private val channel = MethodChannel(messenger, CHANNEL)

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "sync" -> {
                    val rawApps = call.argument<List<*>>("apps")
                    sync(parseEntries(rawApps))
                    result.success(null)
                }
                "canPin" -> {
                    val sm = context.getSystemService(ShortcutManager::class.java)
                    result.success(sm?.isRequestPinShortcutSupported == true)
                }
                "pin" -> {
                    val entry = parseEntry(call.arguments)
                    result.success(entry != null && pin(entry))
                }
                else -> result.notImplemented()
            }
        }
    }

    private data class Entry(
        val id: String,
        val title: String,
        val monogram: String,
        val emoji: String?,
        val hue: Float,
        val iconPng: ByteArray?,
    )

    private fun parseEntries(raw: List<*>?): List<Entry> {
        if (raw == null) return emptyList()
        val seen = HashSet<String>()
        val out = ArrayList<Entry>(raw.size)
        for (item in raw) {
            val entry = parseEntry(item) ?: continue
            if (seen.add(entry.id)) out.add(entry)
        }
        return out
    }

    private fun parseEntry(raw: Any?): Entry? {
        val map = raw as? Map<*, *> ?: return null
        val id = (map["id"] as? String)?.takeIf(IntentsChannel::isArtifactId) ?: return null
        val title = (map["title"] as? String)?.trim()?.ifEmpty { "Untitled app" } ?: "Untitled app"
        val monogram = (map["monogram"] as? String)?.trim()?.ifEmpty { "?" } ?: "?"
        val emoji = (map["emoji"] as? String)?.trim()?.takeIf { it.isNotEmpty() }
        val rawHue = (map["hue"] as? Number)?.toFloat() ?: 0f
        val hue = ((rawHue % 360f) + 360f) % 360f
        val iconPng = map["iconPng"] as? ByteArray
        return Entry(id = id, title = title, monogram = monogram, emoji = emoji, hue = hue, iconPng = iconPng)
    }

    private fun sync(entries: List<Entry>) {
        val sm = context.getSystemService(ShortcutManager::class.java) ?: return
        val slots = (sm.maxShortcutCountPerActivity - sm.manifestShortcuts.size).coerceAtLeast(0)
        val dynamic = entries.take(slots).mapIndexed { index, entry ->
            buildShortcut(entry, rank = index, includeIcon = true)
        }
        try {
            sm.dynamicShortcuts = dynamic
        } catch (_: Exception) {
            // Best-effort: ignore launcher rate limits or transient system rejections.
        }

        val byShortcutId = entries.associateBy { "$APP_PREFIX${it.id}" }
        val pinned = try {
            sm.pinnedShortcuts
        } catch (_: Exception) {
            return
        }
        val toEnable = mutableListOf<String>()
        val toUpdate = mutableListOf<ShortcutInfo>()
        val toDisable = mutableListOf<String>()

        for (existing in pinned) {
            val sid = existing.id
            if (!sid.startsWith(APP_PREFIX)) continue
            val entry = byShortcutId[sid]
            if (entry == null) {
                if (existing.isEnabled) toDisable.add(sid)
            } else {
                if (!existing.isEnabled) toEnable.add(sid)
                val labelChanged = existing.shortLabel?.toString() != entry.title
                if (labelChanged || entry.iconPng != null) {
                    // Omit icon when entry.iconPng is null so Android preserves
                    // an existing custom icon on lower-ranked pinned shortcuts.
                    toUpdate.add(buildShortcut(entry, rank = null, includeIcon = entry.iconPng != null))
                }
            }
        }

        if (toEnable.isNotEmpty()) {
            try {
                sm.enableShortcuts(toEnable)
            } catch (_: Exception) {
            }
        }
        if (toUpdate.isNotEmpty()) {
            try {
                sm.updateShortcuts(toUpdate)
            } catch (_: Exception) {
            }
        }
        if (toDisable.isNotEmpty()) {
            try {
                sm.disableShortcuts(toDisable, DELETED_MESSAGE)
            } catch (_: Exception) {
            }
        }
    }

    private fun pin(entry: Entry): Boolean {
        val sm = context.getSystemService(ShortcutManager::class.java) ?: return false
        if (!sm.isRequestPinShortcutSupported) return false
        val info = buildShortcut(entry, rank = null, includeIcon = true)
        return try {
            sm.requestPinShortcut(info, null)
        } catch (_: Exception) {
            false
        }
    }

    private fun buildShortcut(entry: Entry, rank: Int?, includeIcon: Boolean): ShortcutInfo {
        val builder = ShortcutInfo.Builder(context, "$APP_PREFIX${entry.id}")
            .setShortLabel(entry.title)
            .setLongLabel(entry.title)
            .setIntent(IntentsChannel.intentForAction(context, "open", entry.id))
        if (rank != null) builder.setRank(rank)
        if (includeIcon) builder.setIcon(buildAppIcon(entry))
        return builder.build()
    }

    /**
     * Renders a 192×192 adaptive bitmap icon: pastel tonal fill from the app's
     * hue, with either the decoded `iconPng` inset inside the 66.7% adaptive
     * safe zone (rounded clip) or the app's centered emoji / monogram.
     */
    private fun buildAppIcon(entry: Entry): Icon {
        val bitmap = Bitmap.createBitmap(ICON_SIZE, ICON_SIZE, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        val bg = Color.HSVToColor(floatArrayOf(entry.hue, 0.24f, 0.94f))
        canvas.drawColor(bg)

        val pngBytes = entry.iconPng
        if (pngBytes != null && pngBytes.isNotEmpty()) {
            val decoded = try {
                BitmapFactory.decodeByteArray(pngBytes, 0, pngBytes.size)
            } catch (_: Exception) {
                null
            }
            if (decoded != null) {
                try {
                    val inset = SAFE_INSET.toFloat()
                    val dst = RectF(inset, inset, (ICON_SIZE - SAFE_INSET).toFloat(), (ICON_SIZE - SAFE_INSET).toFloat())
                    val clip = Path().apply { addRoundRect(dst, ICON_RADIUS, ICON_RADIUS, Path.Direction.CW) }
                    canvas.save()
                    canvas.clipPath(clip)
                    val src = Rect(0, 0, decoded.width, decoded.height)
                    val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
                    canvas.drawBitmap(decoded, src, dst, paint)
                    canvas.restore()
                    return Icon.createWithAdaptiveBitmap(bitmap)
                } finally {
                    decoded.recycle()
                }
            }
        }

        val text = entry.emoji ?: entry.monogram
        val ink = Color.HSVToColor(floatArrayOf(entry.hue, 0.55f, 0.25f))
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = ink
            textAlign = Paint.Align.CENTER
            textSize = when {
                entry.emoji != null -> 72f
                text.length >= 2 -> 54f
                else -> 68f
            }
            if (entry.emoji == null) {
                typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            }
        }
        val fm = paint.fontMetrics
        val centerY = ICON_SIZE / 2f - (fm.ascent + fm.descent) / 2f
        canvas.drawText(text, ICON_SIZE / 2f, centerY, paint)
        return Icon.createWithAdaptiveBitmap(bitmap)
    }

    companion object {
        const val CHANNEL = "dev.empathic.clax/shortcuts"
        const val APP_PREFIX = "app_"
        const val DELETED_MESSAGE = "That app was deleted"
        private const val ICON_SIZE = 192
        private const val SAFE_INSET = 32
        private const val ICON_RADIUS = 28f
    }
}
