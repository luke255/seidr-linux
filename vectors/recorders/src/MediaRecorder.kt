package eu.bradshaw.seidr.vectors

import eu.bradshaw.seidr.cast.*
import eu.bradshaw.seidr.connect.StepPacer
import eu.bradshaw.seidr.connect.VolumeRules
import eu.bradshaw.seidr.data.Lyrics
import eu.bradshaw.seidr.data.OnlineLyrics
import eu.bradshaw.seidr.data.OnlineLyricsRules
import eu.bradshaw.seidr.data.api.LyricLine
import eu.bradshaw.seidr.data.api.PlainLyrics
import eu.bradshaw.seidr.data.api.StructuredLyrics
import eu.bradshaw.seidr.playback.Loudness
import eu.bradshaw.seidr.playback.LoudnessCoverage
import eu.bradshaw.seidr.playback.StreamQuality
import eu.bradshaw.seidr.update.Changelog
import eu.bradshaw.seidr.update.Versions
import kotlinx.serialization.json.JsonObject
import org.junit.Test

class MediaRecorder : Recorder() {
    @Test fun loudness() = record("media/loudness", listOf("playback/Loudness.kt", "playback/LoudnessCoverage.kt", "playback/StreamQuality.kt"),
        "Loudness.volume and albumMode, whether Even out volume is on by itself, and StreamQuality.pickKbps. Gains in dB. The volume is 10^(dB/20), worked out in 64 bits and then rounded to 32.") {
        for (db in listOf(null, 0f, -0.01f, -1f, -3.5f, -6.02f, -7.53f, -8f, -12.4f, -20f, -60f, 0.5f, 12f)) case("fn" to "volume", "track" to db, "album" to null, "albumMode" to false, "out" to Loudness.volume(db, null, false))
        for ((t, a) in listOf(-7f to -5f, null to -5f, -7f to null, null to null, 3f to -2f, -2f to 3f)) for (m in listOf(false, true)) case("fn" to "volume", "track" to t, "album" to a, "albumMode" to m, "out" to Loudness.volume(t, a, m))
        call("volumes", "from 0 to -30 dB, a tenth at a time: n is dB times -10", "n = 0..300", f32s(FloatArray(301) { Loudness.volume(it / -10f, null, false) }))
        for ((x, b, a) in listOf(Triple("x", "x", "y"), Triple("x", "y", "x"), Triple("x", "y", "z"), Triple(null, null, null), Triple("x", null, null))) call("albumMode", null, listOf(x, b, a), Loudness.albumMode(x, b, a))
        for (f in listOf(null, 0f, 0.79f, 0.8f, 1f)) call("shouldEvenOut", null, f, LoudnessCoverage.shouldEvenOut(f))
        for (b in listOf(0L, 1_919_999, 1_920_000, 3_199_999, 3_200_000, 1_000_000_000)) call("pickKbps", null, b, StreamQuality.pickKbps(b))
    }

    // --- Volume of the device being controlled -------------------------------------------------

