package android.os

/** Android's own does nothing on a desktop: enough to read back which service `Nearby` advertises. */
class ParcelUuid private constructor(private val s: String) {
    override fun toString() = s
    companion object { @JvmStatic fun fromString(s: String) = ParcelUuid(s) }
}
