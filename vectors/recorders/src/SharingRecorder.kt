package eu.bradshaw.seidr.vectors

import eu.bradshaw.seidr.connect.Peer
import eu.bradshaw.seidr.connect.RemoteOp
import eu.bradshaw.seidr.data.*
import eu.bradshaw.seidr.data.api.NowPlayingEntry
import eu.bradshaw.seidr.data.api.Playlist
import eu.bradshaw.seidr.playback.QueueEntry
import eu.bradshaw.seidr.share.*
import kotlinx.serialization.serializer
import org.junit.Test

private const val NOW = 1_800_000_000_000L

private fun e(key: String, user: Boolean = false, by: String? = null) = QueueEntry(key, key.substringBefore('|'), "Song $key", user = user, by = by)

class SharingRecorder : Recorder() {
    // --- One queue per person ---------------------------------------------------------

    @Test fun own() = record("sharing/own", listOf("share/OwnRules.kt", "share/ShareRules.kt"),
        "OwnRules: which of one person's devices has the queue. `notes` are the notes the cases name; `now` is the time in every `decide` and `best`.") {
        fun hold(device: String, chosen: Long, play: Boolean, until: Long, playback: Int = 3) =
            OwnNote(device, "Device $device", "phone", 1, Hold(chosen, SharedState(listOf(e("a|1")), 0, 30_000, NOW - 10_000, 200_000, play, playback), until))
        val notes = linkedMapOf(
            "playing" to hold("m", 1_000, true, NOW + 5_000), "playing, buffering" to hold("m", 1_000, true, NOW + 5_000, 2), "paused" to hold("m", 1_000, false, NOW + 5_000),
            "playing, but over" to hold("m", 1_000, true, NOW), "paused long ago" to hold("m", 1_000, false, NOW - 1), "ended" to hold("m", 1_000, true, NOW + 5_000, 4), "idle" to hold("m", 1_000, true, NOW + 5_000, 1),
            "only an ask" to OwnNote("m", "Device m", "phone", 1, ask = OwnAsk("z", "v")),
            "another playing, chosen later" to hold("n", 1_001, true, NOW + 5_000), "another playing, chosen together" to hold("n", 1_000, true, NOW + 5_000), "another paused, chosen later" to hold("n", 2_000, false, NOW + 5_000),
            "this one's own" to hold("d", 9_000, true, NOW + 5_000),
        )
        shared("now", NOW)
        shared("notes", notes.mapValues { full(OwnNote.serializer(), it.value) })
        fun say(v: OwnRules.Verdict) = when (v) { is OwnRules.Verdict.Follow -> "follow ${v.note.device}"; is OwnRules.Verdict.Copy -> "copy ${v.note.device}"; OwnRules.Verdict.Lead -> "lead"; OwnRules.Verdict.Quiet -> "quiet" }
        fun decide(me: OwnRules.Mine, vararg names: String) = case("fn" to "decide", "me" to me, "notes" to names.toList(), "out" to say(OwnRules.decide(me, names.map { notes.getValue(it) }, NOW)))
        for (n in listOf("playing", "paused", "playing, but over", "paused long ago", "ended", "idle")) for (playing in listOf(true, false)) for (chosen in listOf(999L, 1_000L, 1_001L)) for (where in OwnRules.Where.entries) {
            // Who's first in the alphabet only matters when all else is equal.
            for (id in if (chosen == 1_000L) listOf("d", "z") else listOf("d")) decide(OwnRules.Mine(id, chosen, playing, where), n)
        }
        val me = OwnRules.Mine("d", 1_000, false, OwnRules.Where.SCREEN)
        decide(me); decide(me, "only an ask"); decide(me, "this one's own"); decide(me, "this one's own", "paused"); decide(me, "playing, buffering")
        decide(me, "playing", "another playing, chosen later"); decide(me, "another playing, chosen together", "playing"); decide(me, "playing", "another paused, chosen later"); decide(me, "paused", "another paused, chosen later")
        for (s in listOf(listOf("playing", "another playing, chosen later"), listOf("another playing, chosen together", "playing"), listOf("paused long ago", "playing, but over"), listOf("only an ask"), emptyList()))
            case("fn" to "best", "notes" to s, "out" to OwnRules.best(s.map { notes.getValue(it) }, NOW)?.device)
        for ((n, x) in notes) x.hold?.let { h -> case("fn" to "hold", "note" to n, "live" to h.live(NOW), "playing" to h.playing(NOW), "positionAt" to h.positionAt(NOW)) }
        for ((n, h) in listOf("never past the end" to notes.getValue("playing").hold!!.let { it.copy(state = it.state.copy(positionMs = 199_000)) }, "a length nobody knows" to notes.getValue("playing").hold!!.let { it.copy(state = it.state.copy(durationMs = 0)) },
            "a clock ahead of ours" to notes.getValue("playing").hold!!.let { it.copy(state = it.state.copy(at = NOW + 60_000)) })) call("positionAt", n, full(serializer<Hold>(), h), h.positionAt(NOW))
        for ((n, a) in listOf("playing" to listOf(1L, 0, 30_000, 200_000), "playing, past its length" to listOf(1L, 0, 210_000, 200_000), "playing, length unknown" to listOf(1L, 0, 30_000, 0), "paused" to listOf(0L, NOW - 60_000, 30_000, 200_000)))
            call("until", n, obj("playing" to (a[0] == 1L), "pausedAt" to a[1], "now" to NOW, "positionMs" to a[2], "durationMs" to a[3]), OwnRules.until(a[0] == 1L, a[1], NOW, a[2], a[3]))
        val m = listOf(Member("a", "kit", "1"), Member("b", "alex", "2", ok = false))
        val h = notes.getValue("playing").hold!!
        for ((n, f, t) in listOf(Triple("all of them", m, m + Member("c", "sam", "3")), Triple("not all", m, m.take(1)), Triple("nobody to take", emptyList(), m)))
            call("took", n, obj("from" to f.map { it.session }, "to" to t.map { it.session }), OwnRules.took(f, h.copy(members = t)))
        fun pl(id: String, owner: String?, comment: String?, name: String = "Seidr: Queue") = Playlist(id, name, comment, owner)
        val c = OwnRules.encode(OwnNote("m", "Fold", "phone", 1))
        val lists = listOf(pl("1", "robin", c), pl("2", " ROBIN ", c), pl("3", "alex", c), pl("4", null, c), pl("5", "robin", "seidr1:x"), pl("6", "robin", c, "Road mix"), pl("7", "robin", null))
        call("notes", null, obj("user" to "Robin", "lists" to lists.map { obj("id" to it.id, "name" to it.name, "owner" to it.owner, "comment" to it.comment) }), OwnRules.notes(lists, "Robin").map { it.first })
        shared("consts", obj("before" to OwnRules.BEFORE, "after" to OwnRules.AFTER, "maxSet" to OwnRules.MAX_SET, "watchedMs" to OwnRules.WATCHED_MS))
    }

