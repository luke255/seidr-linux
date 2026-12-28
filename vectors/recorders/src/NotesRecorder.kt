package eu.bradshaw.seidr.vectors

import eu.bradshaw.seidr.connect.Peer
import eu.bradshaw.seidr.data.*
import eu.bradshaw.seidr.playback.QueueEntry
import eu.bradshaw.seidr.share.*
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Test

private const val T = 1_800_000_000_000L

/** What Seiðr writes in playlists' comments, and what it makes of what's there. */
class NotesRecorder : Recorder() {
    private val song = QueueEntry("s1|k1", "s1", "First Song", "The Made-Ups", "Album One", "al1", "ar1", "mf-s1_0", 201, true, 4, "Road mix", "pl1", "pl-pl1_0", -7.5f, -8.25f, "kit")
    private val bare = QueueEntry("s2|k2", "s2", "Çà et là ♪")
    private val state = SharedState(listOf(song, bare), 1, 61_000, T, 201_000, true, 3, 2, true, 7, 15, true)
    private val member = Member("a-visit", "kit", "77aa", kid = true, ack = 3, no = Refusal(2, ShareRules.NO_SIGNAL), since = T)
    private val how = "`comment` is one Android wrote; its gzip may be packed another way, so what must agree is that it reads as `means` and holds the JSON `json`. "

    @Test fun shared() = record("notes/shared-queue", listOf("share/ShareRules.kt"),
        "A shared queue's notes: ShareRules.encode and decode, `seidr1:` and the Base64 of the gzip of JSON. $how`means` has every field written.") {
        fun note(name: String, n: ShareNote) {
            val c = ShareRules.encode(n)
            check(ShareRules.decode(c) == n)
            case("fn" to "encode", "name" to name, "means" to full(ShareNote.serializer(), n), "json" to unpack(c, "seidr1:"), "comment" to c)
        }
        note("an ask", ShareNote(ask = Ask("a-visit", "77aa", "robin", "0b6f")))
        note("a kid's ask, everything", ShareNote(ask = Ask("a-visit", "77aa", "robin", "0b6f", "sam", listOf(NumberedOp(1, ShareOp.Add("s1|k1", listOf(bare)))), T, "S0VZ")))
        note("an ask that knows of turns", ShareNote(ask = Ask("a-visit", "77aa", "robin", "0b6f", turns = true)))
        note("every op", ShareNote(ask = Ask("a-visit", "77aa", "robin", "0b6f", ops = listOf(
            ShareOp.Set(listOf(bare)), ShareOp.Set(listOf(bare), 5_000, false), ShareOp.Add(null, listOf(bare)), ShareOp.Move(listOf("s1|k1", "s2|k2"), null), ShareOp.Move(listOf("s1|k1"), "s2|k2"),
            ShareOp.Remove(listOf("s1|k1")), ShareOp.Go(null, 9_000), ShareOp.Go("s1|k1", 0), ShareOp.Skip(true, "s1|k1"), ShareOp.Skip(false, null), ShareOp.Play(false),
            ShareOp.Repeat(1), ShareOp.Shuffle(true), ShareOp.Volume(5), ShareOp.Volume(5, -1),
        ).mapIndexed { i, o -> NumberedOp(i + 1L, o) })))
        note("a room, nothing playing", ShareNote(room = Room("0b6f")))
        note("a room, everything", ShareNote(room = Room("0b6f", listOf(member, Member("b", "alex", "88bb", ok = false)), state, T, "S0VZ", 31, "0011223344556677", listOf(Played("s1|k1", T, T + 100_500)), "77aa")))
        note("neither", ShareNote())

        fun read(name: String, c: String?) = case("fn" to "decode", "name" to name, "comment" to c, "out" to ShareRules.decode(c)?.let { full(ShareNote.serializer(), it) })
        fun raw(name: String, json: String) = read(name, "seidr1:" + b64(gzip(json.toByteArray())))
        val ask = """"ask":{"session":"v","device":"d","toUser":"robin","toDevice":"t"}"""
        val good = "seidr1:" + b64(gzip("{$ask}".toByteArray()))
        read("spaces round it", "  $good\n")
        read("no comment", null); read("an empty one", ""); read("someone's own words", "Songs for the car"); read("a space after the prefix", good.replace("seidr1:", "seidr1: "))
        read("another prefix", good.replace("seidr1:", "seidr2:")); read("the prefix in capitals", good.replace("seidr1:", "SEIDR1:")); read("only the prefix", "seidr1:")
        read("an own device's note", OwnRules.encode(OwnNote("d", "Fold", "phone", 1)))
        read("cut short", good.dropLast(12)); read("Base64's padding left off", good.trimEnd('=')); read("broken over lines", good.chunked(40).joinToString("\n"))
        read("URL-safe Base64", good.map { when (it) { '+' -> '-'; '/' -> '_'; else -> it } }.joinToString("") + "-_==")
        read("not gzip", "seidr1:" + b64("{$ask}".toByteArray()))
        read("a byte wrong in the check sum", "seidr1:" + b64(gzip("{$ask}".toByteArray()).also { it[it.size - 6] = (it[it.size - 6] + 1).toByte() }))
        read("in two gzip members", "seidr1:" + b64(gzip("{".toByteArray()) + gzip("$ask}".toByteArray())))
        read("junk after the gzip", "seidr1:" + b64(gzip("{$ask}".toByteArray()) + "junk".toByteArray()))
        raw("v said", """{"v":1,$ask}"""); raw("a later version", """{"v":2,$ask}"""); raw("version nought", """{"v":0,$ask}""")
        raw("fields we don't know", """{$ask,"mood":"fine","room":{"device":"d","lights":true,"state":{"tempo":1.5}}}""")
        raw("an op we don't know spoils the note", """{"ask":{"session":"v","device":"d","toUser":"robin","toDevice":"t","ops":[{"n":1,"o":{"type":"play","play":true}},{"n":2,"o":{"type":"dance"}}]}}""")
        raw("an op's null that must be said isn't", """{"ask":{"session":"v","device":"d","toUser":"robin","toDevice":"t","ops":[{"n":1,"o":{"type":"add","entries":[]}}]}}""")
        raw("and is", """{"ask":{"session":"v","device":"d","toUser":"robin","toDevice":"t","ops":[{"n":1,"o":{"type":"add","after":null,"entries":[]}}]}}""")
        raw("a session missing", """{"ask":{"device":"d","toUser":"robin","toDevice":"t"}}""")
        raw("not JSON", "{nope"); raw("a list", "[]")
        val pad = 2_000_000 - "{$ask}".length
        raw("as big as may be: 2,000,000 bytes unpacked", "{" + " ".repeat(pad) + "$ask}"); raw("one more", "{" + " ".repeat(pad + 1) + "$ask}")
    }

