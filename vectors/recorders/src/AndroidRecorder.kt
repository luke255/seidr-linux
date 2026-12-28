package eu.bradshaw.seidr.vectors

import android.app.Application
import android.content.SharedPreferences
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import eu.bradshaw.seidr.connect.Connect
import eu.bradshaw.seidr.connect.ConnectKeys
import eu.bradshaw.seidr.connect.OwnKeys
import eu.bradshaw.seidr.connect.Peer
import eu.bradshaw.seidr.data.Profile
import eu.bradshaw.seidr.data.ServerConfig
import eu.bradshaw.seidr.data.Settings
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import org.junit.Test
import java.net.InetAddress

/** An object of Android's made without its constructor, which would want a phone round it. */
private fun <T> bare(c: Class<T>): T {
    val u = Class.forName("sun.misc.Unsafe").getDeclaredField("theUnsafe").apply { isAccessible = true }.get(null) as sun.misc.Unsafe
    @Suppress("UNCHECKED_CAST") return u.allocateInstance(c) as T
}
private fun set(of: Any, name: String, v: Any?) = of.javaClass.getDeclaredField(name).apply { isAccessible = true }.set(of, v)

/** Preferences that are only a map. */
private class Prefs(val map: MutableMap<String, Any?> = linkedMapOf()) : SharedPreferences {
    override fun getAll(): MutableMap<String, *> = LinkedHashMap(map)
    override fun getString(k: String, d: String?) = map[k] as String? ?: d
    override fun getStringSet(k: String, d: MutableSet<String>?): MutableSet<String>? = d
    override fun getInt(k: String, d: Int) = map[k] as Int? ?: d
    override fun getLong(k: String, d: Long) = map[k] as Long? ?: d
    override fun getFloat(k: String, d: Float) = map[k] as Float? ?: d
    override fun getBoolean(k: String, d: Boolean) = map[k] as Boolean? ?: d
    override fun contains(k: String) = k in map
    override fun edit() = object : SharedPreferences.Editor {
        fun put(k: String, v: Any?) = apply { map[k] = v }
        override fun putString(k: String, v: String?) = put(k, v)
        override fun putStringSet(k: String, v: MutableSet<String>?) = put(k, v)
        override fun putInt(k: String, v: Int) = put(k, v)
        override fun putLong(k: String, v: Long) = put(k, v)
        override fun putFloat(k: String, v: Float) = put(k, v)
        override fun putBoolean(k: String, v: Boolean) = put(k, v)
        override fun remove(k: String) = apply { map.remove(k) }
        override fun clear() = apply { map.clear() }
        override fun commit() = true
        override fun apply() {}
    }
    override fun registerOnSharedPreferenceChangeListener(l: SharedPreferences.OnSharedPreferenceChangeListener?) {}
    override fun unregisterOnSharedPreferenceChangeListener(l: SharedPreferences.OnSharedPreferenceChangeListener?) {}
}

/** What's only reachable through Android's own classes, with stand-ins for the few it touches. */
class AndroidRecorder : Recorder() {
    private val account = ConnectKeys.account("robin", "not a real password")
    private val key = ConnectKeys.own(account, Chance.bytes("the account's secret", 32))

    /** [waiting]: signed in, but the secret isn't known yet. */
    private fun connect(id: String, kind: String, key: OwnKeys?, picker: Boolean, anyone: Boolean, signedIn: Boolean, waiting: Boolean = false, lent: OwnKeys? = null): Connect {
        val settings = bare(Settings::class.java)
        set(settings, "anyonePlays", MutableStateFlow(anyone))
        set(settings, "profiles", MutableStateFlow(if (signedIn) listOf(bare(Profile::class.java)) else emptyList()))
        val c = bare(Connect::class.java)
        val state = "eu.bradshaw.seidr.connect.Connect\$AccountKey"
        val k = if (key == null && !waiting) Class.forName("$state\$SignedOut").getDeclaredField("INSTANCE").apply { isAccessible = true }.get(null)
            else Class.forName("$state\$Ready").getDeclaredConstructor(OwnKeys::class.java, String::class.java).apply { isAccessible = true }.newInstance(key, ConnectKeys.oldTag(account))
        if (lent != null) set(c, "lent", ServerConfig("https://music.example", "robin", "x") to lent)
        set(c, "app", Application()); set(c, "settings", settings); set(c, "deviceId", id); set(c, "kind", kind)
        set(c, "keyState", MutableStateFlow(k)); set(c, "welcoming", picker); set(c, "advertiser", NsdManager())
        set(c, "castFound", emptyList<Peer>()); set(c, "found", mutableMapOf<String, Peer>()); set(c, "infos", mutableMapOf<String, NsdServiceInfo>())
        set(c, "nearby", java.util.concurrent.ConcurrentHashMap<String, Peer>()); set(c, "ids", mutableMapOf<String, String>())
        set(c, "watching", mutableMapOf<String, Any?>("it" to null)); set(c, "_around", MutableStateFlow(emptySet<String>())); MutableStateFlow(emptyList<Peer>()).let { set(c, "_devices", it); set(c, "devices", it) }
        return c
    }

