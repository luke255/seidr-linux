package eu.bradshaw.seidr.vectors

import eu.bradshaw.seidr.data.*
import eu.bradshaw.seidr.data.api.*
import eu.bradshaw.seidr.sync.*
import kotlinx.serialization.KSerializer
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Test
import java.time.LocalDate

private const val NOW = 1_800_000_000_000L
private const val DAY = 24 * 60 * 60_000L

/** A song and the like as the server would send it: what's at its default left out. */
private val terse = Json { encodeDefaults = false }
private fun <T> terse(s: KSerializer<T>, v: T) = terse.encodeToJsonElement(s, v) as JsonObject
/** `locked` is Seiðr's own, so it isn't in what's sent: said here when it's so. */
private fun said(s: Song) = JsonObject(terse(Song.serializer(), s) + (if (s.locked) mapOf("locked" to JsonPrimitive(true)) else emptyMap()))
private fun said(a: Album) = JsonObject(terse(Album.serializer(), a) + (if (a.song.isEmpty()) emptyMap() else mapOf("song" to j(a.song.map { said(it) }))))
private fun said(a: Artist) = JsonObject(terse(Artist.serializer(), a) + (if (a.album.isEmpty()) emptyMap() else mapOf("album" to j(a.album.map { said(it) }))))
private fun said(p: Playlist) = JsonObject(terse(Playlist.serializer(), p) + (if (p.entry.isEmpty()) emptyMap() else mapOf("entry" to j(p.entry.map { said(it) }))))

class LibraryRecorder : Recorder() {
    // --- Kids ---------------------------------------------------------------------------

    @Test fun kids() = record("library/kids", listOf("data/KidRules.kt"), "KidRules, made from `lists`: what a kid sees and may play. Songs and the rest are as the server sends them; `locked` is added when Seidr shows one disabled.") {
        fun s(id: String, album: String?, vararg artists: String, title: String = "Title $id") =
            Song(id, title, album?.let { "Album $it" }, artists.firstOrNull()?.let { "Artist $it" }, albumId = album, artistId = artists.firstOrNull(), artists = artists.map { ArtistRef(it, "Artist $it") }, coverArt = "mf-${id}_0", duration = 100)
        val ok = s("ok", "al1", "ar1", "ar2"); val title = s("title", "al2", "ar3"); val art = s("art", "al3", "ar4"); val both = s("both", "al4", "ar5"); val none = s("none", "al1", "ar1"); val alone = s("alone", "al9", "ar9")
        val lists = KidLists(listOf(KidRules.kidSong(ok)), listOf(KidRules.kidSong(title), KidRules.kidSong(both)), listOf(KidRules.kidSong(art), KidRules.kidSong(both)), listOf("k1", "k2", "k3"), mapOf("k1" to "2026-01-01|1"), listOf("p1"))
        shared("lists", full(KidLists.serializer(), lists))
        val k = KidRules(lists)
        val songs = listOf(ok, title, art, both, none, alone)
        for (x in songs) case("fn" to "song", "name" to x.id, "in" to said(x), "out" to k.song(x)?.let(::said), "heard" to said(k.heard(x)),
            "playable" to k.playable(x.id), "visible" to k.visible(x.id), "showTitle" to k.showTitle(x.id), "showArt" to k.showArt(x.id))
        case("fn" to "song", "name" to "heard, with nothing said of it", "in" to said(Song("bare")), "out" to k.song(Song("bare"))?.let(::said), "heard" to said(k.heard(Song("bare"))),
            "playable" to false, "visible" to false, "showTitle" to false, "showArt" to false)
        for (x in listOf(Album("al1", "One", "Artist ar1", artistId = "ar1", coverArt = "al-al1_0", songCount = 2, song = listOf(ok, none)), Album("al2", "Two", coverArt = "al-al2_0"), Album("al3", "Three", coverArt = "al-al3_0"), Album("al9", "Nine", coverArt = "al-al9_0")))
            call("album", x.id, said(x), k.album(x)?.let(::said))
        for (x in listOf(Artist("ar1", "One", "ar-ar1_0", 2, album = listOf(Album("al1", "One"), Album("al9", "Nine"))), Artist("ar2", "Two"), Artist("ar9", "Nine")))
            call("artist", x.id, said(x), k.artist(x)?.let(::said))
        for (x in listOf(Playlist("p1", "Bedtime", owner = "robin", coverArt = "pl-p1_0", songCount = 6, entry = songs), Playlist("p2", "No picture chosen", coverArt = "pl-p2_0"), Playlist("p3", " Seidr: Kids Approved ")))
            call("playlist", x.id, said(x), k.playlist(x)?.let(::said))
        for (x in listOf("ar1", "ar2", "ar3", "ar9")) call("artistPlayable", null, x, k.artistPlayable(x))
        for (x in listOf("al1", "al2", "al3", "al4", "al9")) call("albumArtShows", null, x, k.albumArtShows(x))
        for (c in listOf("mf-ok_65a1b2c3", "mf-ok", "mf-title_0", "mf-art_0", "mf-none_0", "al-al1_0", "al-al2_0", "dc-al3:2", "dc-al3:2_65a1b2c3", "dc-al2:1", "pl-p1_0", "pl-p2_0", "ar-ar1_0", "ok", "", "MF-ok"))
            call("coverAllowed", null, c, k.coverAllowed(c))
        for ((n, p) in listOf("the grown-up's own" to Playlist("1", KidRules.APPROVED, owner = "robin"), "spelled another way" to Playlist("1", " ${KidRules.APPROVED}", owner = " ROBIN "), "someone else's" to Playlist("1", KidRules.APPROVED, owner = "kit"),
            "nobody's" to Playlist("1", KidRules.APPROVED), "another case" to Playlist("1", KidRules.APPROVED.lowercase(), owner = "robin"), "another list" to Playlist("1", KidRules.SAFE_ART, owner = "robin")))
            call("trusted", n, obj("playlist" to said(p), "name" to KidRules.APPROVED, "owner" to "robin"), KidRules.trusted(p, KidRules.APPROVED, "robin"))
        for (x in listOf(ok, Song("x", artistId = "a", artists = listOf(ArtistRef(null, "?"), ArtistRef("b"), ArtistRef("a"))), Song("y"))) call("kidSong", x.id, said(x), full(KidSong.serializer(), KidRules.kidSong(x)))
        val empty = KidRules(KidLists())
        case("fn" to "nothing approved", "in" to songs.map { it.id }, "songs" to empty.songs(songs).size, "cover" to empty.coverAllowed("mf-ok"))
    }