    @Test fun own() = record("notes/own-queue", listOf("share/OwnRules.kt"),
        "One person's own devices' notes: OwnRules.encode and decode, `seidr-own1:` and the Base64 of the gzip of JSON. $how`means` has every field written.") {
        fun note(name: String, n: OwnNote) {
            val c = OwnRules.encode(n)
            check(OwnRules.decode(c) == n)
            case("fn" to "encode", "name" to name, "means" to full(OwnNote.serializer(), n), "json" to unpack(c, OwnRules.PREFIX), "comment" to c)
        }
        note("a hold", OwnNote("77aa", "Fold", "phone", T, Hold(T, SharedState(listOf(bare)), T + 60_000)))
        note("a hold, everything", OwnNote("77aa", "Fold", "phone", T, Hold(T, state, T + 200_000, Peer("cast1", "Kitchen speaker", listOf("192.0.2.7"), 8009, Peer.KIND_SPEAKER, cast = true), listOf(member), mapOf("v1" to 4L))))
        note("an ask", OwnNote("77aa", "Fold", "phone", T, ask = OwnAsk("0b6f", "v2")))
        note("an ask, everything", OwnNote("77aa", "Fold", "phone", T, ask = OwnAsk("0b6f", "v2", listOf(NumberedOp(4, ShareOp.Skip(true, "s1|k1"))), 7)))
        note("neither", OwnNote("77aa", "Fold", "phone", T))

        fun read(name: String, c: String?) = case("fn" to "decode", "name" to name, "comment" to c, "isOne" to OwnRules.isOne(c), "out" to OwnRules.decode(c)?.let { full(OwnNote.serializer(), it) })
        fun raw(name: String, json: String) = read(name, OwnRules.PREFIX + b64(gzip(json.toByteArray())))
        val base = """"device":"d","name":"Fold","kind":"phone","rev":3"""
        raw("only what must be there", "{$base}"); raw("a later version", """{$base,"v":2}"""); raw("fields we don't know", """{$base,"mood":"fine"}""")
        raw("no rev", """{"device":"d","name":"Fold","kind":"phone"}"""); raw("not JSON", "nope")
        raw("a hold without its state", """{$base,"hold":{"chosen":1,"until":2}}""")
        read("no comment", null); read("a shared queue's", ShareRules.encode(ShareNote())); read("only the prefix", OwnRules.PREFIX)
        read("spaces round it", "\n" + OwnRules.encode(OwnNote("d", "Fold", "phone", 3)) + " ")
        val pad = 4_000_000 - "{$base}".length
        raw("as big as may be: 4,000,000 bytes unpacked", "{" + " ".repeat(pad) + "$base}"); raw("one more", "{" + " ".repeat(pad + 1) + "$base}")
    }