    @Test fun volume() = record("media/volume", listOf("connect/HostVolume.kt"),
        "VolumeRules, a run of calls to one object in each case, and StepPacer. An output is [type, link]. `ask` is [asked, pressed, told, level, max]. Times in ms.") {
        val arc = VolumeRules.Output(10, VolumeRules.Link.ARC); val hdmi = VolumeRules.Output(9, VolumeRules.Link.HDMI); val phone = VolumeRules.Output(2, VolumeRules.Link.OTHER)
        class Run(followed: Boolean) {
            var told = 0; val r = VolumeRules(followed) { told++ }; val steps = mutableListOf<Any?>()
            fun o(o: VolumeRules.Output) = listOf(o.type, o.link)
            fun shown(o: VolumeRules.Output, level: Int, max: Int, now: Long) = r.shown(o, level, max, now).let { steps += obj("shown" to listOf(o(o), level, max, now), "out" to listOf(it.level, it.max, it.stepsOnly), "follows" to told) }
            fun ask(o: VolumeRules.Output, asked: Int, pressed: Int, told: Int, level: Int, max: Int) { steps += obj("ask" to listOf(o(o), asked, pressed, told, level, max), "out" to when (val a = r.ask(o, asked, pressed, told, level, max)) {
                is VolumeRules.Action.Level -> "level ${a.level}"; is VolumeRules.Action.Step -> if (a.up) "up" else "down"; VolumeRules.Action.None -> "nothing" }) }
            fun didSet(o: VolumeRules.Output, asked: Int, before: Int, after: Int) { steps += obj("didSet" to listOf(o(o), asked, before, after), "out" to r.didSet(o, asked, before, after)?.let { if (it) "up" else "down" }) }
        }
        fun run(name: String, followed: Boolean = false, f: Run.() -> Unit) { val r = Run(followed); r.f(); case("fn" to "rules", "name" to name, "followed" to followed, "steps" to r.steps) }
        run("a phone's speaker") { shown(phone, 5, 15, 0); ask(phone, 9, 0, 5, 5, 15); ask(phone, 99, 0, 5, 5, 15); ask(phone, -3, 0, 5, 5, 15); didSet(phone, 9, 5, 5); shown(phone, 9, 15, 9_000) }
        run("a receiver that never says its level") { shown(arc, 7, 15, 0); shown(arc, 7, 15, 5_000); ask(arc, 51, 0, 50, 7, 15); ask(arc, 49, 0, 50, 7, 15); ask(arc, 50, 0, 50, 7, 15); ask(arc, 50, 1, 50, 7, 15); ask(arc, 60, -1, 50, 7, 15); shown(arc, 7, 15, 60_000) }
        run("one that does, once it's settled") { shown(arc, 7, 100, 1_000); shown(arc, 30, 100, 3_999); shown(arc, 30, 100, 4_000); shown(arc, 31, 100, 5_000); shown(arc, 31, 100, 6_000); ask(arc, 100, 0, 100, 100, 100); ask(arc, 0, 0, 0, 0, 100); ask(arc, 31, 0, 31, 31, 100) }
        run("one that has before", followed = true) { shown(arc, 30, 100, 0); shown(arc, 31, 100, 9_000); shown(hdmi, 31, 100, 10_000); shown(arc, 31, 100, 11_000) }
        run("an HDMI output that ignores a level") { shown(hdmi, 15, 15, 0); ask(hdmi, 9, 0, 15, 15, 15); didSet(hdmi, 9, 15, 15); shown(hdmi, 15, 15, 1_000); shown(hdmi, 15, 15, 5_000); ask(hdmi, 49, 0, 50, 15, 15); shown(hdmi, 14, 15, 6_000); shown(phone, 4, 15, 7_000); shown(hdmi, 15, 15, 8_000) }
        run("an HDMI output that takes one") { shown(hdmi, 10, 15, 0); ask(hdmi, 9, 0, 10, 10, 15); didSet(hdmi, 9, 10, 9); didSet(hdmi, 9, 9, 9); ask(hdmi, 15, 0, 15, 15, 15); ask(hdmi, 0, 0, 0, 0, 15); ask(hdmi, 10, 0, 10, 10, 15) }
        run("moving from one output to another") { shown(arc, 7, 100, 0); shown(arc, 8, 100, 4_000); shown(phone, 9, 15, 5_000); shown(arc, 20, 100, 6_000); shown(arc, 20, 100, 9_500) }

        fun pace(name: String, presses: List<Pair<Long, Boolean>>) {
            val p = StepPacer(); val out = mutableListOf<Any?>(); var due: Long? = null; var level = 20
            fun until(t: Long) { due?.takeIf { it <= t }?.let { at -> due = null; p.take(level, at)?.let { up -> level += if (up) 1 else -1; out += obj("take" to at, "up" to up, "android" to level) } } }
            for ((t, up) in presses) { until(t); val w = p.press(up, t); if (w != null) due = t + w; out += obj("press" to t, "up" to up, "wait" to w, "shown" to p.level(level, t)) }
            until(Long.MAX_VALUE)
            val last = (out.last() as JsonObject).let { presses.last().first + 400 }
            for (t in listOf(last - 200, last, last + 400)) out += obj("look" to t, "shown" to p.level(level, t))
            case("fn" to "pacer", "name" to name, "steps" to out)
        }
        pace("one press", listOf(1_000L to true)); pace("held down, a press every 50 ms", (0..12).map { 1_000L + it * 50 to true }); pace("up, then at once down", listOf(1_000L to true, 1_010L to true, 1_020L to false)); pace("slow ones", listOf(1_000L to true, 1_300L to true, 2_000L to false))
        case("fn" to "take", "name" to "nothing's waiting", "out" to StepPacer().take(5, 0))
        shared("consts", obj("gapMs" to StepPacer.GAP_MS, "settleMs" to StepPacer.SETTLE_MS, "standIn" to VolumeRules.STAND_IN, "standInMax" to VolumeRules.STAND_IN_MAX))
    }