    // --- Settings that follow someone -------------------------------------------------------

    @Test fun synced() = record("library/synced", listOf("data/SyncedRules.kt"),
        "SyncedRules: how settings from several places are put together. A setting is written `v` (its value; null: taken back) and `t` (when it was chosen). `ours` is the names this device speaks for.") {
        fun m(s: String): Map<String, SyncedValue> = (parse(s) as JsonObject).mapValues { Json.decodeFromJsonElement(SyncedValue.serializer(), it.value) }
        fun o(m: Map<String, SyncedValue>) = JsonObject(m.toSortedMap().mapValues { full(SyncedValue.serializer(), it.value) })
        for ((n, a, b) in listOf(
            Triple("the newer of each", """{"theme":{"v":"teal","t":5},"grid":{"v":true,"t":9}}""", """{"theme":{"v":"red","t":6},"grid":{"v":false,"t":8}}"""),
            Triple("from the same moment: the first's", """{"theme":{"v":"teal","t":5}}""", """{"theme":{"v":"red","t":5}}"""),
            Triple("only one has it", """{"a":{"v":1,"t":5}}""", """{"b":{"v":2,"t":1}}"""),
            Triple("taking something back is a choice", """{"theme":{"v":"teal","t":5}}""", """{"theme":{"v":null,"t":6}}"""),
            Triple("plays are put together one by one", """{"played":{"v":{"p1":10,"p2":20},"t":20}}""", """{"played":{"v":{"p1":15,"p3":5},"t":15}}"""),
            Triple("plays in one of them", """{"played":{"v":{"p1":10},"t":20}}""", "{}"),
            Triple("plays, some of them unreadable", """{"played":{"v":{"p1":10,"p2":"x","p3":"7","p4":1.5},"t":2}}""", """{"played":{"v":"nonsense","t":9}}"""),
        )) call("merge", n, obj("first" to parse(a), "second" to parse(b)), o(SyncedRules.merge(m(a), m(b))))
        val many = (1L..45L).associate { "p%02d".format(it) to (it * 7 % 30) }
        call("plays", "forty at most, the latest; between equals, by id", many, SyncedRules.plays(many))
        val hour = SyncedRules.APART_MS
        fun doc(at: Long, theme: String, extra: Map<String, SyncedValue> = emptyMap()) = SyncedDoc(at = at, set = mapOf("theme" to SyncedValue(JsonPrimitive(theme), at)) + extra)
        fun whole(c: SyncedComment?) = c?.let { obj("now" to full(SyncedDoc.serializer(), it.now), "before" to it.before.map { d -> full(SyncedDoc.serializer(), d) }) }
        val red = mapOf("theme" to SyncedValue(JsonPrimitive("red"), NOW)); val played = mapOf(SyncedRules.PLAYED to SyncedValue(SyncedRules.plays(mapOf("p" to 1L)), NOW))
        for ((n, was) in listOf("the first" to null, "a change: what was there is put aside" to SyncedComment(doc(NOW - 5 * hour, "teal")),
            "within the hour of the last one put aside" to SyncedComment(doc(NOW - 5, "teal"), listOf(doc(NOW - hour + 1, "blue"))), "an hour after" to SyncedComment(doc(NOW - 5, "teal"), listOf(doc(NOW - hour, "blue"))),
            "one put aside in the future" to SyncedComment(doc(NOW - 5, "teal"), listOf(doc(NOW + 1, "blue"))), "no more than two are kept" to SyncedComment(doc(NOW - 5, "teal"), listOf(doc(3, "blue"), doc(2, "pink"))),
            "the same choices" to SyncedComment(SyncedDoc(at = 1, set = red)), "only plays before" to SyncedComment(SyncedDoc(at = 1, set = played)), "plays aren't put aside" to SyncedComment(doc(1, "teal", played))))
            call("next", n, obj("was" to whole(was), "next" to o(red), "now" to NOW), whole(SyncedRules.next(was, red, NOW)))
        val ours = setOf("theme", "grid", "sort"); val known = """{"theme":{"v":"teal","t":500},"grid":{"v":true,"t":5},"new":{"v":1,"t":5}}"""
        for ((n, a) in listOf(
            "nothing's changed" to Said(known, """{"theme":"teal","grid":true}"""), "one chosen, one taken back" to Said(known, """{"theme":"red"}"""), "a new one, and one that isn't ours" to Said(known, """{"theme":"teal","grid":true,"sort":"name","wifi":true}"""),
            "this clock's behind: just past what it replaces" to Said(known, """{"theme":"red","grid":true}""", now = 100), "the first time, what's here is old" to Said(known, """{"theme":"red","sort":"name"}""", first = true),
            "taken back already" to Said("""{"theme":{"v":null,"t":5}}""", "{}"))) {
            val local = parse(a.local) as JsonObject
            call("note", n, obj("known" to parse(a.known), "local" to local, "ours" to ours, "now" to a.now, "firstTime" to a.first), o(SyncedRules.note(m(a.known), local, { it in ours }, a.now, a.first)))
        }
        for ((n, a) in listOf("nothing" to Said(known, """{"theme":"teal","grid":true}"""), "a new value, and back to the default" to Said("""{"theme":{"v":"red","t":1},"grid":{"v":null,"t":1},"new":{"v":1,"t":1},"sort":{"v":null,"t":1}}""", """{"theme":"teal","grid":true}""")))
            call("changes", n, obj("local" to parse(a.local), "target" to parse(a.known), "ours" to ours), SyncedRules.changes(parse(a.local) as JsonObject, m(a.known)) { it in ours })
        shared("consts", obj("version" to SyncedRules.VERSION, "keep" to SyncedRules.KEEP, "apartMs" to SyncedRules.APART_MS, "inherited" to SyncedRules.INHERITED))
    }
    private data class Said(val known: String, val local: String, val now: Long = 1_000, val first: Boolean = false)