    // --- Shared queues ------------------------------------------------------------------

    @Test fun shared() = record("sharing/share", listOf("share/ShareRules.kt"),
        "ShareRules. A queue is written as its entries' keys (the song's id is what's before the |); `*` marks one queued by hand, and @name who by.") {
        fun q(s: String) = s.split(' ').filter { it.isNotEmpty() }.map { w -> val key = w.substringBefore('@').removeSuffix("*"); e(key, '*' in w, w.substringAfter('@', "").ifEmpty { null }) }
        fun keys(l: List<QueueEntry>) = l.joinToString(" ") { it.key }
        val five = "a|1 b|2 c|3 d|4 e|5"
        for ((queue, i, b, a) in listOf(Win(five, 2, 1, 1), Win(five, 0, 1, 1), Win(five, 4, 1, 1), Win(five, 9, 1, 1), Win(five, -1, 1, 1), Win("", 3, 1, 1), Win(five, 2, 0, 0), Win(five, 2, 10, 80)))
            call("window", null, obj("queue" to queue, "index" to i, "before" to b, "after" to a), ShareRules.window(q(queue), i, b, a).let { obj("queue" to keys(it.first), "index" to it.second) })
        shared("consts", obj("before" to ShareRules.BEFORE, "after" to ShareRules.AFTER, "maxSet" to ShareRules.MAX_SET, "kidWaiting" to ShareRules.KID_WAITING, "quietMs" to ShareRules.QUIET_MS,
            "memberQuietMs" to ShareRules.MEMBER_QUIET_MS, "plays" to ShareRules.PLAYS, "noSignal" to ShareRules.NO_SIGNAL, "noApproval" to ShareRules.NO_APPROVAL))
        val n = listOf(e("n|1"), e("n|2"), e("n|3"))
        for ((name, op) in listOf(
            "set from the start" to RemoteOp.SetQueue(n, 0, 500), "set from the second" to RemoteOp.SetQueue(n, 1, 0, true, true, 1), "set past the end" to RemoteOp.SetQueue(n, 3, 0),
            "add at the start" to RemoteOp.Add(0, n), "add in the middle" to RemoteOp.Add(2, n.take(1)), "add past the end" to RemoteOp.Add(99, n.take(1)), "add nothing" to RemoteOp.Add(1, emptyList()),
            "move down" to RemoteOp.Move(1, 2, 3), "move up" to RemoteOp.Move(3, 5, 0), "move past the end" to RemoteOp.Move(0, 1, 99), "move nothing" to RemoteOp.Move(9, 10, 0),
            "remove two" to RemoteOp.Remove(1, 3), "remove past the end" to RemoteOp.Remove(4, 9), "remove nothing" to RemoteOp.Remove(9, 10),
            "seek in this song" to RemoteOp.Seek(2, 9_000), "seek to another" to RemoteOp.Seek(4, 0), "seek past the end" to RemoteOp.Seek(9, 0), "previous item" to RemoteOp.Seek(1, 0, 6), "previous" to RemoteOp.Seek(1, 0, 7),
            "next item" to RemoteOp.Seek(3, 0, 8), "next" to RemoteOp.Seek(3, 0, 9), "seek by another command" to RemoteOp.Seek(4, 0, 10), "play" to RemoteOp.Play(true), "repeat" to RemoteOp.Repeat(2), "shuffle" to RemoteOp.Shuffle(true),
            "volume" to RemoteOp.Volume(5, 1), "prepare" to RemoteOp.Prepare, "stop" to RemoteOp.Stop, "release" to RemoteOp.Release(), "private" to RemoteOp.Private(true), "answer" to RemoteOp.Answer("x", true), "let go" to RemoteOp.LetGo(),
        )) call("byKey", name, obj("op" to full(RemoteOp.serializer(), op), "queue" to five, "current" to 2, "most" to 2), ShareRules.byKey(op, q(five), 2, 2)?.let { full(ShareOp.serializer(), it) })
        for ((name, a) in listOf("next" to "c|3", "further on" to "d|4", "last" to "e|5", "one that's been: no further back than next" to "a|1", "one that's gone" to "x|9", "the very start" to null))
            call("placeAfter", name, obj("queue" to five, "current" to 2, "after" to a), ShareRules.placeAfter(q(five), 2, a))
        call("placeAfter", "an empty queue", obj("queue" to "", "current" to 0, "after" to null), ShareRules.placeAfter(emptyList(), 0, null))
        call("placeAfter", "an empty queue, after something", obj("queue" to "", "current" to 0, "after" to "a|1"), ShareRules.placeAfter(emptyList(), 0, "a|1"))
        for ((name, queue, song) in listOf(Triple("none waiting", "a|1 b|2 c|3", "x"), Triple("two waiting", "a|1 b|2*@kit c|3*@kit d|4", "x"), Triple("three waiting", "a|1 b|2*@kit c|3*@KIT d|4*@kit", "x"),
            Triple("three, but one's been", "b|2*@kit a|1 c|3*@kit d|4*@kit", "x"), Triple("someone else's don't count", "a|1 b|2*@alex c|3*@kit d|4*@kit", "x"), Triple("there already, whoever by", "a|1 b|2*@alex", "b"),
            Triple("only in the playlist", "a|1 b|2", "b"), Triple("the one playing", "a|1 b|2*", "a"), Triple("after a gap it isn't waiting", "a|1 b|2*@kit c|3 d|4*@kit e|5*@kit", "d"))) {
            val current = if (queue.startsWith("b")) 1 else 0
            call("kidMayAdd", name, obj("queue" to queue, "current" to current, "user" to "Kit", "songId" to song), ShareRules.kidMayAdd(q(queue), current, "Kit", song))
        }
        for ((name, queue) in listOf("nothing waiting" to "a|1 z|9", "after her own" to "a|1 b|2*@kit z|9", "in turn" to "a|1 b|2*@alex c|3*@alex d|4*@alex z|9", "second turn" to "a|1 b|2*@alex k|1*@kit c|3*@alex d|4*@alex z|9",
            "a grown-up's keep their place" to "a|1 g|1*@robin g|2*@robin b|2*@alex c|3*@alex z|9", "names in any case" to "a|1 b|2*@ALEX c|3*@Alex z|9", "queued by nobody we know" to "a|1 b|2* c|3* z|9", "an empty queue" to ""))
            call("kidPlace", name, obj("queue" to queue, "current" to 0, "user" to "kit", "kids" to listOf("kit", "alex")), ShareRules.kidPlace(q(queue), 0, "kit", linkedSetOf("kit", "alex")))
        // Three songs each, one asking after the other.
        var queue = q("a|0 z|9")
        for ((i, who) in listOf("kit", "kit", "alex", "alex", "kit", "alex").withIndex()) {
            val at = ShareRules.kidPlace(queue, 0, who, setOf("kit", "alex"))
            queue = queue.toMutableList().also { it.add(at, e("$who|$i", true, who)) }
            case("fn" to "kidPlace", "name" to "turn ${i + 1}: $who", "at" to at, "then" to keys(queue))
        }
        val plays = (1L..4L).map { Played("s$it|1", it * 100, it * 100 + 50) }
        fun mem(s: String, u: String, since: Long, ok: Boolean = true) = Member(s, u, "d-$s", ok = ok, since = since)
        val room = Room("0b6f", listOf(mem("k", "kit", 200), mem("k2", " KIT ", 0), mem("a", "alex", 0), mem("x", "sam", 0, ok = false)), played = plays)
        shared("owedRoom", full(Room.serializer(), room))
        for ((name, s, logged) in listOf(Triple("since they were let in", "k", emptySet()), Triple("one logged already", "k", setOf("s2|1@200")), Triple("their second device leaves it to the first", "k2", emptySet()),
            Triple("from the start", "a", emptySet()), Triple("turned away", "x", emptySet()), Triple("nobody we know", "?", emptySet<String>()))) call("owed", name, obj("session" to s, "logged" to logged), ShareRules.owed(room, s, logged).map { it.id })
        call("people", null, null, room.people)
        val again = room.copy(members = listOf(mem("k0", "kit", 0, ok = false)) + room.members)
        call("owed", "a first device that was turned away doesn't count", obj("members" to again.members.map { obj("session" to it.session, "user" to it.user, "ok" to it.ok, "since" to it.since) }, "session" to "k", "logged" to emptyList<String>()), ShareRules.owed(again, "k", emptySet()).map { it.id })
        fun pl(id: String, owner: String?, note: ShareNote?, name: String = "Seidr: Queue") = Playlist(id, name, note?.let(ShareRules::encode) ?: "x", owner)
        val r = Room("0b6f", beat = NOW)
        val lists = linkedMapOf("open" to pl("1", " Robin ", ShareNote(room = r)), "about to go quiet" to pl("2", "alex", ShareNote(room = r.copy(beat = NOW - ShareRules.QUIET_MS + 1))), "quiet" to pl("3", "sam", ShareNote(room = r.copy(beat = NOW - ShareRules.QUIET_MS))),
            "moved" to pl("4", "kit", ShareNote(room = r.copy(movedTo = "77aa"))), "an ask" to pl("5", "kit", ShareNote(ask = Ask("v", "d", "robin", "0b6f"))), "nobody's" to pl("6", null, ShareNote(room = r)),
            "not a note" to pl("7", "kit", null), "another name" to pl("8", "kit", ShareNote(room = r), "Road mix"))
        case("fn" to "rooms", "now" to NOW, "in" to lists.map { (n, p) -> obj("what" to n, "id" to p.id, "name" to p.name, "owner" to p.owner, "comment" to p.comment) },
            "rooms" to ShareRules.rooms(lists.values.toList(), NOW).map { it.first }, "posts" to ShareRules.posts(lists.values.toList()).map { obj("id" to it.id, "owner" to it.owner) })
        for ((a, b) in listOf("Kit" to " kit ", "kit" to "kitt", "Zoë" to "ZOË", "zoë" to "zoe", "STRASSE" to "straße", "ẞ" to "ß", "İ" to "i", "ı" to "I", "Σ" to "ς", "" to " ", null to null, "kit" to null))
            call("same", null, listOf(a, b), ShareRules.same(a, b))
    }
    private data class Win(val q: String, val i: Int, val b: Int, val a: Int)

