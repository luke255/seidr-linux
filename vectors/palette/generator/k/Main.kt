package vectors

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.toArgb
import eu.bradshaw.seidr.ui.player.lerpScheme
import eu.bradshaw.seidr.ui.player.stepOf
import eu.bradshaw.seidr.ui.theme.*
import java.io.File
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder

// Runs Android's own Palette.kt and ArtPalette.kt (copied in by run.sh, unchanged) and writes down what they say.

private fun hex(c: Color) = "%08x".format(c.toArgb())
private fun bits(d: Double) = "%016x".format(d.toRawBits())

private fun roles(s: ColorScheme) = listOf(
    s.primary, s.onPrimary, s.primaryContainer, s.onPrimaryContainer, s.inversePrimary,
    s.secondary, s.onSecondary, s.secondaryContainer, s.onSecondaryContainer,
    s.tertiary, s.onTertiary, s.tertiaryContainer, s.onTertiaryContainer,
    s.background, s.onBackground, s.surface, s.onSurface, s.surfaceVariant, s.onSurfaceVariant, s.surfaceTint,
    s.inverseSurface, s.inverseOnSurface, s.error, s.onError, s.errorContainer, s.onErrorContainer,
    s.outline, s.outlineVariant, s.scrim, s.surfaceBright, s.surfaceDim,
    s.surfaceContainerLowest, s.surfaceContainerLow, s.surfaceContainer, s.surfaceContainerHigh, s.surfaceContainerHighest,
).joinToString(" ", transform = ::hex)

private fun look(s: ArtScheme) = hex(s.wash) + " " + roles(s.scheme)

private fun colours(c: ArtColours?) = if (c == null) "none" else
    listOf(c.accentHue, c.accentChroma, c.washHue, c.washChroma, c.washTone).joinToString(" ", transform = ::bits) + (if (c.splash) " splash" else " plain")

/** The same made-up picture as `picture` in crates/core/src/palette/vectors.rs: whole numbers only, so both make the same one. */
class Picture(seed: Int) {
    private var s = seed * -1640531527 or 1
    private fun next(): Int { s = s xor (s shl 13); s = s xor (s ushr 17); s = s xor (s shl 5); return s ushr 1 }
    private fun upTo(n: Int) = next() % n
    private fun colour(): Int {
        val base = upTo(256)
        val spread = when (upTo(4)) { 0 -> 4; 1 -> 40; 2 -> 110; else -> 256 }
        fun ch() = (base + upTo(spread) - spread / 2).coerceIn(0, 255)
        return (0xFF shl 24) or (ch() shl 16) or (ch() shl 8) or ch()
    }
    val fine = IntArray(224 * 224)
    init {
        val a = colour(); val b = colour()
        val ground = upTo(3)
        for (i in fine.indices) {
            val t = if (ground == 0) 0 else if (ground == 1) i / 224 else i % 224
            fine[i] = mix(a, b, t, 224)
        }
        repeat(upTo(7)) {
            val c = colour(); val shape = upTo(4)
            val x = upTo(224); val y = upTo(224); val r = 1 + upTo(if (upTo(2) == 0) 20 else 120)
            for (i in fine.indices) {
                val dx = i % 224 - x; val dy = i / 224 - y
                val hit = when (shape) {
                    0 -> dx * dx + dy * dy <= r * r
                    1 -> dx >= 0 && dx < r && dy >= 0 && dy < r * 2
                    2 -> dy >= 0 && dy < r / 4 + 1
                    else -> dx + dy >= 0 && dx + dy < r / 2
                }
                if (hit) fine[i] = c
            }
        }
        val noise = upTo(4) * 8
        if (noise > 0) for (i in fine.indices) {
            val n = upTo(noise) - noise / 2; val p = fine[i]
            fun ch(sh: Int) = (((p shr sh) and 255) + n).coerceIn(0, 255) shl sh
            fine[i] = (0xFF shl 24) or ch(16) or ch(8) or ch(0)
        }
        if (upTo(8) == 0) { val h = upTo(224); for (i in 0 until h * 224) fine[i] = 0 }
    }
    private fun mix(a: Int, b: Int, t: Int, n: Int): Int {
        fun ch(sh: Int) = (((a shr sh) and 255) * (n - t) + ((b shr sh) and 255) * t) / n shl sh
        return (0xFF shl 24) or ch(16) or ch(8) or ch(0)
    }
    val small = IntArray(112 * 112) { i ->
        val x = i % 112 * 2; val y = i / 112 * 2
        val p = intArrayOf(fine[y * 224 + x], fine[y * 224 + x + 1], fine[y * 224 + 224 + x], fine[y * 224 + 225 + x])
        fun ch(sh: Int) = (p.sumOf { (it ushr sh) and 255 } + 2) / 4 shl sh
        ch(24) or ch(16) or ch(8) or ch(0)
    }
}