    // --- Smart playlists --------------------------------------------------------------------

    @Test fun smart() = record("library/smart-rules", listOf("data/SmartRules.kt"),
        "SmartRules: a smart playlist's rules, read and written back. `json` and `back` are text, as it's compared: numbers must keep their spelling (1.50, 1e3), so Rust's parser needs arbitrary precision. " +
            "The order of keys doesn't matter; `back` has Android's.") {
        shared("fields", SmartField.entries.map { obj("key" to it.key, "type" to it.type, "ops" to it.ops.map { o -> o.key }, "sortable" to it.sortable) })
        shared("ops", SmartOp.entries.map { obj("key" to it.key, "shape" to it.shape) })
        for ((n, t) in listOf(
            "an ordinary one" to """{"all":[{"contains":{"artist":"made"}},{"gt":{"year":1999}}],"sort":"-playcount,title","limit":50}""",
            "any" to """{"any":[{"is":{"loved":true}}]}""",
            "groups in groups" to """{"all":[{"any":[{"is":{"genre":"Rock"}},{"all":[{"inTheLast":{"dateadded":30}},{"notInPlaylist":{"id":"pl1"}}]}]}]}""",
            "every shape" to """{"all":[{"inTheRange":{"year":[1990,1999]}},{"inTheRange":{"dateadded":["2020-01-01","2020-12-31"]}},{"inTheLast":{"lastplayed":"7"}},{"before":{"releasedate":"2001-02-03"}},{"isNot":{"compilation":"false"}}]}""",
            "names in another case" to """{"all":[{"gt":{"originalYear":1999}},{"Is":{"title":"x"}}]}""",
            "a field and a test we don't know" to """{"all":[{"is":{"rgtrackgain":1}},{"soundsLike":{"title":"x"}}]}""",
            "a test that doesn't suit the field" to """{"all":[{"gt":{"title":"x"}},{"contains":{"year":19}},{"is":{"id":"pl1"}}]}""",
            "values of the wrong kind" to """{"all":[{"is":{"title":5}},{"is":{"year":"abc"}},{"is":{"loved":"yes"}},{"inTheRange":{"year":[1990]}},{"inTheLast":{"dateadded":-1}},{"before":{"dateadded":"last week"}},{"is":{"title":null}},{"inPlaylist":{"id":""}}]}""",
            "not a rule at all" to """{"all":[5,"x",null,[],{},{"is":{"title":"a","album":"b"}},{"is":{"title":"a"},"gt":{"year":1}},{"is":"title"},{"all":{"title":"a"}}]}""",
            "keys we don't know" to """{"all":[{"is":{"title":"x"}}],"order":"desc","offset":10,"limitPercent":5,"new":{"a":[1,2]},"sort":"title"}""",
            "spelling of numbers" to """{"all":[{"gt":{"year":1.50}},{"gt":{"year":1e3}},{"lt":{"playcount":123456789012345678901234567890}},{"is":{"rating":-0}},{"is":{"bpm":120.0}}],"offset":1.10}""",
            "text to keep" to """{"all":[{"is":{"title":"Ça \"ira\" \/ \u266a \n"}}]}""",
            "a limit that isn't a whole number" to """{"all":[{"is":{"title":"x"}}],"limit":10.5}""", "a limit in quotes" to """{"all":[{"is":{"title":"x"}}],"limit":"10"}""", "a sort that isn't text" to """{"all":[{"is":{"title":"x"}}],"sort":5}""",
            "both all and any" to """{"all":[],"any":[]}""", "neither" to """{"sort":"title"}""", "all isn't a list" to """{"all":{"is":{"title":"x"}}}""", "nothing in it" to """{"all":[]}""", "a group with nothing in it" to """{"all":[{"is":{"title":"x"}},{"any":[]}]}""",
            "missing or there" to """{"all":[{"isMissing":{"genre":true}},{"isPresent":{"bpm":"true"}},{"isMissing":{"genre":false}},{"isMissing":{"year":true}}]}""",
            "a share of more than all" to """{"all":[{"is":{"title":"x"}}],"limitPercent":101}""",
            "a limit of nought" to """{"all":[{"is":{"title":"x"}}],"limit":0}""",
        )) {
            val c = SmartRules.parse(parse(t) as JsonObject)
            if (c == null) { case("fn" to "parse", "name" to n, "json" to t, "back" to null); continue }
            // Every rule in the order they're met, and what the editor makes of each.
            val rows = mutableListOf<JsonElement>()
            fun walk(g: RuleGroup, path: List<Int>) { g.items.forEachIndexed { i, x ->
                val p = path + i
                when (x) {
                    is RuleGroup -> { rows += obj("path" to p, "is" to "group", "any" to x.any); walk(x, p) }
                    is Rule -> rows += obj("path" to p, "is" to "rule", "field" to x.smartField?.key, "op" to x.smartOp?.key, "understood" to x.understood,
                        "value" to x.smartField?.let { f -> x.smartOp?.let { o -> SmartValue.read(f.type, o, x.value) } })
                    is RawRule -> rows += obj("path" to p, "is" to "raw")
                }
            } }
            walk(c.root, emptyList())
            case("fn" to "parse", "name" to n, "json" to t, "back" to c.toJson().toString(), "any" to c.root.any, "sort" to c.sort, "limit" to c.limit, "extra" to c.extra.keys, "ruleCount" to c.ruleCount, "problem" to SmartRules.problem(c), "rows" to rows)
        }
        fun criteria(sort: String?, order: String? = null) = SmartRules.parse(JsonObject(mapOf("all" to j(emptyList<Int>())) + listOfNotNull(sort?.let { "sort" to JsonPrimitive(it) }, order?.let { "order" to JsonPrimitive(it) })))!!
        for ((s, o) in listOf("title" to null, "-year,+title" to null, " - year , , title" to null, "--year,+-title" to null, "title,-year" to "desc", "title" to "DESC", "title" to "asc", null to null, "" to null)) {
            val c = criteria(s, o)
            case("fn" to "sortKeys", "sort" to s, "order" to o, "out" to c.sortKeys, "written" to c.withSort(c.sortKeys).toJson().toString())
        }
        fun value(field: SmartField, op: SmartOp, json: String) = SmartValue.read(field.type, op, parse(json)).let { case("fn" to "value", "field" to field.key, "op" to op.key, "json" to json, "out" to it, "written" to it?.let(SmartValue::write)?.toString()) }
        for (x in listOf("5", "5.0", "5.5", "\"5\"", "\" 5 \"", "\"5.50\"", "\"1e3\"", "\"5d\"", "\"0x10p0\"", "\"\"", "-0.0", "1e15", "999999999999999", "0.1", "1e-7", "1e21", "true", "null", "[5]", "{}")) value(SmartField.YEAR, SmartOp.IS, x)
        for (x in listOf("\"2026-01-05\"", "\" 2026-01-05 \"", "\"2026-01-05T10:00:00Z\"", "\"2026-02-30\"", "\"2024-02-29\"", "\"2026-1-5\"", "20260105", "\"\"")) value(SmartField.DATE_ADDED, SmartOp.BEFORE, x)
        for (x in listOf("30", "\"30\"", "\" 30 \"", "\"+30\"", "30.0", "-1", "0", "99999999999", "\"a\"")) value(SmartField.DATE_ADDED, SmartOp.IN_THE_LAST, x)
        for (x in listOf("true", "false", "\"true\"", "\"TRUE\"", "\"1\"", "1", "\" true\"")) value(SmartField.LOVED, SmartOp.IS, x)
        for (x in listOf("[1990,\"1999\"]", "[1990]", "[1,2,3]", "[1,\"x\"]", "5")) value(SmartField.YEAR, SmartOp.IN_THE_RANGE, x)
        val today = LocalDate.of(2024, 2, 29)
        for ((f, o) in listOf(SmartField.ARTIST to SmartOp.CONTAINS, SmartField.YEAR to SmartOp.IS, SmartField.ORIGINAL_YEAR to SmartOp.IN_THE_RANGE, SmartField.RATING to SmartOp.GT, SmartField.DATE_ADDED to SmartOp.AFTER, SmartField.DATE_ADDED to SmartOp.IN_THE_LAST,
            SmartField.DATE_ADDED to SmartOp.IN_THE_RANGE, SmartField.LOVED to SmartOp.IS, SmartField.PLAYLIST to SmartOp.IN_PLAYLIST))
            call("default", null, obj("field" to f.key, "op" to o.key, "today" to today), SmartRules.toJson(SmartValue.default(f, o, today)).toString())
        fun rule(op: String, field: String, v: String) = Rule(op, field, parse(v))
        for ((n, r, o) in listOf(Triple("the value carries over", rule("is", "Title", "\"x\""), SmartOp.CONTAINS), Triple("days stay days", rule("inTheLast", "dateadded", "7"), SmartOp.NOT_IN_THE_LAST),
            Triple("a field we don't know stays", rule("is", "zzz", "1"), SmartOp.IS_NOT), Triple("another shape starts afresh", rule("gt", "rating", "3"), SmartOp.IN_THE_RANGE), Triple("a test we don't know starts afresh", rule("near", "rating", "3"), SmartOp.GT)))
            call("changeOp", n, obj("rule" to SmartRules.toJson(r).toString(), "op" to o.key), SmartRules.toJson(SmartValue.changeOp(r, o)).toString())
        // Edits by path.
        val start = SmartRules.parse(parse("""{"all":[{"is":{"title":"a"}},{"any":[{"is":{"title":"b"}},{"is":{"title":"c"}}]}]}""") as JsonObject)!!.root
        shared("tree", SmartRules.toJson(start))
        val x = Rule("is", "title", JsonPrimitive("x"))
        for (p in listOf(emptyList(), listOf(0), listOf(1), listOf(1, 1), listOf(1, 9), listOf(0, 0), listOf(9)))
            case("fn" to "edit", "path" to p, "at" to SmartRules.at(start, p)?.let(SmartRules::toJson), "replace" to SmartRules.toJson(SmartRules.replace(start, p, x)), "remove" to SmartRules.toJson(SmartRules.remove(start, p)), "append" to SmartRules.toJson(SmartRules.append(start, p, x)))
    }