    // --- Cast -----------------------------------------------------------------------------------

    @Test fun castWire() = record("media/cast-wire", listOf("cast/CastWire.kt"), "CastWire: a Cast v2 message as bytes, and back.") {
        fun m(s: String, d: String, n: String, p: String?) = CastMessage(s, d, n, p)
        for ((n, x) in listOf("a heartbeat" to m("sender-0", "receiver-0", CastProtocol.NS_HEARTBEAT, """{"type":"PING"}"""), "nothing in it" to m("", "", "", ""), "no payload is sent as an empty one" to m("a", "b", "c", null), "UTF-8" to m("a", "b", "c", "Ça ira ♪ 🎵"), "over 127 bytes: a longer length" to m("a", "b", "c", "x".repeat(130))))
            case("fn" to "frame", "name" to n, "message" to listOf(x.source, x.destination, x.namespace, x.payload), "out" to CastWire.frame(x), "back" to CastWire.decode(CastWire.encode(x)).let { listOf(it.source, it.destination, it.namespace, it.payload) })
        val over = CastWire.encode(m("", "", "", "")).size
        for (n in listOf(65_536, 65_537)) case("fn" to "size", "name" to "$n bytes in all", "payload" to n - over - 2, "out" to outcome { CastWire.frame(m("", "", "", "x".repeat(n - over - 2))).size })
        val ok = CastWire.encode(m("s", "d", "n", "{}"))
        for ((n, b) in listOf("cut short" to ok.copyOf(ok.size - 1), "cut inside a length" to ok.copyOf(4) + byteArrayOf(0x80.toByte()), "nothing" to ByteArray(0), "a field we don't know, of every kind" to ok + unhex("38054101020304050607084d010203045203414243"),
            "a kind there isn't" to ok + unhex("3b"), "a length past the end" to unhex("12ff01"), "a negative length" to unhex("12ffffffffffffffffff01"), "a varint too long" to unhex("08ffffffffffffffffffffff01"), "eight bytes, cut short" to unhex("410102"), "the same field twice: the last" to unhex("120161120162"),
            "binary payload" to unhex("28013a0201ff"), "text that isn't UTF-8" to unhex("1202c328")))
            case("fn" to "decode", "name" to n, "bytes" to b, "out" to outcome { CastWire.decode(b).let { listOf(it.source, it.destination, it.namespace, it.payload) } })
    }

    @Test fun castQueue() = record("media/cast-queue", listOf("cast/CastQueue.kt"), "CastQueue: what should follow the current song on a speaker, and what to send for it. The speaker's queue is [item id, key].") {
        val k = listOf("a", "b", "c", "d")
        for ((l, i, r) in listOf(Triple(k, 0, false), Triple(k, 2, false), Triple(k, 3, false), Triple(k, 3, true), Triple(k, 2, true), Triple(k.take(1), 0, true), Triple(k.take(2), 1, true), Triple(k, 4, true), Triple(k, -1, false), Triple(emptyList(), 0, false)))
            call("upcoming", null, obj("keys" to l, "index" to i, "repeatAll" to r), CastQueue.upcoming(l, i, r))
        call("upcoming", "five, of four, going round", obj("keys" to k, "index" to 1, "repeatAll" to true, "n" to 5), CastQueue.upcoming(k, 1, true, 5))
        val items = listOf(1 to "a", 2 to "b", 3 to "c")
        for ((n, c, u) in listOf(Triple("as it is", 1, listOf("b", "c")), Triple("one on", 2, listOf("c", "d")), Triple("another next", 1, listOf("x", "b")), Triple("the first still right", 1, listOf("b", "x")), Triple("the end", 3, emptyList()), Triple("nothing more", 1, emptyList()), Triple("not there", 9, listOf("b"))))
            call("plan", n, obj("items" to items, "current" to c, "upcoming" to u), CastQueue.plan(items, c, u)?.let { obj("remove" to it.remove, "insert" to it.insert) })
    }