    @Test fun mdns() = record("connect/mdns", listOf("connect/Connect.kt"),
        "Connect over mDNS: the service and TXT record a device advertises (`advertise`), and what one that's found counts as (`resolved`): a device to play on (`device`), and one that's simply near (`nearby`). " +
            "Recorded with stand-ins for Android's NsdServiceInfo and NsdManager, so how the record is laid out in the packet isn't here. The account is robin's, `tag`; `oldTag` is what versions before SLC3 say for it. `waiting`: signed in, but the server hasn't been asked for the secret yet. `visited`: playing for somebody else, robin put away.") {
        shared("type", Connect.SERVICE_TYPE); shared("tag", key.tag); shared("oldTag", ConnectKeys.oldTag(account))
        val id = "1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed"
        fun advert(name: String, device: String, kind: String, key: OwnKeys?, picker: Boolean = false, anyone: Boolean = false, waiting: Boolean = false, visited: Boolean = false, forgot: Boolean = false) {
            android.provider.Settings.Global.name = device
            val c = connect(id, kind, key, picker, anyone, signedIn = key != null || picker || waiting || visited, waiting, this@AndroidRecorder.key.takeIf { visited })
            if (forgot) set(c, "forgotten", bare(Class.forName("eu.bradshaw.seidr.connect.Forgotten")))
            c.advertise(47_317)
            val i = (field(Connect::class.java, "advertiser", c) as NsdManager).given!!
            case("fn" to "advertise", "name" to name, "in" to obj("id" to id, "name" to device, "kind" to kind, "signedIn" to (key != null || waiting), "waiting" to waiting, "visited" to visited, "picker" to picker, "anyonePlays" to anyone, "forgot" to forgot),
                "out" to obj("service" to i.serviceName, "type" to i.serviceType, "port" to i.port, "txt" to i.attributes.mapValues { it.value!!.decodeToString() }))
        }
        advert("signed out", "Kitchen", "tv", null)
        advert("signed in", "Fold", "phone", key)
        advert("signed in, letting anyone play", "Kitchen", "tv", key, anyone = true)
        advert("signed in, the picker up", "Kitchen", "tv", key, picker = true)
        advert("both", "Kitchen", "tv", key, picker = true, anyone = true)
        advert("somebody at the lock has forgotten the code", "Kitchen", "tv", key, picker = true, forgot = true)
        advert("the picker up, nobody picked yet", "Kitchen", "tv", null, picker = true)
        advert("signed in, the secret not known yet", "Fold", "phone", null, waiting = true)
        advert("playing for somebody else", "Kitchen", "tv", null, visited = true)
        advert("playing for somebody else, letting anyone play", "Kitchen", "tv", null, anyone = true, visited = true)
        advert("a long name is cut at 60", "  " + "The Quite Unreasonably Long Name Of The Telly In The Front Room Upstairs", "tv", null)
        advert("60 is in UTF-16, and half a pair becomes ?", "x".repeat(59) + "🎵", "tv", null)

        val mine = key.tag; val old = ConnectKeys.oldTag(account)
        fun found(name: String, txt: Map<String, String>, key: OwnKeys? = this@AndroidRecorder.key, waiting: Boolean = false, host: String? = "192.0.2.7", port: Int = 47_317) {
            val c = connect(id, "phone", key, picker = false, anyone = false, signedIn = true, waiting = waiting)
            val info = NsdServiceInfo().also { i -> i.serviceName = "it"; i.port = port; i.host = host?.let { InetAddress.getByAddress(it.split('.').map { n -> n.toInt().toByte() }.toByteArray()) }; txt.forEach { (k, v) -> i.setAttribute(k, v) } }
            Connect::class.java.getDeclaredMethod("resolved", String::class.java, NsdServiceInfo::class.java).apply { isAccessible = true }.invoke(c, "it", info)
            @Suppress("UNCHECKED_CAST") val near = field(Connect::class.java, "nearby", c) as Map<String, Peer>
            fun peer(p: Peer?) = p?.let { full(Peer.serializer(), it) }
            case("fn" to "resolved", "name" to name, "in" to obj("txt" to txt, "address" to host, "port" to port, "signedIn" to (key != null || waiting), "waiting" to waiting), "device" to peer(c.devices.value.singleOrNull()), "nearby" to peer(near.values.singleOrNull()))
        }
        val base = mapOf("id" to "77aa", "n" to "Fold", "k" to "phone")
        found("one of ours", base + ("a" to mine) + ("u" to "1"))
        found("ours, and open to anyone: it's still ours", base + ("a" to mine) + ("g" to "1"))
        found("ours, from before SLC3", base + ("a" to old) + ("u" to "1"))
        found("ours, from before SLC3, open to anyone", base + ("a" to old) + ("g" to "1") + ("u" to "1"))
        found("ours, the secret not known here yet", base + ("a" to mine) + ("u" to "1"), key = null, waiting = true)
        found("signed out, the secret not known here yet", base + ("g" to "1"), key = null, waiting = true)
        found("someone else's", base + ("a" to "0011223344556677".take(12)) + ("u" to "1"))
        found("someone else's that takes anyone", base + ("a" to "001122334455") + ("g" to "1") + ("u" to "1"))
        found("ours, where a code's been forgotten", base + ("a" to mine) + ("g" to "1") + ("f" to "1"))
        found("a kid's, where a code's been forgotten", base + ("a" to "001122334455") + ("g" to "1") + ("f" to "1"))
        found("signed out", base + ("g" to "1"))
        found("signed out, by another number than 1", base + ("g" to "true"))
        found("nobody signed in here", base + ("g" to "1"), key = null)
        found("this very device", base + ("id" to id) + ("a" to mine))
        found("no id", base - "id" + ("a" to mine))
        found("no kind", base - "k" + ("a" to mine)); found("a kind we don't know", base + ("k" to "fridge") + ("a" to mine))
        found("an address it gives comes first", base + ("a" to mine) + ("h" to "192.0.2.99"))
        found("the same address twice", base + ("a" to mine) + ("h" to "192.0.2.7"))
        found("a name for an address isn't looked up", base + ("a" to mine) + ("h" to "tv.example"))
        found("IPv6 given", base + ("a" to mine) + ("h" to "2001:db8::7"))
        found("no address", base + ("a" to mine), host = null)
        found("no port", base + ("a" to mine), port = 0)
        found("fields we don't know", base + ("a" to mine) + ("zz" to "1"))
    }