    // --- Listening now --------------------------------------------------------------------

    @Test fun listening() = record("sharing/listening", listOf("data/ListeningRules.kt", "share/ShareRules.kt"), "ListeningRules: who's listening now, and Home's cards. `now` is the time in every case.") {
        shared("now", NOW)
        shared("consts", obj("pausedMs" to ListeningRules.PAUSED_MS, "graceMs" to ListeningRules.GRACE_MS, "keepMs" to ListeningRules.KEEP_MS, "client" to ListeningRules.CLIENT))
        for ((s, p, d) in listOf(Triple("play", 30_000L, 200_000L), Triple("play", 210_000L, 200_000L), Triple("play", 30_000L, 0L), Triple("pause", 30_000L, 200_000L), Triple("stop", 0L, 0L), Triple("dance", 0L, 9L)))
            call("until", null, obj("state" to s, "positionMs" to p, "durationMs" to d), ListeningRules.until(s, NOW, p, d))
        fun d(name: String, song: String?, state: String = "play", at: Long = NOW - 10_000, until: Long = NOW + 60_000, kind: String = "phone", playlist: String? = null, join: Int = 1, output: Output? = null) =
            DeviceStatus(name, kind, output, song, playlist, state, 5_000, at, until, join)
        val list = StatusList(devices = linkedMapOf("a" to d("Fold", "s1"), "b" to d("TV", "s2", until = NOW - ListeningRules.KEEP_MS), "c" to d("Tab", "s3", until = NOW - ListeningRules.KEEP_MS + 1)))
        for ((n, l, id, s) in listOf(With("its own put in place, long-gone ones dropped", list, "a", d("Fold", "s9")), With("a new one", list, "z", d("Car", "s4")), With("taken out", list, "a", null), With("the first there is", null, "a", d("Fold", "s1"))))
            call("withDevice", n, obj("list" to l?.let { full(StatusList.serializer(), it) }, "device" to id, "status" to s?.let { full(DeviceStatus.serializer(), it) }), full(StatusList.serializer(), ListeningRules.withDevice(l, id, s, NOW)))

        fun status(id: String, owner: String?, vararg devices: Pair<String, DeviceStatus>) = Playlist(id, "Seidr: Listening", ListeningRules.encode(StatusList(devices = devices.toMap(LinkedHashMap()))), owner)
        fun room(owner: String, device: String, vararg users: String) = Playlist("q-$owner", "Seidr: Queue", ShareRules.encode(ShareNote(room = Room(device, users.map { Member("v-$it", it, "d") }, beat = NOW))), owner)
        fun np(user: String, id: String, minutes: Int = 0, player: String? = "Web player", duration: Int = 200) = NowPlayingEntry(id, "Song $id", "Album", "Artist", duration = duration, username = user, minutesAgo = minutes, playerName = player)
        fun listeners(name: String, lists: List<Playlist>, server: List<NowPlayingEntry> = emptyList(), me: String? = "Robin", here: String? = null) {
            val out = ListeningRules.listeners(me, lists, server, NOW, here)
            fun brief(l: Listener) = obj("user" to l.user, "songId" to l.songId, "device" to l.device, "deviceKind" to l.deviceKind, "deviceId" to l.deviceId, "output" to l.output?.let { full(Output.serializer(), it) }, "playlistId" to l.playlistId,
                "paused" to l.paused, "position" to l.position, "positionNow" to l.positionAt(NOW), "at" to l.at, "with" to l.with, "joinable" to l.joinable)
            case("fn" to "listeners", "name" to name, "me" to me, "here" to here, "lists" to lists.map { obj("name" to it.name, "owner" to it.owner, "comment" to it.comment) },
                "server" to server.map { full(NowPlayingEntry.serializer(), it) }, "out" to out.map(::brief),
                "cards" to ListeningRules.cards(out).map { c -> obj("people" to c.people, "shows" to c.all.map { "${it.user}: ${it.songId}" }) })
        }
        listeners("nobody", emptyList())
        listeners("a person's devices, playing first and newest first", listOf(status("1", "alex", "a" to d("Fold", "s1", "pause", NOW - 1_000), "b" to d("TV", "s2", at = NOW - 9_000, kind = "tv", playlist = "p1", join = 0), "c" to d("Tab", "s3", at = NOW - 2_000, output = Output("speaker", "Kitchen")))))
        listeners("stopped, over, without a song, and this device", listOf(status("1", "alex", "a" to d("A", "s1", "stop"), "b" to d("B", "s2", until = NOW), "c" to d("C", null), "here" to d("D", "s4"))), here = "here")
        listeners("me, however I'm spelled, and a list that's nobody's", listOf(status("1", " ROBIN", "a" to d("A", "s1")), status("2", null, "a" to d("B", "s1"))), listOf(np("robin ", "s9"), np("", "s8")))
        listeners("nobody signed in", listOf(status("1", "robin", "a" to d("A", "s1"))), me = null)
        listeners("two lists of one person, spelled two ways", listOf(status("1", "Alex", "a" to d("A", "s1")), status("2", "alex", "b" to d("B", "s2", at = NOW))))
        listeners("another version's queue can't be joined", listOf(status("1", "alex", "a" to d("A", "s1", join = 2))))
        listeners("a state we don't know counts as playing", listOf(status("1", "alex", "a" to d("A", "s1", "dance"))))
        listeners("other apps", emptyList(), listOf(np("alex", "s1"), np("kit", "s2", 2), np("sam", "s3", player = null), np("lee", "s4", player = " ")))
        listeners("the server's entry outlives the song by two minutes, in whole ones", emptyList(), listOf(np("alex", "s1", 5, duration = 180), np("kit", "s2", 6, duration = 180), np("sam", "s3", 12, duration = 0), np("lee", "s4", 13, duration = 0)))
        listeners("Seidr's own report is left out when the list is as new", listOf(status("1", "alex", "a" to d("A", "s1", "stop", at = NOW - 30_000))), listOf(np("Alex", "s1", player = "Seidr")))
        listeners("and kept when the list is older by over a minute", listOf(status("1", "alex", "a" to d("A", "s1", "stop", at = NOW - 60_001))), listOf(np("alex", "s1", player = "seidr")))
        listeners("another app of theirs as well", listOf(status("1", "alex", "a" to d("A", "s1"))), listOf(np("alex", "s7")))
        listeners("a shared queue: whoever joined is on that card", listOf(status("1", "alex", "a" to d("A", "s1")), room("alex", "a", "kit", "sam"), status("2", "kit", "k" to d("K", "s5")), status("3", "lee", "l" to d("L", "s6", at = NOW))))
        listeners("a room at a device that isn't listed", listOf(status("1", "alex", "a" to d("A", "s1")), room("alex", "other", "kit")))
        listeners("two who are in each other's", listOf(status("1", "alex", "a" to d("A", "s1")), room("alex", "a", "kit"), status("2", "kit", "k" to d("K", "s5")), room("kit", "k", "alex")))
        listeners("a card shows the shared queue, then what plays, then Seidr", listOf(status("1", "alex", "a" to d("A", "s1", "pause"), "b" to d("B", "s2", at = NOW - 50_000), "c" to d("C", "s3", "pause", at = NOW - 60_000)), room("alex", "c", "kit")), listOf(np("alex", "s7")))
    }
    private data class With(val n: String, val l: StatusList?, val id: String, val s: DeviceStatus?)
}