    @Test fun castProtocol() = record("media/cast-protocol", listOf("cast/CastProtocol.kt"), "CastProtocol: every message sent to a speaker, and its replies read. Seconds are 64-bit, and only their value matters (0.5, 5e-1).") {
        val song = CastProtocol.Item("s1|k1", "http://192.0.2.7:4000/x/s1", "audio/flac", "First Song", "The Made-Ups", "Album One", "http://192.0.2.7:4000/x/art/1", 201)
        val bare = CastProtocol.Item("s2|k2", "http://192.0.2.7:4000/x/s2", "audio/mpeg", "Second", "", "", null, 0)
        shared("items", obj("song" to song, "bare" to bare))
        for ((n, m) in listOf(
            "item(song)" to CastProtocol.item(song), "item(bare)" to CastProtocol.item(bare), "item(song, autoplay false, from 61.5 s)" to CastProtocol.item(song, false, 61.5),
            "queueLoad(1, [song, bare], paused, from 61.5 s)" to CastProtocol.queueLoad(1, listOf(song, bare), false, 61.5, false), "queueLoad(2, [bare], playing, from 0, repeat one)" to CastProtocol.queueLoad(2, listOf(bare), true, 0.0, true),
            "queueInsert(3, 7, [bare])" to CastProtocol.queueInsert(3, 7, listOf(bare)), "queueRemove(4, 7, [1, 2])" to CastProtocol.queueRemove(4, 7, listOf(1, 2)), "queueRepeat(5, 7, one)" to CastProtocol.queueRepeat(5, 7, true), "queueRepeat(5, 7, off)" to CastProtocol.queueRepeat(5, 7, false),
            "queueJump(6, 7, item 2, 0 s)" to CastProtocol.queueJump(6, 7, 2, 0.0), "queueJump(6, 7, item 2, 9.25 s)" to CastProtocol.queueJump(6, 7, 2, 9.25), "queueItemIds(8, 7)" to CastProtocol.queueItemIds(8, 7), "queueItems(9, 7, [1])" to CastProtocol.queueItems(9, 7, listOf(1)),
            "mediaCommand(PAUSE, 10, 7)" to CastProtocol.mediaCommand("PAUSE", 10, 7), "seek(11, 7, 30 s)" to CastProtocol.seek(11, 7, 30.0), "setVolume(12, 0.4)" to CastProtocol.setVolume(12, 0.4), "setVolume(12, 1.5)" to CastProtocol.setVolume(12, 1.5),
            "launch(13)" to CastProtocol.launch(13), "stop(14, app-1)" to CastProtocol.stop(14, "app-1"), "type(CONNECT)" to CastProtocol.type("CONNECT"),
        )) case("fn" to "build", "name" to n, "out" to m)
        fun read(fn: String, n: String, json: String, f: (JsonObject) -> Any?) = case("fn" to fn, "name" to n, "in" to parse(json), "out" to outcome { f(parse(json) as JsonObject) })
        read("receiverStatus", "an app running", """{"status":{"applications":[{"appId":"CC1AD845","sessionId":"s","transportId":"t","x":1},{"appId":"E8C28D3C","sessionId":"s2"}],"volume":{"level":0.4,"muted":false,"stepInterval":0.05}}}""", CastProtocol::receiverStatus)
        read("receiverStatus", "nothing running", """{"status":{"volume":{"level":1,"muted":true}}}""", CastProtocol::receiverStatus); read("receiverStatus", "no volume", """{"status":{}}""", CastProtocol::receiverStatus); read("receiverStatus", "no status", "{}", CastProtocol::receiverStatus)
        read("mediaStatus", "playing", """{"status":[{"mediaSessionId":7,"playerState":"PLAYING","currentTime":12.5,"currentItemId":2,"media":{"contentId":"s1|k1","duration":201.3}}]}""", CastProtocol::mediaStatus)
        read("mediaStatus", "finished, with no media", """{"status":[{"mediaSessionId":7,"playerState":"IDLE","idleReason":"FINISHED"}]}""", CastProtocol::mediaStatus); read("mediaStatus", "says little", """{"status":[{"mediaSessionId":7}]}""", CastProtocol::mediaStatus)
        read("mediaStatus", "no session number", """{"status":[{"playerState":"PLAYING"}]}""", CastProtocol::mediaStatus); read("mediaStatus", "none", """{"status":[]}""", CastProtocol::mediaStatus)
        read("mediaStatus", "nulls", """{"status":[{"mediaSessionId":7,"playerState":null,"currentTime":null,"currentItemId":null,"media":null}]}""", CastProtocol::mediaStatus)
        read("mediaStatus", "a list where a number goes", """{"status":[{"mediaSessionId":7,"currentTime":[]}]}""", CastProtocol::mediaStatus)
        read("itemIds", "some", """{"itemIds":[1,2,"x",3]}""", CastProtocol::itemIds); read("itemIds", "none", "{}", CastProtocol::itemIds)
        read("itemKeys", "some", """{"items":[{"itemId":1,"media":{"contentId":"a"}},{"itemId":2},{"media":{"contentId":"c"}},5]}""", CastProtocol::itemKeys)
    }