    @Test fun listening() = record("notes/listening", listOf("data/ListeningRules.kt"),
        "The status list: ListeningRules.parse and encode. The comment is plain JSON.") {
        fun write(name: String, l: StatusList) = case("fn" to "encode", "name" to name, "means" to full(StatusList.serializer(), l), "comment" to ListeningRules.encode(l))
        write("nobody", StatusList())
        write("two devices", StatusList(devices = mapOf("77aa" to DeviceStatus("Fold", "phone", Output("headphones"), "s1", "pl1", "play", 61_000, T, T + 200_000, 1), "0b6f" to DeviceStatus("TV", "tv"))))
        write("on a speaker", StatusList(devices = mapOf("77aa" to DeviceStatus("Fold", "phone", Output("speaker", "Kitchen"), "s1", state = "pause", at = T, until = T + 600_000))))
        fun read(name: String, c: String?) = case("fn" to "parse", "name" to name, "comment" to c, "out" to ListeningRules.parse(c)?.let { full(StatusList.serializer(), it) })
        read("no comment", null); read("blank", "  "); read("someone's own words", "What I'm hearing"); read("empty", "{}"); read("cut short", """{"devices":{"77aa":{"n":"Fold","k":"pho""")
        read("a later version is read all the same", """{"v":2,"devices":{"77aa":{"n":"Fold","k":"phone","st":"play"}}}""")
        read("fields we don't know", """{"devices":{"77aa":{"n":"Fold","k":"watch","mood":"fine","o":{"k":"hologram"}}},"x":1}""")
        read("one device without a name spoils the list", """{"devices":{"a":{"k":"phone"},"b":{"n":"TV","k":"tv"}}}""")
        read("a state we don't know", """{"devices":{"a":{"n":"TV","k":"tv","st":"dance"}}}""")
        read("spaces round it", "\n {\"devices\":{}} ")
    }

