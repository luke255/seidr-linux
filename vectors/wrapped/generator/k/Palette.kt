package eu.bradshaw.seidr.ui.theme
import kotlin.math.*
private const val MAX_CHROMA = 150.0
internal fun maxChroma(l: Double, hue: Double): Double {
    var lo = 0.0
    var hi = MAX_CHROMA
    repeat(16) {
        val mid = (lo + hi) / 2
        if (srgbOrNull(l, mid, hue) != null) lo = mid else hi = mid
    }
    return lo
}
internal fun lchToArgb(l: Double, c: Double, hDeg: Double): Int {
    if (l <= 0.0) return 0xFF000000.toInt()
    if (l >= 100.0) return 0xFFFFFFFF.toInt()
    srgbOrNull(l, c, hDeg)?.let { return it }
    var lo = 0.0
    var hi = c
    repeat(20) {
        val mid = (lo + hi) / 2
        if (srgbOrNull(l, mid, hDeg) != null) lo = mid else hi = mid
    }
    return srgbOrNull(l, lo, hDeg) ?: srgbOrNull(l, 0.0, hDeg)!!
}

private fun srgbOrNull(l: Double, c: Double, hDeg: Double): Int? {
    val h = Math.toRadians(hDeg)
    val fy = (l + 16) / 116
    val fx = fy + c * cos(h) / 500
    val fz = fy - c * sin(h) / 200
    val x = 0.95047 * labInv(fx)
    val y = labInv(fy)
    val z = 1.08883 * labInv(fz)
    val r = 3.2404542 * x - 1.5371385 * y - 0.4985314 * z
    val g = -0.9692660 * x + 1.8760108 * y + 0.0415560 * z
    val b = 0.0556434 * x - 0.2040259 * y + 1.0572252 * z
    val eps = 1e-4
    if (listOf(r, g, b).any { it < -eps || it > 1 + eps }) return null
    return (0xFF shl 24) or (channel(r) shl 16) or (channel(g) shl 8) or channel(b)
}

private fun labInv(t: Double): Double {
    val t3 = t * t * t
    return if (t3 > 216.0 / 24389.0) t3 else (116 * t - 16) / (24389.0 / 27.0)
}

private fun channel(linear: Double): Int {
    val v = linear.coerceIn(0.0, 1.0)
    val s = if (v <= 0.0031308) 12.92 * v else 1.055 * v.pow(1 / 2.4) - 0.055
    return (s * 255 + 0.5).toInt().coerceIn(0, 255)
}
