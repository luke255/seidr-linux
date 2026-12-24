package android.provider

import android.content.ContentResolver

/** Android's device settings, of which only its name is asked for. */
class Settings {
    class Global {
        companion object {
            var name = ""
            @JvmStatic fun getString(@Suppress("UNUSED_PARAMETER") r: ContentResolver?, @Suppress("UNUSED_PARAMETER") n: String): String? = name
        }
    }
}