    // --- Built-in playlists -----------------------------------------------------------------

    @Test fun stock() = record("library/stock", listOf("data/Stock.kt"), "StockRules: Anthems, Hot and Rediscover, from someone's plays. `now` is the time in every case. A song is written [id, plays, last]; a play in the log [id, at].") {
        shared("now", NOW)
        shared("lists", Stock.entries.map { obj("name" to it, "key" to it.key, "sourceId" to it.sourceId, "least" to if (it in Stock.PLAYED) StockRules.least(it) else null) })
        shared("consts", obj("size" to StockRules.SIZE, "hotMs" to StockRules.HOT_MS, "restMs" to StockRules.REST_MS))
        fun p(id: String, n: Long, last: Long?) = StockRules.Played(id, n, last)
        fun w(l: List<StockRules.Played>) = l.map { listOf(it.songId, it.plays, it.last) }
        val rest = NOW - StockRules.REST_MS
        for (s in listOf(Stock.ANTHEMS, Stock.REDISCOVER)) for (x in listOf(p("a", 1, 1), p("a", 2, 1), p("a", 4, 1), p("a", 5, 1), p("a", 5, null), p("a", 5, rest), p("a", 5, rest + 1), p("a", 2, null)))
            call("fits", null, obj("list" to s.key, "song" to w(listOf(x))[0]), StockRules.fits(s, x, NOW))
        val l = listOf(p("b", 3, 50), p("a", 3, 50), p("c", 3, null), p("d", 9, null), p("e", 3, 60), p("B", 3, 50), p("f", 3, 0))
        call("rank", "most plays, then the latest, then by id (unknown counts as 0)", w(l), w(StockRules.rank(l)).map { it[0] })
        val fifty = (1..50).map { p("s$it", 100L - it, 1) }
        for ((n, a) in listOf("fewer than fifty" to (fifty.take(49) to 10L), "fifty, and the next might be level with the last" to (fifty to 50L), "fifty, and below the last" to (fifty to 49L), "down to nothing of interest" to (fifty.take(3) to 1L), "just at the least" to (fifty.take(3) to 2L)))
            call("settled", n, obj("list" to "anthems", "plays" to a.first.map { it.plays }, "lowest" to a.second), StockRules.settled(Stock.ANTHEMS, a.first, a.second))
        call("settled", "Rediscover stops at five", obj("list" to "rediscover", "plays" to listOf(9), "lowest" to 4), StockRules.settled(Stock.REDISCOVER, listOf(p("a", 9, 1)), 4))
        val log = listOf("a" to 1L, "a" to 5L, "b" to 2L, "c" to 3L, "c" to 3L, "d" to 90 * DAY, "d" to 1L, "e" to 90 * DAY - 1, "e" to 9L, "b" to 91 * DAY, "f" to -5L, "f" to 7L).map { (id, ago) -> StockRules.Play(id, NOW - ago) }
        call("hot", null, log.map { listOf(it.songId, it.at) }, w(StockRules.hot(log, NOW)))
    }

