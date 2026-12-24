package eu.bradshaw.seidr.ui.wrapped

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import eu.bradshaw.seidr.data.*
import eu.bradshaw.seidr.data.api.Playlist
import eu.bradshaw.seidr.data.api.Song
import eu.bradshaw.seidr.vectors.*
import kotlinx.serialization.json.JsonObject
import org.junit.Test
import java.time.LocalDate
import java.time.ZoneId

/** In Android's package, as a year's look is only for there. */
class WrappedRecorder : Recorder() {
    private fun h(c: Color) = "%06x".format(c.toArgb() and 0xFFFFFF)
    private fun b(vararg f: Float) = f.joinToString(" ") { "%08x".format(it.toRawBits()) }

    @Test fun years() = record("wrapped/years", listOf("ui/wrapped/WrappedYear.kt", "ui/theme/Palette.kt"),
        "Each year's look, 1900 to 2199, which must never change. Colours are rrggbb; numbers are 32-bit floats' bits. A ribbon: ax ay bx by width, 1 for a tail, its colours. A flake: x y size turn fall spin, its colour. " +
            "Use the `libm` crate for hypot, sin and cos: glibc's hypot is a colour out for 2105 and 2147.") {
        for (y in 1900..2199) { val w = WrappedYear.of(y)
            case("year" to y, "ground" to h(w.ground), "card" to h(w.card), "ink" to h(w.ink), "accents" to listOf(w.pink, w.orange, w.yellow, w.sky, w.blue).joinToString(" ") { h(it.colour) }, "brightWords" to w.brightWords.joinToString(" ", transform = ::h),
                "lettering" to w.lettering.joinToString(" ", transform = ::h), "confetti" to w.confetti, "wave" to w.wave, "phase" to b(w.phase), "pitch" to b(w.pitch),
                "ribbons" to w.ribbons.map { r -> b(r.a.x, r.a.y, r.b.x, r.b.y, r.width) + (if (r.tail) " 1 " else " 0 ") + r.colours.joinToString(" ", transform = ::h) },
                "flakes" to w.flakes.map { f -> b(f.x, f.y, f.size, f.turn, f.fall, f.spin) + " " + h(f.colour) }) }
    }

    private val today = LocalDate.of(2027, 1, 10)