    // --- Lyrics ---------------------------------------------------------------------------------

    private fun say(l: Lyrics?) = l?.let { obj("synced" to it.synced, "lines" to it.lines.map { x -> listOf(x.startMs, x.text) }) }

    @Test fun lyrics() = record("media/lyrics", listOf("data/Lyrics.kt"), "Lyrics: which set is shown, where a music note (a blank line) goes, and which line is lit. A line is [start in ms, text].") {
        fun set(synced: Boolean, vararg l: Pair<Long?, String>, offset: Long = 0) = StructuredLyrics(null, synced, offset, l.map { LyricLine(it.first, it.second) })
        val plain = set(false, null to "Plain  ", null to "words"); val timed = set(true, 9_000L to "second ", 5_000L to "first", 5_000L to "again")
        for ((n, s) in listOf("none" to emptyList(), "timed ones before plain" to listOf(plain, timed), "plain only" to listOf(plain), "nothing but blanks" to listOf(set(true, 1L to " ", 2L to "")), "a line without its time: not timed" to listOf(set(true, 1L to "a", null to "b")),
            "the offset makes them sooner" to listOf(set(true, 1_000L to "a", 100L to "b", offset = 500)), "said to be plain, with times" to listOf(set(false, 1L to "a"))))
            call("from", n, s.map { x -> obj("synced" to x.synced, "offset" to x.offset, "lines" to x.line.map { listOf(it.start, it.value) }) }, say(Lyrics.from(s)))
        for (t in listOf(null, " ", "\n One \r\n\n two\t\n", "a")) call("fromPlain", null, t, say(Lyrics.from(PlainLyrics(value = t))))
        fun l(vararg x: Pair<Long, String>) = Lyrics(x.map { Lyrics.Line(it.first, it.second) }, true)
        fun breaks(n: String, x: Lyrics, d: Long = 0) = call("withBreaks", n, obj("lyrics" to say(x), "durationMs" to d), say(x.withBreaks(d)))
        breaks("a long intro", l(5_000L to "a", 8_000L to "b")); breaks("a shorter one", l(4_999L to "a", 8_000L to "b")); breaks("a gap just long enough", l(0L to "abc", 9_300L to "b")); breaks("and one that isn't", l(0L to "abc", 9_299L to "b"))
        breaks("the file's own blank, long and short", l(0L to "a", 3_000L to "", 7_000L to "b", 9_000L to " ", 12_999L to "c")); breaks("blanks in a row", l(0L to "a", 3_000L to "", 5_000L to "", 9_000L to "b")); breaks("a blank first", l(0L to "", 9_000L to "a"))
        breaks("a long ending", l(0L to "a"), 60_000); breaks("an ending nobody knows the length of", l(0L to "a")); breaks("a blank at the end, briefly", l(0L to "a", 3_000L to ""), 6_000); breaks("a very long line is sung for nine seconds", l(0L to "x".repeat(200), 15_000L to "b")); breaks("not timed", Lyrics(listOf(Lyrics.Line(null, "a")), false), 60_000)
        for (t in listOf("", "abc", " abc ", "x".repeat(60), "x".repeat(61), "♪🎵")) call("sungMs", null, t, Lyrics.sungMs(t))
        val a = l(5_000L to "a", 8_000L to "", 20_000L to "b"); val b = l(5_000L to "", 8_000L to "a", 8_000L to "a2")
        for ((n, x) in listOf("starts with words" to a, "starts with a blank" to b)) { val at = listOf(-500L, 0, 4_999, 5_000, 7_999, 8_000, 15_000, 19_999, 20_000, 90_000)
            case("fn" to "at", "name" to n, "lyrics" to say(x), "positions" to at, "lineAt" to at.map(x::lineAt), "quietFor5s" to at.map { x.quietAt(it, 5_000) }) }
    }