    // --- Sync -------------------------------------------------------------------------------

    @Test fun sync() = record("library/sync", listOf("sync/SyncPlanner.kt"), "SyncPlanner: what's claimed, whether a fetch may be believed, and what happens to files. A file is [id, done, size, suffix]; a track the server has is [id, size, suffix].") {
        for ((n, s, c) in listOf(Triple("some of each", "a b c", "b d"), Triple("twice in the playlist is one claim", "a a b", "a"), Triple("the same", "a b", "b a"), Triple("empty now", "", "a b"), Triple("new", "a b", ""))) {
            val f = { x: String -> x.split(' ').filter { it.isNotEmpty() } }
            call("diffClaims", n, obj("server" to f(s), "current" to f(c)), SyncPlanner.diffClaims(f(s), f(c)).let { obj("add" to it.add, "remove" to it.remove, "isEmpty" to it.isEmpty) })
        }
        for (fetched in listOf(0, 1, 5)) for (reported in listOf(null, 0, 1, 5, 6)) for (claims in listOf(0, 3)) for (confirmed in listOf(false, true))
            call("isTrustworthy", null, listOf(fetched, reported, claims, confirmed), SyncPlanner.isTrustworthy(fetched, reported, claims, confirmed))
        val files = listOf(LocalFile("same", true, 10, "flac"), LocalFile("case", true, 10, "FLAC"), LocalFile("grown", true, 10, "flac"), LocalFile("suffix", true, 10, "mp3"), LocalFile("nosize", true, 10, "flac"), LocalFile("queued", false, 0, "flac"),
            LocalFile("unknown", true, 10, "flac"), LocalFile("unclaimed", true, 10, "flac"), LocalFile("unclaimedQueued", false, 0, "flac"), LocalFile("playing", true, 10, "flac"))
        val known = listOf(ServerTrack("same", 10, "flac"), ServerTrack("case", 10, "flac"), ServerTrack("grown", 11, "flac"), ServerTrack("suffix", 10, "flac"), ServerTrack("nosize", 0, "flac"), ServerTrack("queued", 5, "flac"),
            ServerTrack("new", 7, "flac"), ServerTrack("unclaimedNew", 7, "flac"), ServerTrack("unclaimed", 99, "flac"))
        val claimed = linkedSetOf("same", "case", "grown", "suffix", "nosize", "queued", "unknown", "new", "newUnknown")
        fun plan(n: String, c: Set<String>, f: List<LocalFile>, playing: Set<String>) = SyncPlanner.planFiles(c, f, known.associateBy { it.id }, playing).let { p ->
            call("planFiles", n, obj("claimed" to c, "files" to f.map { listOf(it.trackId, it.done, it.size, it.suffix) }, "known" to known.map { listOf(it.id, it.size, it.suffix) }, "protected" to playing),
                obj("queue" to p.queue.map { it.id }, "redownload" to p.redownload.map { it.id }, "delete" to p.delete, "deferred" to p.deferred)) }
        plan("one of each", claimed, files, setOf("playing")); plan("nothing claimed, nothing playing", emptySet(), files.take(2), emptySet()); plan("no files yet", claimed, emptyList(), setOf("same"))
    }