    @Test fun stats() = record("wrapped/stats", listOf("data/Wrapped.kt"), "WrappedRules: which playlists are a Wrapped!, and the stats in their comments. `today` is the date in every case. The comments are text, as they'd come.") {
        shared("today", today)
        val top = """"topSongs":[{"id":"s1","title":"First Song","artist":"The Made-Ups","plays":40},{"id":"s2","title":"Second Song"}]"""
        fun p(name: String, comment: String?, owner: String? = "robin", id: String = "w", created: String? = null) = Playlist(id, name, comment, owner, created = created)
        fun say(p: Playlist) = obj("id" to p.id, "name" to p.name, "owner" to p.owner, "comment" to p.comment, "created" to p.created)
        fun say(s: WrappedStats?) = s?.let { obj("from" to it.from, "to" to it.to, "final" to it.final, "minutes" to it.minutes, "genres" to it.genres, "topSongs" to it.topSongs, "topArtists" to it.topArtists, "topAlbums" to it.topAlbums, "topGenres" to it.topGenres,
            "months" to it.months.map { m -> listOf(m.first.toString(), m.second) }, "topDay" to it.topDay, "pages" to WrappedRules.pages(it)) }
        val good = """{"wrapped":1,$top}"""
        for ((n, x) in listOf("robin's" to p("Seidr: Wrapped! 2026 (robin)", good), "however it's spelled" to p(" Seidr: Wrapped! 2026 ( Robin )", good, " ROBIN "), "no owner given" to p("Seidr: Wrapped! 2026 (robin)", good, null), "someone else's" to p("Seidr: Wrapped! 2026 (robin)", good, "kit"), "a year to come" to p("Seidr: Wrapped! 2028 (robin)", good),
            "this year, begun" to p("Seidr: Wrapped! 2027 (robin)", good), "before 1900" to p("Seidr: Wrapped! 1899 (robin)", good), "no brackets" to p("Seidr: Wrapped! 2026", good), "brackets in the name" to p("Seidr: Wrapped! 2026 (robin (kid))", good, "robin (kid)"), "no stats" to p("Seidr: Wrapped! 2026 (robin)", null)))
            call("read", n, say(x), WrappedRules.read(x, today)?.let { obj("year" to it.year, "name" to it.name) })
        for (n in listOf("Seidr: Wrapped! 2026 (robin)", "Seidr: Wrapped! 0026 (x)", "Seidr: Wrapped! 2026", "Road mix")) call("displayName", null, n, WrappedRules.displayName(n))
        for ((n, c) in listOf("the lot" to """{"wrapped":1,"by":"seidr","from":"2026-01-01","to":"2026-11-30","final":true,"minutes":12345,"genres":7,$top,"topArtists":[{"id":"a","name":"The Made-Ups","plays":90}],"topAlbums":[{"id":"al","name":"Album One","artist":"The Made-Ups","plays":50}],"topGenres":[{"name":"Rock","plays":99}],"months":[1,2,3,4,5,6,7,8,9,10,11,0],"topDay":{"date":"2026-05-05","minutes":300}}""",
            "only what it must have" to good, "no version" to "{$top}", "version 2" to """{"wrapped":2,$top}""", "the version as text, and with a point" to """{"wrapped":"1.0",$top}""", "nothing to show" to """{"wrapped":1,"genres":4}""", "minutes alone" to """{"wrapped":1,"minutes":5}""", "not JSON" to "My year", "a list" to "[1]", "cut short" to good.dropLast(1), "spaces round it" to " $good\n",
            "numbers in quotes, with points, below nothing, too big" to """{"wrapped":1,"minutes":"90.9","genres":-1,"topGenres":[{"name":"a","plays":0},{"name":"b","plays":1000000001},{"name":"c","plays":1000000000},{"name":"d","plays":"5d"},{"name":"e","plays":true}]}""",
            "dates: another year, not one, back to front" to """{"wrapped":1,"minutes":1,"from":"2025-01-01","to":"2026-02-30"}""", "from after to" to """{"wrapped":1,"minutes":1,"from":"2026-06-01","to":"2026-05-01"}""", "months of the time covered" to """{"wrapped":1,"from":"2026-03-05","to":"2026-06-30","months":[9,9,1,2,3,4,9,9,9,9,9,9]}""",
            "eleven months" to """{"wrapped":1,"minutes":1,"months":[1,2,3,4,5,6,7,8,9,10,11]}""", "one month with anything" to """{"wrapped":1,"minutes":1,"months":[0,0,3,0,0,0,0,0,0,0,0,0]}""", "a month that isn't a number" to """{"wrapped":1,"minutes":1,"months":[1,2,"x",4,5,6,7,8,9,10,11,12]}""",
            "a day of 25 hours, and one of none" to """{"wrapped":1,"minutes":1,"topDay":{"date":"2026-05-05","minutes":1500}}""", "rows: six, and some with no name" to """{"wrapped":1,"topArtists":[{"id":"x"},{"name":" "},5,{"name":"a"},{"name":"b"},{"name":"c"},{"name":"d"},{"name":"e"},{"name":"f"}]}""",
            "text: controls, spaces, numbers, over 200" to """{"wrapped":1,"topGenres":[{"name":" a\n\tb "},{"name":7},{"name":null},{"name":"${"x".repeat(201)}"}]}""", "final as text" to """{"wrapped":1,"minutes":1,"final":"false"}""", "final as nonsense" to """{"wrapped":1,"minutes":1,"final":0}"""))
            call("stats", n, c, say(WrappedRules.stats(c, 2026)))
        for (n in listOf(64 * 1024, 64 * 1024 + 1)) { val pad = n - """{"wrapped":1,"minutes":1,"x":""}""".length; case("fn" to "size", "name" to "$n letters", "comment" to """{"wrapped":1,"minutes":1,"x":"…"}""", "read" to (WrappedRules.stats("""{"wrapped":1,"minutes":1,"x":"${"x".repeat(pad)}"}""", 2026) != null)) }
        val ours = """{"wrapped":1,"by":"seidr",$top}"""; val name = "Seidr: Wrapped! 2026 (robin)"
        for ((n, l) in listOf("two of ours: the older stays" to listOf(p(name, ours, id = "a", created = "2026-12-03"), p(name, ours, id = "b", created = "2026-12-02")), "made together: by id" to listOf(p(name, ours, id = "b"), p(name, ours, id = "a")), "a script's wins" to listOf(p(name, ours, id = "a"), p(name, good, id = "b")),
            "a script's that doesn't read doesn't" to listOf(p(name, ours, id = "a"), p(name, "{}", id = "b")), "unfinished" to listOf(p(name, WrappedRules.UNFINISHED, id = "a")), "someone else's, and other years" to listOf(p(name, ours, "kit", "a"), p(name.replace("2026", "2025"), ours, id = "b"), p(name, ours, id = "c")), "two of a script's" to listOf(p(name, good, id = "a"), p(name, good, id = "b"))))
            call("extras", n, obj("lists" to l.map(::say), "user" to "Robin"), WrappedRules.extras(l, "Robin").sorted())
        for ((y, d) in listOf(2026 to "2026-12-02", 2026 to "2027-01-31", 2026 to "2027-02-01", 2025 to "2026-12-02")) call("isCurrent", null, listOf(y, d), WrappedRules.isCurrent(y, LocalDate.parse(d)))
        val kid = KidRules(KidLists(approved = listOf(KidSong("s1", "al", listOf("a"))), titles = listOf(KidSong("s2", "al2", listOf("a2")))))
        val w = Wrapped(2026, p(name, ""), WrappedStats(topSongs = listOf(WrappedTop("s1", "One"), WrappedTop("s2", "Two"), WrappedTop(null, "Three")), topArtists = listOf(WrappedTop("a", "A"), WrappedTop("a2", "B")), topAlbums = listOf(WrappedTop("al", "C"), WrappedTop("al2", "D"), WrappedTop("al3", "E"))))
        case("fn" to "statsFor", "name" to "a kid's: s1 approved, s2 a safe title", "in" to say(w.stats), "out" to say(WrappedRules.statsFor(w, emptyList(), kid)))
        val songs = (1..7).map { Song("s$it", "Song $it", artist = "A$it") }
        case("fn" to "statsFor", "name" to "none given: the playlist's first five", "in" to say(WrappedStats()), "songs" to songs.map { listOf(it.id, it.title, it.artist) }, "out" to say(WrappedRules.statsFor(w.copy(stats = WrappedStats()), songs, null)))
    }