    @Test fun online() = record("media/online-lyrics", listOf("data/OnlineLyrics.kt"), "OnlineLyricsRules: lrclib.net's replies, and which of them is the same song. Lines are [start in ms, text].") {
        for ((n, t) in listOf("plain" to "[00:01.00]One\n[00:02.5] Two \n[01:03]Three", "two times on a line" to "[00:09.00][00:01.00]Chorus\n[00:05.00]Verse", "tags and rubbish" to "[ar:Someone]\n[offset:500]\nno time\n[00:01.00]One", "colons for a point, and other lengths" to "[00:01:25]a\n[00:01.2]b\n[00:01.1234]c\n[00:01.]d",
            "blank lines are kept" to "[00:01.00]One\n[00:04.00]\n[00:09.00]Two", "only blanks" to "[00:01.00]\n[00:02.00] ", "nothing timed" to "One\nTwo", "" to "", "over an hour and over sixty" to "[61:01.00]a\n[00:75.00]b", "word times are left in" to "[00:01.00]<00:01.10>One", "Windows' line ends" to "[00:01.00]One\r\n[00:02.00]Two\r\n"))
            call("synced", n, t, say(OnlineLyricsRules.synced(t)))
        fun e(title: String, artist: String, d: Double, plain: String? = "words", synced: String? = null) = OnlineLyricsRules.Entry(title, artist, d, plain, synced)
        fun w(x: OnlineLyricsRules.Entry) = obj("trackName" to x.trackName, "artistName" to x.artistName, "seconds" to x.duration.toInt(), "tenths" to Math.round(x.duration * 10), "plainLyrics" to x.plainLyrics, "syncedLyrics" to x.syncedLyrics)
        val s = OnlineLyrics.Song(" First Song", "The Made-Ups", "Album One", 200); shared("song", obj("title" to s.title, "artist" to s.artist, "seconds" to s.seconds))
        val timed = "[00:01.00]One"
        for ((n, l) in listOf("the closest" to listOf(e("First Song", "The Made-Ups", 202.0), e("first song ", "the made-ups", 200.4), e("First Song", "The Made-Ups", 199.0)), "timed ones first" to listOf(e("First Song", "The Made-Ups", 200.0), e("First Song", "The Made-Ups", 203.0, synced = timed)),
            "too long by a tenth" to listOf(e("First Song", "The Made-Ups", 203.1)), "another title" to listOf(e("First Song (Live)", "The Made-Ups", 200.0)), "an artist among several, and part of one" to listOf(e("First Song", "The Made-Ups & Friends", 201.0), e("First Song", "Made-Ups", 200.0)),
            "another artist, and none" to listOf(e("First Song", "Someone", 200.0), e("First Song", " ", 200.0)), "nothing to show" to listOf(e("First Song", "The Made-Ups", 200.0, " ", "no times")), "instrumental" to listOf(e("First Song", "The Made-Ups", 200.0, null, null)), "none" to emptyList()))
            call("pick", n, l.map(::w), OnlineLyricsRules.pick(l, s)?.let { l.indexOf(it) })
        for ((n, t) in listOf("one" to """{"id":1,"trackName":"First Song","artistName":"The Made-Ups","duration":200.5,"instrumental":false,"plainLyrics":"One\n\n Two ","syncedLyrics":null}""", "both" to """{"plainLyrics":"One","syncedLyrics":"[00:01.00]One"}""", "timed, but empty" to """{"plainLyrics":"One","syncedLyrics":""}""", "neither" to "{}", "an error page" to "<html>"))
            call("read", n, t, outcome { say(OnlineLyricsRules.lyrics(OnlineLyricsRules.one(t))) })
        for (x in listOf(OnlineLyrics.Song("First Song", "The Made-Ups", "Album One", 200), OnlineLyrics.Song("FIRST SONG", "the made-ups", "Album One", 200), OnlineLyrics.Song("Ça ira", "", "", 0))) call("key", null, listOf(x.title, x.artist, x.album, x.seconds), x.key)
    }