    @Test fun edits() = record("library/edits", listOf("sync/EditResolver.kt"), "EditResolver: a playlist edit put to a fresh list. Lists are song ids; null is a conflict, or nothing to do.") {
        fun l(s: String) = s.split(' ').filter { it.isNotEmpty() }
        for ((f, id, hint) in listOf(Triple("a b c", "b", 1), Triple("a b c", "b", 0), Triple("a b c", "b", null), Triple("b a b c b", "b", 3), Triple("b a b c b", "b", 1), Triple("b a a b", "b", 9), Triple("b a b", "b", null), Triple("a c", "b", 1), Triple("", "b", 0), Triple("a b", "b", -1)))
            call("removeIndex", null, obj("fresh" to l(f), "song" to id, "hint" to hint), EditResolver.removeIndex(l(f), id, hint))
        for ((f, a) in listOf("a b c" to "c", "a b a" to "a", "a a a" to "a a", "a b c d" to "d b", "a b" to "x", "a b" to "", "a" to "a a")) call("undoAdd", null, obj("fresh" to l(f), "added" to l(a)), EditResolver.undoAdd(l(f), l(a)))
        for ((s, a, b) in listOf(Triple("a b c d", 0, 2), Triple("a b c d", 3, 0), Triple("a b c d", 1, 1), Triple("a b c d", 0, 4), Triple("a b c d", -1, 0), Triple("a b c", 0, 2))) call("move", null, obj("fresh" to l("a b c d"), "seen" to l(s), "from" to a, "to" to b), EditResolver.move(l("a b c d"), l(s), a, b))
        for ((f, s, d) in listOf(Triple("a b c", "a b c", "c a b"), Triple("a b c", "a b c", "a b"), Triple("a b c", "a b c", "a b x"), Triple("a c b", "a b c", "c a b"), Triple("a a b", "a a b", "b a a"), Triple("a a b", "a a b", "b b a")))
            call("reorder", null, obj("fresh" to l(f), "seen" to l(s), "desired" to l(d)), EditResolver.reorder(l(f), l(s), l(d)))
        for ((f, b) in listOf("a c b" to "a b c", "a b c" to "a b c", "a c b d" to "a b c", "a c" to "a b c", "a b a" to "a a b")) call("undoRemove", null, obj("fresh" to l(f), "before" to l(b)), EditResolver.undoRemove(l(f), l(b)))
    }