    @Test fun making() = record("wrapped/making", listOf("data/WrappedMaker.kt"), "WrappedMaking: a year's Wrapped! worked out from the log of plays. `plays` is [song, at]; `out` is the playlist's songs and its comment.") {
        for (d in listOf("2026-12-01", "2026-12-02", "2026-12-31", "2027-01-01", "2027-01-31", "2027-02-01", "2026-06-06")) call("yearFor", null, d, WrappedMaking.yearFor(LocalDate.parse(d)))
        for (z in listOf("Europe/London", "Pacific/Auckland", "America/Los_Angeles", "UTC")) call("bounds", null, listOf(2026, z), listOf(WrappedMaking.start(2026, ZoneId.of(z)), WrappedMaking.end(2026, ZoneId.of(z))))
        fun t(id: String, artist: String, album: String?, seconds: Double, vararg genres: String, missing: Boolean = false, artists: List<Pair<String?, String>> = listOf("id-$artist" to artist)) =
            WrappedMaking.Track(id, "Song $id", artist, artists, album?.let { "id-$it" }, album.orEmpty(), artist, genres.toList(), seconds, missing)
        val tracks = listOf(t("a", "Ash", "One", 200.4, "Rock", "Pop"), t("b", "Ash", "One", 181.7, "Rock"), t("c", "Birch", "Two", 240.0, "Pop"), t("d", "Cedar", "Three", 61.25, "Folk", artists = listOf("id-Cedar" to "Cedar", null to "Guest")), t("e", "Various Artists", "Four", 300.5, artists = listOf("va" to "Various Artists")),
            t("f", "Elm", null, 99.9, "Folk"), t("gone", "Fir", "Five", 500.0, "Metal", missing = true)).associateBy { it.id }
        shared("tracks", tracks.values.map { full(it) })
        val zone = ZoneId.of("Europe/London"); val start = WrappedMaking.start(2026, zone); val hour = 3_600_000L; val ids = listOf("a", "b", "c", "a", "d", "e", "f", "gone", "b", "a", "unknown")
        val plays = (0 until 60).map { StockRules.Play(ids[(it * it + it / 3) % ids.size], start + it * 131 * hour + (it % 7) * 1_234_567) } + listOf(StockRules.Play("a", start - 1), StockRules.Play("a", start), StockRules.Play("a", WrappedMaking.end(2026, zone) - 1), StockRules.Play("a", WrappedMaking.end(2026, zone)))
        fun make(n: String, l: List<StockRules.Play>, all: Boolean = true, z: ZoneId = zone, tr: Map<String, WrappedMaking.Track> = tracks) = call("make", n, obj("plays" to l.map { listOf(it.songId, it.at) }, "tracks" to tr.keys, "allYear" to all, "zone" to z.id), WrappedMaking.make(2026, l, tr, all, z)?.let { obj("songs" to it.songs, "comment" to it.comment) })
        make("a year", plays); make("the log starts in it", plays.drop(6).dropLast(4), false); make("somewhere else, days and months fall another way", plays, z = ZoneId.of("Pacific/Auckland"))
        val counted = plays.filter { it.songId in tracks && it.at >= start && it.at < WrappedMaking.end(2026, zone) }
        make("25 plays", counted.take(25)); make("24", counted.take(24)); make("four songs", counted, tr = tracks.filterKeys { it in listOf("a", "b", "c", "d") }); make("equal ones: by name", (0 until 30).map { StockRules.Play(listOf("f", "d", "c", "b", "a", "e")[it % 6], start + it * hour) })
    }
    private fun full(t: WrappedMaking.Track): JsonObject = obj("id" to t.id, "title" to t.title, "artist" to t.artist, "artists" to t.artists, "albumId" to t.albumId, "album" to t.album, "albumArtist" to t.albumArtist, "genres" to t.genres, "seconds" to t.seconds, "missing" to t.missing)
}