    @Test fun settingsNames() = record("notes/settings-names", listOf("data/Settings.kt"),
        "How the settings that follow someone are kept on a device (`prefs`: its preferences, name to value) and named in the synced list: Settings.chosen, choose and syncs. Every `choose` is robin's, on a device whose preferences are `here`; `changed` is what's different after, null for gone.") {
        fun settings(prefs: Prefs) = bare(Settings::class.java).also { set(it, "prefs", prefs); set(it, "_active", MutableStateFlow<Profile?>(null)) }
        val names = SYNCED + listOf("sort.pl1", "sort.", "library_shared", "recent_searches", "wifi_only", "picture", "played", "")
        for (n in names) call("syncs", null, n, settings(Prefs()).syncs(n))
        val here = linkedMapOf<String, Any?>("theme:robin" to "teal", "library_grid:robin" to true, "album_sort:robin" to "recent", "theme:kit" to "red", "wifi_only" to true, "recent_searches:robin" to "[]",
            "playlist_sorts:robin" to """{"pl1":"title:desc","pl2":"custom"}""")
        shared("here", here)
        call("chosen", "only theirs, and only what's synced", obj("user" to "robin", "prefs" to "here"), settings(Prefs(here)).chosen("robin").toSortedMap())
        call("chosen", "nothing yet", obj("user" to "sam", "prefs" to "here"), settings(Prefs(here)).chosen("sam"))
        call("chosen", "damaged orders", obj("user" to "robin", "prefs" to mapOf("playlist_sorts:robin" to "{nope")), settings(Prefs(mutableMapOf("playlist_sorts:robin" to "{nope"))).chosen("robin"))
        fun choose(name: String, changes: String) {
            val p = Prefs(LinkedHashMap(here))
            val given = parse(changes) as JsonObject
            settings(p).choose("robin", given.mapValues { (_, v) -> v.takeIf { it != JsonNull } })
            val after = p.map.filter { it.key !in here || here[it.key] != it.value }.toSortedMap() + here.keys.filter { it !in p.map }.associateWith { null }
            case("fn" to "choose", "name" to name, "changes" to given, "changed" to after)
        }
        choose("a word and a switch", """{"theme":"red","library_grid":false}"""); choose("back to the default", """{"theme":null,"library_grid":null,"album_sort":null}""")
        choose("the wrong kind is ignored", """{"theme":true,"library_grid":"false","album_sort":7,"sort.pl1":true}"""); choose("names that aren't synced", """{"wifi_only":false,"new":"x"}""")
        choose("a playlist's order", """{"sort.pl1":"year:asc","sort.pl3":"album:asc","sort.pl2":null}"""); choose("the same again", """{"theme":"teal","sort.pl1":"title:desc"}""")
    }
    @Suppress("UNCHECKED_CAST") private val SYNCED get() = (field(Settings::class.java, "SYNCED") as Set<String>).toList()
}