private fun palette() {
    for (choice in File("hues.txt").readLines()) {
        val (name, hue) = choice.split(" ")
        println("choice $name $hue " + roles(vividDarkScheme(hue.toDouble(), lowestRed = RED_FLOOR)))
    }
    println("grey " + look(monochromeArtScheme))
    for (hue in 0 until 720 step 5) println("tone $hue ${vividTone(hue - 180.0)} ${vividTone(hue - 180.0, RED_FLOOR)} ${bits(maxChroma(65.0, hue - 180.0))}")
    for (under in 0..40) println("red $under ${lowestRedOver(under.toDouble())} ${bits(contrast(65.0, under.toDouble()))}")
    for (l in 0..100 step 5) for (h in 0 until 360 step 24) println("lch $l $h " + listOf(3.0, 30.0, 90.0, 140.0).joinToString(" ") { "%08x".format(lchToArgb(l.toDouble(), it, h.toDouble())) })
    for (r in 0..255 step 51) for (g in 0..255 step 51) for (b in 0..255 step 51) {
        val argb = (0xFF shl 24) or (r shl 16) or (g shl 8) or b
        println("argb %08x ".format(argb) + argbToLch(argb).toList().joinToString(" ", transform = ::bits))
    }
    val some = listOf(0xFF000000, 0xFFFFFFFF, 0xFFE8202A, 0xFF1E4FA0, 0xFF121212, 0xFFFFC21A, 0xFF2EA84A, 0xFF7A6A64).map { Color(it) }
    for (a in some) for (b in some) println("lerp ${hex(a)} ${hex(b)} " + listOf(0f, 1f / 12, 0.25f, 0.5f, 0.6f, 11f / 12, 1f).joinToString(" ") { hex(lerp(a, b, it)) })
    for (i in 0..50) println("step $i ${"%08x".format(stepOf(i / 50f).toRawBits())}")
    println("fade " + roles(lerpScheme(vividDarkScheme(268.0), artScheme(ArtColours(38.0, 70.0, 140.0, 20.0, 20.0)).scheme, 5f / 12)))
}

private fun read(f: File): IntArray { val b = ByteBuffer.wrap(f.readBytes()).order(ByteOrder.LITTLE_ENDIAN).asIntBuffer(); return IntArray(b.remaining()).also { b.get(it) } }

fun main(args: Array<String>) {
    when (args[0]) {
        "palette" -> palette()
        "pictures" -> for (seed in args[1].toInt()..args[2].toInt()) {
            val p = Picture(seed)
            val c = extractArtColours(p.small, p.fine)
            println("$seed ${"%08x".format(p.small.contentHashCode())} ${colours(c)} " + (c?.let { hex(artScheme(it).wash) + " " + hex(artScheme(it).scheme.primary) } ?: "-"))
        }
        // <name>.small and <name>.fine: little-endian ARGB, 112 and 224 wide.
        "files" -> for (f in File(args[1]).listFiles()!!.filter { it.extension == "small" }.sorted()) {
            val c = extractArtColours(read(f), read(File(f.path.removeSuffix("small") + "fine")))
            println("${f.nameWithoutExtension} ${colours(c)} " + look(c?.let(::artScheme) ?: monochromeArtScheme))
        }
    }
}