    @Test fun settings() = record("notes/settings", listOf("data/SyncedRules.kt"),
        "The two settings lists' comments: SyncedRules.parse and encode, and what each list's comment says. A line for each version, the present one first.") {
        val v1 = SyncedDoc(at = T, set = mapOf("theme" to SyncedValue(JsonPrimitive("teal"), T - 5), "library_grid" to SyncedValue(JsonPrimitive(true), 1), "album_sort" to SyncedValue(JsonNull, 7)))
        val old = SyncedDoc(at = T - 9, set = mapOf("theme" to SyncedValue(JsonPrimitive("red"), 3)))
        fun doc(d: SyncedDoc) = full(SyncedDoc.serializer(), d)
        fun out(c: SyncedComment?) = c?.let { obj("now" to doc(it.now), "before" to it.before.map(::doc)) }
        for ((n, c) in listOf("one version" to SyncedComment(v1), "with earlier ones" to SyncedComment(v1, listOf(old, old.copy(at = 2))), "more than are kept" to SyncedComment(v1, List(4) { old.copy(at = it.toLong()) }),
            "nothing set" to SyncedComment(SyncedDoc()))) case("fn" to "encode", "name" to n, "means" to out(c), "comment" to SyncedRules.encode(c))
        val a = """{"v":1,"at":10,"set":{"theme":{"v":"teal","t":5}}}"""; val b = """{"v":1,"at":4,"set":{"theme":{"v":"red","t":3}}}"""
        for ((n, c) in listOf("no comment" to null, "blank" to " \n", "one" to a, "two" to "$a\n$b", "blank lines between, and Windows' ends" to "$a\r\n\r\n$b\r\n", "the first damaged: the next is used" to "${a.dropLast(9)}\n$b",
            "the second damaged" to "$a\n${b.dropLast(9)}\n$b", "all damaged" to "x\ny", "someone's own words" to "My settings", "a name we don't know, and any kind of value" to """{"at":1,"set":{"new":{"v":{"a":[1,2.50]},"t":9}}}""",
            "fields we don't know" to """{"at":1,"x":2,"set":{"theme":{"v":"teal","t":5,"by":"tv"}}}""", "a value without its time" to """{"set":{"theme":{"v":"teal"}}}""", "a time without its value" to """{"set":{"theme":{"t":4}}}""",
            "a later version" to a.replace("\"v\":1,", "\"v\":2,"), "a later version among the earlier ones" to "$a\n${b.replace("\"v\":1,", "\"v\":2,")}", "an empty object" to "{}"))
            case("fn" to "parse", "name" to n, "comment" to c, "out" to out(SyncedRules.parse(c)), "tooNew" to SyncedRules.tooNew(SyncedRules.parse(c)),
                "asProfile" to SyncedRules.read(SyncedList.PROFILE, c).mapValues { full(SyncedValue.serializer(), it.value) }, "asSettings" to SyncedRules.read(SyncedList.SETTINGS, c).mapValues { full(SyncedValue.serializer(), it.value) },
                "hasPicture" to SyncedRules.hasPicture(c))
        for ((n, c) in listOf("a picture" to "true", "none" to "false", "taken back" to "null", "in quotes" to "\"true\"", "a number" to "1"))
            case("fn" to "hasPicture", "name" to n, "comment" to """{"set":{"picture":{"v":$c,"t":5}}}""", "out" to SyncedRules.hasPicture("""{"set":{"picture":{"v":$c,"t":5}}}"""))
    }

    @Test fun names() = record("notes/hidden-lists", listOf("data/HiddenLists.kt", "data/KidRules.kt"), "Which playlists carry Seidr's own messages, by name (HiddenLists.isOne), and which are the kids' lists (KidRules.isKidsList).") {
        for (n in listOf("Seidr: Listening", "Seidr: Profile", "Seidr: Settings", "Seidr: Queue", "  Seidr: Queue ", "seidr: queue", "Seidr:Queue", "Seidr: Queue 2", "Seiðr: Queue", "Seidr: Wrapped! 2026 (robin)",
            "Seidr: Kids Approved", " Seidr: Kids Safe Titles", "Seidr: Kids Safe Art", "Seidr: Kids", "Bad: Songs", "")) case("in" to n, "hidden" to HiddenLists.isOne(n), "kids" to KidRules.isKidsList(n))
    }

    @Test fun lyricsOffset() = record("notes/lyrics-offset", listOf("data/LyricsOffsets.kt"), "A song's lyrics offset, as the comment on a bookmark at position 0 (LyricsOffsets.format and parse). Milliseconds.") {
        for (ms in listOf(650L, -650L, 0L, 50L, -12_000L, 1_234_567L)) call("format", null, ms, LyricsOffsets.format(ms))
        for (c in listOf("Seidr lyrics offset: +650ms", "Seidr lyrics offset: -650ms", "Seidr lyrics offset: 650ms", "  Seidr lyrics offset: +650ms\n", "Seidr lyrics offset: +0ms", "seidr lyrics offset: +650ms",
            "Seidr lyrics offset: +650 ms", "Seidr lyrics offset: +6.5ms", "Seidr lyrics offset: +650ms, about", "Seidr lyrics offset: --5ms", "Seidr lyrics offset: +99999999999999999999ms", "left off here", "", null))
            call("parse", null, c, LyricsOffsets.parse(c))
    }
}