    // --- Updates ----------------------------------------------------------------------------------

    @Test fun versions() = record("media/versions", listOf("update/Versions.kt", "update/Changelog.kt"), "Versions: names, codes, and the newest of GitHub's releases; Changelog: CHANGELOG.md read.") {
        for (v in listOf("1.22.0", "v1.22.0", " 1.22.0 ", "1.22.0-beta.1", "1.22.0-beta.98", "1.22.0-beta.99", "1.22.0-beta.0", "1.22.0-beta", "1.100.0", "1.0.100", "1.99.99", "0.0.0", "01.02.03", "1.22", "1.22.0.1", "V1.22.0", "1.22.0-BETA.1", "99999999999.0.0", "2147.0.0", ""))
            case("in" to v, "code" to Versions.parse(v)?.code, "beta" to Versions.isBeta(v), "base" to Versions.base(v))
        fun rel(tag: String?, draft: String? = "false", asset: String = "version.json", url: String = "https://releases.example/$tag") = "{" + listOfNotNull(tag?.let { "\"tag_name\":\"$it\"" }, draft?.let { "\"draft\":$it" }, """"assets":[{"name":"x.apk","browser_download_url":"https://releases.example/x"},{"name":"$asset","browser_download_url":"$url"}]""").joinToString(",") + "}"
        val ours = Versions.parse("1.21.0")!!.code
        for ((n, j) in listOf("the newest, whatever the order" to listOf(rel("v1.21.1"), rel("v1.22.0-beta.2"), rel("v1.22.0-beta.1")), "a release over its betas" to listOf(rel("v1.22.0-beta.9"), rel("v1.22.0")), "nothing newer" to listOf(rel("v1.21.0"), rel("v1.20.9"), rel("v1.21.0-beta.3")),
            "a draft, and one that doesn't say" to listOf(rel("v1.23.0", "true"), rel("v1.23.0", null)), "no version.json" to listOf(rel("v1.23.0", asset = "other.json")), "a tag that isn't a version, and none" to listOf(rel("nightly"), rel(null)), "none" to emptyList(), "not an object" to listOf("5", rel("v1.21.2"))))
            "[${j.joinToString(",")}]".let { call("newest", n, obj("releases" to parse(it), "ours" to ours), Versions.newest(it, ours)) }
        case("fn" to "newest", "name" to "not a list", "in" to obj("releases" to parse("{}"), "ours" to ours), "out" to outcome { Versions.newest("{}", ours) })
        val text = "# Changelog\n\n- not in a version\n\n## 1.2.0\n\nIntro.\n\n- **Bold** first\n  goes on\n\tand on\n- Second   \n\n  after a gap\nnot indented\n* not an item\n### Smaller\n## 1.1.0 \n## 1.0.0\r\n- Old\r\n"
        call("changelog", null, text, Changelog.parse(text))
        for (v in listOf("1.2.0", "1.1.0", "1.0.0", "9.9.9")) call("notes", null, v, Changelog.notes(text, v))
    }
}