    @Test fun covers() = record("library/covers", listOf("sync/MusicFiles.kt"), "Cover ids: stableCoverId (what a saved cover goes by) and isVersionedCoverId, and albumCoverIdFor.") {
        for (c in listOf("al-4gH2_65a1b2c3", "al-4gH2_0", "al-4gH2_65A1B2C3", "al-4gH2_65a1b2c", "al-4gH2_0123456789abcdef", "mf-x_65a1b2c3_65a1b2c4", "dc-4gH2:1", "dc-4gH2_2", "dc-4gH2:12_65a1b2c3", "dc-4gH2", "dc-4g-H2:1", "pl-9_65a1b2c3", "1234", "", "_65a1b2c3"))
            case("in" to c, "stable" to stableCoverId(c), "versioned" to isVersionedCoverId(c))
        for ((c, a) in listOf("mf-1_0" to "9", "al-9_0" to "9", "dc-9:1" to "9", null to "9", "mf-1_0" to null)) call("albumCoverIdFor", null, listOf(c, a), albumCoverIdFor(c, a))
    }

    // --- Order ------------------------------------------------------------------------------

    @Test fun sorting() = record("library/sorting", listOf("data/TrackSort.kt", "data/NameOrder.kt"),
        "TrackSort and TrackOrder: `songs` in each order, as indexes into them; and nameOrder. Android sorts names by ICU's rules for the app's language, a desktop's Java by older ones of its own: " +
            "so names here are single words where both agree (`icu.mjs` checks), and spaces, punctuation and other scripts have to be recorded on a device.") {
        fun s(t: String, artist: String?, album: String?, track: Int? = null, disc: Int? = null, year: Int? = null, plays: Long? = null, shown: String? = null) = Song(t.lowercase(), t, album, artist, shown, track = track, discNumber = disc, year = year, playCount = plays)
        val songs = listOf(s("Zebra", "Mint", "Oak", 2, 1, 2001, 5), s("apple", "mint", "Oak", 1, 1, 2001), s("Éclair", "Basil", "Ash", 1, 2, 1999, 50), s("eclipse", "Basil", "Ash", 9, 1, null, 0), s("Apple", "Thyme", null, null, null, 2020, 5),
            s("mango", null, "Elm", 1, 1, 2020, 7), s("Mango", "Sage", "Elm", 1, 1, 0, 7, shown = "Aniseed"), s("mango", null, "Elm", 1, 1, 2020, 7, shown = " "))
        shared("songs", songs.map(::said))
        for (t in TrackSort.entries) for (d in listOf(false, true)) case("fn" to "sort", "key" to TrackOrder(t, d).key, "first" to (t.firstDescending == d), "out" to t.sort(songs, d).map { it.index })
        val names = listOf("zoo", "Zoo", "apple", "Äpple", "applet", "éclair", "Eclair", "eclipse", "naïve", "naive", "Ñandu", "nab", "", "b")
        call("nameOrder", null, names, names.sortedWith(nameOrder { it }))
        for ((a, b) in listOf("Eclair" to "éclair", "eclair" to "Eclair", "naive" to "naïve", "a" to "b", "Z" to "a", "" to "a")) call("nameCompare", null, listOf(a, b), Integer.signum(nameOrder<String> { it }.compare(a, b)))
        for (k in listOf(null, "title", "title:desc", "title:asc", "year", "plays", "plays:asc", "custom", "custom:desc", "TITLE", "nope:desc", "", "year:down")) call("orderOf", null, k, TrackOrder.of(k, TrackOrder(TrackSort.ARTIST)).key)
        for ((a, b) in listOf("title:asc" to TrackSort.TITLE, "title:desc" to TrackSort.TITLE, "title:asc" to TrackSort.PLAYS, "plays:desc" to TrackSort.YEAR)) call("pick", null, listOf(a, b.key), TrackOrder.of(a).pick(b).key)
    }

    // --- Locks ------------------------------------------------------------------------------

    @Test fun locks() = record("library/locks", listOf("data/Locks.kt"), "LockRules: a PIN's (or a remote's buttons') hash, PBKDF2-HMAC-SHA256; which codes are allowed; and the waits after wrong ones.") {
        val salt = Chance.bytes("lock salt", 16)
        for (c in listOf("1234", "0000", "UUDDLRLR", "")) case("fn" to "hash", "code" to c, "salt" to salt, "out" to outcome { LockRules.hash(c, salt) })
        for ((k, c) in listOf(LockKind.PIN to "1234", LockKind.PIN to "123", LockKind.PIN to "12345", LockKind.PIN to "12a4", LockKind.PIN to "١٢٣٤", LockKind.BUTTONS to "UDLR", LockKind.BUTTONS to "", LockKind.BUTTONS to LockRules.BUTTONS, LockKind.BUTTONS to "u", LockKind.BUTTONS to "O"))
            call("valid", null, listOf(k, c), LockRules.valid(k, c))
        call("waitAfter", "wrong tries from 0 to 60, in ms", (0..60).toList(), (0..60).map { LockRules.waitAfter(it) })
        shared("buttons", LockRules.BUTTONS)
    }
}
