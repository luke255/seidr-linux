package eu.bradshaw.seidr.vectors

import eu.bradshaw.seidr.connect.*
import eu.bradshaw.seidr.data.api.Playlist
import eu.bradshaw.seidr.playback.QueueEntry
import eu.bradshaw.seidr.share.*
import kotlinx.serialization.json.JsonObject
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.io.OutputStream
import java.net.Socket
import java.nio.ByteBuffer
import java.security.KeyPair
import java.util.concurrent.LinkedBlockingQueue
import java.util.zip.Deflater
import java.util.zip.Inflater
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import kotlin.concurrent.thread

private const val PROTOCOL = "connect/ConnectProtocol.kt"

/** One way of a line that's only memory: nothing here opens a socket. */
private class Pipe {
    private val q = LinkedBlockingQueue<ByteArray>()
    /** Everything sent, a piece for each flush. */
    val sent = mutableListOf<ByteArray>()
    val output = object : OutputStream() {
        override fun write(b: Int) = write(byteArrayOf(b.toByte()))
        override fun write(b: ByteArray, off: Int, len: Int) { val c = b.copyOfRange(off, off + len); sent += c; q.put(c) }
        override fun close() { q.put(ByteArray(0)) }
    }
    val input = object : InputStream() {
        private var now: ByteArray? = ByteArray(0)
        private var at = 0
        private fun more(): ByteArray? {
            while (now != null && at >= now!!.size) { now = q.take().takeIf { it.isNotEmpty() }; at = 0 }
            return now
        }
        override fun read(): Int = more()?.let { it[at++].toInt() and 0xff } ?: -1
        override fun read(b: ByteArray, off: Int, len: Int): Int {
            val n = more() ?: return -1
            val k = minOf(len, n.size - at)
            n.copyInto(b, off, at, at + k); at += k
            return k
        }
    }
}

private class Line(private val i: InputStream, private val o: OutputStream) : Socket() {
    override fun getInputStream() = i
    override fun getOutputStream() = o
    override fun close() = o.close()
}

/** A peer that says [says], whatever it hears, then hangs up. */
private class Script(says: ByteArray) : Socket() {
    private val i = ByteArrayInputStream(says)
    val heard = ByteArrayOutputStream()
    override fun getInputStream() = i
    override fun getOutputStream() = heard
    override fun close() {}
}

private fun blob(b: ByteArray) = byteArrayOf((b.size shr 8).toByte(), b.size.toByte()) + b
private fun int(n: Int): ByteArray = ByteBuffer.allocate(4).putInt(n).array()

private fun keyOf(ch: ConnectChannel) = (field(ConnectChannel::class.java, "key", ch) as SecretKeySpec).encoded

private fun aes(mode: Int, key: ByteArray, nonce: ByteArray, aad: String, data: ByteArray): ByteArray =
    Cipher.getInstance("AES/GCM/NoPadding").run { init(mode, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce)); updateAAD(aad.toByteArray()); doFinal(data) }

private fun deflate(b: ByteArray): ByteArray = Deflater(1).run { setInput(b); finish(); val o = ByteArray(b.size + 1024); o.copyOf(deflate(o)) }
private fun inflate(b: ByteArray): ByteArray = Inflater().run {
    setInput(b); val o = ByteArrayOutputStream(); val buf = ByteArray(65536); while (!finished()) o.write(buf, 0, inflate(buf)); o.toByteArray()
}

/** A frame as a peer would write it, for whatever Android itself would never send. */
private fun seal(key: ByteArray, text: ByteArray, side: String, seq: Long, nonce: ByteArray = Chance.bytes("peer nonce $seq", 12)): ByteArray =
    (nonce + aes(Cipher.ENCRYPT_MODE, key, nonce, "seidr-connect/1/$side/$seq", text)).let { int(it.size) + it }

private val ACCOUNT by lazy { ConnectKeys.account("robin", "not a real password") }
private val OTHER by lazy { ConnectKeys.account("robin", "an older password") }
private val HOST by lazy { Chance.keys("host's long-term key") }
private val GUEST by lazy { Chance.keys("guest's long-term key") }

private fun keys(k: KeyPair) = obj(
    "scalar" to (k.private as java.security.interfaces.ECPrivateKey).s.toString(16).padStart(64, '0'),
    "public" to k.public.encoded,
)

/** Both ends, each on a thread with its own [Chance]. */
private fun <H, C> both(label: String, host: (Socket) -> H, controller: (Socket) -> C): Triple<Result<H>, Result<C>, List<Pipe>> {
    val up = Pipe(); val down = Pipe()
    var h: Result<H>? = null
    val t = thread { Chance.with("$label/host") { h = runCatching { host(Line(up.input, down.output)) }; down.output.close() } }
    val c = Chance.with("$label/controller") { runCatching { controller(Line(down.input, up.output)) } }
    up.output.close()
    t.join(20_000)
    return Triple(h!!, c, listOf(up, down))
}

class ConnectRecorder : Recorder() {
    @Test fun keys() = record("connect/keys", listOf(PROTOCOL), "ConnectKeys: what's worked out from a login, and from two devices' keys and nonces. Bytes are hex.") {
        shared("versions", obj("protocol" to PROTOCOL_VERSION, "own" to OWN_VERSION, "session" to SESSION_VERSION, "signInPrompt" to SIGN_IN_PROMPT_VERSION,
            "kids" to KIDS_VERSION, "unstated" to UNSTATED_VERSION))
        for ((u, p, note) in listOf(
            Triple("robin", "not a real password", "plain"),
            Triple("  Robin ", "not a real password", "case and outer spaces don't count"),
            Triple("ROBIN", "Not a real password", "the password's case does"),
            Triple("robin", " not a real password", "and its spaces"),
            Triple("Zoë", "pässwörd ♪", "UTF-8"),
            Triple("robin", "", "an empty password"),
        )) call("account", note, obj("username" to u, "password" to p), ConnectKeys.account(u, p).let { obj("key" to it, "tag" to ConnectKeys.tag(it)) })
        for ((u, note) in listOf("Robin" to "plain", "İzmir" to "dotted capital I", "ΟΔΥΣΣΕΥΣ" to "final sigma", "STRAẞE" to "capital sharp s",
            "\u00a0robin\u3000" to "wide and unbroken spaces are trimmed", "\u001crobin\u001f" to "so are the separators U+001C to U+001F, which Rust's trim leaves",
            "\u0085robin" to "U+0085, which Rust's trim takes", "\u200brobin" to "a zero-width space"))
            call("loginId", note, obj("username" to u, "password" to "x"), ConnectKeys.loginId(u, "x"))
        val a = Chance.bytes("controller nonce", 16); val b = Chance.bytes("host nonce", 16)
        call("session", null, obj("account" to ACCOUNT, "cNonce" to a, "hNonce" to b), ConnectKeys.session(ACCOUNT, a, b))
        val shared = Chance.bytes("shared secret", 32)
        val c = GUEST.public.encoded; val h = HOST.public.encoded
        call("commit", null, obj("hNonce" to b, "cKey" to c, "hKey" to h), ConnectKeys.commit(b, c, h))
        call("guestSession", null, obj("shared" to shared, "cKey" to c, "hKey" to h, "cNonce" to a, "hNonce" to b), ConnectKeys.guestSession(shared, c, h, a, b))
        for (s in listOf("a-visit", "met", "places", "")) call("shareSession", "session '$s'", obj("shared" to shared, "session" to s, "cNonce" to a, "hNonce" to b), ConnectKeys.shareSession(shared, s, a, b))
        call("code", "plain", obj("cKey" to c, "hKey" to h, "cNonce" to a, "hNonce" to b), ConnectKeys.code(c, h, a, b))
        // One that starts with a nought, which must still be six long.
        val low = generateSequence(0) { it + 1 }.map { Chance.bytes("nonce $it", 16) }.first { ConnectKeys.code(c, h, it, b).startsWith("00") }
        call("code", "leading noughts are kept", obj("cKey" to c, "hKey" to h, "cNonce" to low, "hNonce" to b), ConnectKeys.code(c, h, low, b))
        call("fingerprint", null, h, ConnectKeys.fingerprint(h))
        call("agree", "one way", obj("mine" to keys(GUEST), "theirs" to h), outcome { ConnectKeys.agreeOrFail(GUEST.private, h) })
        call("agree", "the other way", obj("mine" to keys(HOST), "theirs" to c), outcome { ConnectKeys.agreeOrFail(HOST.private, c) })
        val off = h.copyOf().also { it[90] = (it[90] + 1).toByte() }
        for ((n, k) in listOf("a point that isn't on the curve" to off, "not a key" to ByteArray(91) { 1 }, "empty" to ByteArray(0), "cut short" to h.copyOf(60)))
            call("agree", n, obj("mine" to keys(GUEST), "theirs" to k), outcome { ConnectKeys.agreeOrFail(GUEST.private, k) })
    }

    // --- Handshakes ------------------------------------------------------------------

    private val hello = ConnectMessage.Hello("0b6f-host", "Kitchen", version = PROTOCOL_VERSION)

    /** A whole handshake and a frame each way, as the bytes that went by. */
    private fun Rec.handshake(name: String, given: JsonObject, host: (Socket) -> ConnectChannel, controller: (Socket) -> ConnectChannel) {
        var hs: ConnectChannel? = null; var cs: ConnectChannel? = null
        val hi = ConnectMessage.Hello("77aa-ctrl", "Fold", version = PROTOCOL_VERSION, verify = true)
        val (h, c, pipes) = both(name, { s -> host(s).also { hs = it }.let { ch -> ch.receive().also { ch.send(hello) } } }, { s -> controller(s).also { cs = it }.let { ch -> ch.send(hi); ch.receive() } })
        check(h.getOrThrow() == hi && c.getOrThrow() == hello)
        val hc = hs!!; val cc = cs!!
        check(keyOf(hc).contentEquals(keyOf(cc)))
        val s = ConnectMessage.serializer()
        case("name" to name, "given" to given,
            "controllerSends" to pipes[0].sent.dropLast(1), "hostSends" to pipes[1].sent.dropLast(1),
            "key" to keyOf(cc),
            "settled" to JsonObject(obj("code" to cc.guest?.code, "session" to hc.share, "salt" to cc.met?.salt).filterValues { it != kotlinx.serialization.json.JsonNull }),
            "then" to listOf(obj("from" to "controller", "seq" to 0, "says" to full(s, hi), "frame" to pipes[0].sent.last()),
                obj("from" to "host", "seq" to 0, "says" to full(s, hello), "frame" to pipes[1].sent.last())))
    }

    @Test fun handshakes() = record("connect/handshakes", listOf(PROTOCOL),
        "ConnectChannel's four handshakes, whole: each side's bytes in the order it sent them (one entry for each flush), the key both came to, and one frame each way after it. " +
            "`controllerKey` is the guest handshake's fresh key, whose scalar only the controller has.") {
        shared("identities", obj("host" to keys(HOST), "guest" to keys(GUEST)))
        handshake("SLC2, one person's devices", obj("account" to ACCOUNT), { ConnectChannel.accept(it, ACCOUNT) { HOST } }, { ConnectChannel.open(it, ACCOUNT, isHost = false) })
        // The controller's fresh key is the first thing its thread asks for.
        val fresh = Chance.with("SLG1, a device that takes guests/controller") { ConnectKeys.newKeyPair() }
        handshake("SLG1, a device that takes guests", obj("controllerKey" to keys(fresh)), { ConnectChannel.accept(it, null) { HOST } }, { ConnectChannel.dialGuest(it) })
        handshake("SLS1, someone in the queue", obj("session" to "a-visit"), { ConnectChannel.accept(it, ACCOUNT, sharer = { s -> GUEST.public.encoded.takeIf { s == "a-visit" } }) { HOST } },
            { ConnectChannel.dialShare(it, "a-visit", GUEST, HOST.public.encoded) })
        handshake("SLB1, strangers over Bluetooth", obj(), { s -> ConnectChannel.acceptNear(s, s.getInputStream(), s.getOutputStream(), HOST) { null } },
            { s -> ConnectChannel.meet(s, s.getInputStream(), s.getOutputStream(), GUEST) })
    }

    @Test fun handshakeRefusals() = record("connect/handshake-refusals", listOf(PROTOCOL),
        "One side of a handshake. `hears` is all the other side ever says, then it hangs up; `answers` is what this side had sent by the end. " +
            "`refused` names Android's exception: EOFException means it was still waiting for more, SignedInOrOutException that the peer wanted the other handshake.") {
        shared("identities", obj("host" to keys(HOST), "guest" to keys(GUEST)))
        fun host(name: String, hears: ByteArray, account: ByteArray? = null, guests: Boolean = account == null, near: Boolean = false) {
            val s = Script(hears)
            val r = Chance.with(name) { outcome {
                val sharer = { v: String -> GUEST.public.encoded.takeIf { v == "a-visit" } }
                if (near) ConnectChannel.acceptNear(s, s.getInputStream(), s.getOutputStream(), HOST, sharer) else ConnectChannel.accept(s, account, guests, sharer) { HOST }
                "accepted"
            } }
            case("name" to name, "side" to "host", "takes" to obj("account" to account, "guests" to guests, "bluetooth" to near), "hears" to hears, "answers" to s.heard.toByteArray(), "out" to r)
        }
        val n = Chance.bytes("their nonce", 16)
        val key = GUEST.public.encoded
        val off = key.copyOf().also { it[90] = (it[90] + 1).toByte() }
        fun says(magic: String, vararg parts: ByteArray) = parts.fold(magic.toByteArray()) { a, b -> a + b }
        host("a guest, and it's signed in", says("SLG1", blob(key), blob(n)), ACCOUNT)
        host("an account's device, and it's signed out", says("SLC2", n))
        host("both, with the picker up: an account's device", says("SLC2", n), ACCOUNT, guests = true)
        host("both, with the picker up: a guest", says("SLG1", blob(key), blob(n)), ACCOUNT, guests = true)
        host("the first protocol", says("SLC1", n), ACCOUNT)
        host("strangers' handshake isn't for the network", says("SLB1", blob(key), blob(n)))
        host("over Bluetooth, an account's device", says("SLC2", n), near = true)
        host("over Bluetooth, a guest", says("SLG1", blob(key), blob(n)), near = true)
        host("a web browser", "GET / HTTP/1.1\r\n\r\n".toByteArray())
        host("hangs up at once", ByteArray(0))
        host("nobody's here as that", says("SLS1", blob("another".toByteArray()), blob(n)))
        host("someone in the queue, signed out or not", says("SLS1", blob("a-visit".toByteArray()), blob(n)))
        host("a blob of 1025", says("SLG1", blob(ByteArray(1025))))
        host("a blob of 1024 is read, but isn't a key", says("SLG1", blob(ByteArray(1024)), blob(n)))
        host("a key that isn't on the curve", says("SLB1", blob(off), blob(n)), near = true)
        host("a nonce of another length", says("SLB1", blob(key), blob(n.copyOf(5))), near = true)

        fun controller(name: String, hears: ByteArray, dial: (Script) -> ConnectChannel) {
            val s = Script(hears)
            val r = Chance.with(name) { outcome { dial(s); "accepted" } }
            case("name" to name, "side" to "controller", "hears" to hears, "answers" to s.heard.toByteArray(), "out" to r)
        }
        val hKey = HOST.public.encoded
        controller("a commitment that doesn't match the nonce", says("SLG1", blob(hKey), blob(ByteArray(32) { 7 }), blob(n))) { ConnectChannel.dialGuest(it) }
        controller("a guest dial answered as an account", says("SLC2", n)) { ConnectChannel.dialGuest(it) }
        controller("an account dial answered as a guest", says("SLG1", blob(hKey))) { ConnectChannel.open(it, ACCOUNT, isHost = false) }
        controller("an account dial, hung up on", ByteArray(0)) { ConnectChannel.open(it, ACCOUNT, isHost = false) }
        controller("a share dial answered as a guest", says("SLG1", blob(hKey))) { ConnectChannel.dialShare(it, "a-visit", GUEST, hKey) }
        controller("an account dial answered with a share", says("SLS1", blob(n))) { ConnectChannel.open(it, ACCOUNT, isHost = false) }
    }

    // --- Frames ----------------------------------------------------------------------

    /** Android's host, its handshake done (and a hello heard, unless [first]), about to hear what [frames] makes with the key. */
    private fun host(first: Boolean = false, frames: (ByteArray) -> ByteArray): Pair<ConnectChannel, ByteArray> {
        val nonce = Chance.bytes("their nonce", 16)
        val mine = Chance.with("frames") { ByteArray(16).also(Chance::fill) }
        val key = ConnectKeys.session(ACCOUNT, nonce, mine)
        val greeting = if (first) ByteArray(0) else seal(key, deflate(HELLO), "c", 0)
        val s = Script("SLC2".toByteArray() + nonce + greeting + frames(key))
        val ch = Chance.with("frames") { ConnectChannel.open(s, ACCOUNT, isHost = true) }
        check(keyOf(ch).contentEquals(key))
        if (!first) ch.receive()
        return ch to key
    }
    private val HELLO = """{"type":"hello","id":"x","name":"y"}""".toByteArray()

    @Test fun frames() = record("connect/frames", listOf(PROTOCOL),
        "ConnectChannel's frames: four bytes of length, a 12-byte nonce, then AES-256-GCM of the zlib stream of the JSON, with `aad`. " +
            "A zlib stream may be packed another way (Rust's will be): what must agree is that `frame` opens to `json`, and that sealing `zlib` with `nonce` gives `frame`.") {
        val song = QueueEntry("s1|a", "s1", "Ça ira ♪", "The Made-Ups", "", duration = 201, trackGain = -7.5f)
        val msgs = listOf(ConnectMessage.Hello("77aa-ctrl", "Fold", PROTOCOL_VERSION), ConnectMessage.Op(1, RemoteOp.Play(true)), ConnectMessage.Op(2, RemoteOp.Add(1, listOf(song))), ConnectMessage.Ended(""))
        for (isHost in listOf(false, true)) {
            val side = if (isHost) "h" else "c"
            val s = Script("SLC2".toByteArray() + Chance.bytes("the other's nonce", 16))
            val ch = Chance.with("frames out $side") { ConnectChannel.open(s, ACCOUNT, isHost) }
            val key = keyOf(ch)
            msgs.forEachIndexed { i, m ->
                val from = s.heard.size()
                Chance.with("frame $side$i") { ch.send(m) }
                val frame = s.heard.toByteArray().let { it.copyOfRange(from, it.size) }
                val nonce = frame.copyOfRange(4, 16)
                val aad = "seidr-connect/1/$side/$i"
                val z = aes(Cipher.DECRYPT_MODE, key, nonce, aad, frame.copyOfRange(16, frame.size))
                case("side" to side, "seq" to i, "key" to key, "aad" to aad, "nonce" to nonce, "json" to inflate(z).decodeToString(), "zlib" to z, "frame" to frame)
            }
        }
    }

    @Test fun frameRefusals() = record("connect/frame-refusals", listOf(PROTOCOL),
        "What Android's host does with a frame: the `first` on a line, or one after a good hello. EOFException: it took the length, and waits for the rest. " +
            "A `length` counts the nonce, the message and the 16-byte tag. For an `unpacked` size the message is a synced one, its one list's text all x, that makes just that many bytes of JSON.") {
        val text = deflate("""{"type":"op","seq":1,"op":{"type":"play","play":true}}""".toByteArray())
        shared("key", host { ByteArray(0) }.second)
        fun take(name: String, first: Boolean, frame: (ByteArray) -> ByteArray) {
            val (ch, key) = host(first, frame)
            case("name" to name, "first" to first, "frame" to frame(key), "out" to outcome { full(ConnectMessage.serializer(), ch.receive()) })
        }
        for (first in listOf(true, false)) {
            val w = if (first) ", first" else ""
            val seq = if (first) 0L else 1L
            take("a good one$w", first) { seal(it, text, "c", seq) }
            take("a tag that's one bit out$w", first) { k -> seal(k, text, "c", seq).also { it[it.size - 1] = (it[it.size - 1].toInt() xor 1).toByte() } }
            take("another key$w", first) { seal(OTHER, text, "c", seq) }
            take("a number too far on$w", first) { seal(it, text, "c", seq + 1) }
            take("our own side's sent back$w", first) { seal(it, text, "h", seq) }
        }
        take("the same frame again", false) { seal(it, deflate(HELLO), "c", 0) }
        take("not packed", false) { seal(it, """{"type":"ended","reason":"x"}""".toByteArray(), "c", 1) }
        take("packed without zlib's header", false) { k -> seal(k, deflate("""{"type":"ended","reason":"x"}""".toByteArray()).let { it.copyOfRange(2, it.size - 4) }, "c", 1) }
        take("cut off inside the zlib stream", false) { k -> seal(k, text.copyOf(text.size - 8), "c", 1) }
        take("more after the zlib stream", false) { seal(it, text + "tail".toByteArray(), "c", 1) }
        take("an empty message", false) { seal(it, deflate(ByteArray(0)), "c", 1) }
        for (first in listOf(true, false)) for (len in listOf(-1, 0, 27, 28, 256 * 1024, 256 * 1024 + 1, 8 * 1024 * 1024, 8 * 1024 * 1024 + 1))
            case("name" to "a length of $len${if (first) ", first" else ""}", "first" to first, "length" to len, "out" to outcome { host(first) { int(len) }.first.receive() })
        for ((first, sizes) in listOf(true to listOf(2 shl 20, (2 shl 20) + 1), false to listOf((2 shl 20) + 1, 32 shl 20, (32 shl 20) + 1))) for (n in sizes)
            case("name" to "$n unpacked${if (first) ", first" else ""}", "first" to first, "unpacked" to n,
                "out" to outcome { host(first) { seal(it, deflate(padded(n).toByteArray()), "c", if (first) 0 else 1) }.first.receive(); "read" })
        // A guest is always small until it's trusted.
        for (trusted in listOf(false, true)) for (n in listOf(2 shl 20, (2 shl 20) + 1)) {
            val r = both("guest $trusted $n", { s -> ConnectChannel.accept(s, null) { HOST }.let { ch -> ch.receive(); if (trusted) ch.trust(); outcome { ch.receive(); "read" } } },
                { s -> ConnectChannel.dialGuest(s).let { ch -> ch.send(hello); ch.send(ConnectMessage.Synced(mapOf("a" to "x".repeat(n - padded(100).length + padded(100).count { it == 'x' })))) } })
            case("name" to "$n unpacked, from a guest${if (trusted) " that's been let in" else ""}", "first" to false, "guest" to obj("trusted" to trusted), "unpacked" to n, "out" to r.first.getOrThrow())
        }
    }
    private fun padded(n: Int): String { val a = """{"type":"synced","lists":{"a":""""; val b = "\"}}"; return a + "x".repeat(n - a.length - b.length) + b }

    // --- Messages --------------------------------------------------------------------

    @Test fun messages() = record("connect/messages", listOf(PROTOCOL, "share/ShareRules.kt", "share/OwnRules.kt", "playback/MediaItems.kt"),
        "Every message and op. `sent` is the JSON Android puts on the wire (what's at its default is left out); `means` is the same with every field written. " +
            "Reading either must give the same value, and what's written for it must have everything `sent` has.") {
        val song = QueueEntry("s1|k1", "s1", "First Song", "The Made-Ups", "Album One", "al1", "ar1", "mf-s1_0", 201, true, 4, "Road mix", "pl1", "pl-pl1_0", -7.5f, -8.25f, "kit")
        val bare = QueueEntry("s2|k2", "s2", "Second Song")
        val member = Member("a-visit", "kit", "77aa", kid = true, ack = 3, no = Refusal(2, ShareRules.NO_APPROVAL), since = 1_800_000_000_000)
        val state = ConnectMessage.State(ack = 0, version = 1, index = 0, positionMs = 0, playWhenReady = false, playbackState = 1, repeat = 0, shuffle = false)
        val shared = SharedState(listOf(song, bare), 1, 61_000, 1_800_000_000_000, 201_000, true, 3, 2, true, 7, 15, true)
        fun msg(name: String, m: ConnectMessage) {
            val s = Script("SLC2".toByteArray() + ByteArray(16))
            val ch = ConnectChannel.open(s, ACCOUNT, isHost = false)
            val from = s.heard.size()
            ch.send(m)
            val f = s.heard.toByteArray().let { it.copyOfRange(from, it.size) }
            val sent = inflate(aes(Cipher.DECRYPT_MODE, keyOf(ch), f.copyOfRange(4, 16), "seidr-connect/1/c/0", f.copyOfRange(16, f.size))).decodeToString()
            case("name" to name, "sent" to parse(sent), "means" to full(ConnectMessage.serializer(), m))
        }
        msg("hello", ConnectMessage.Hello("77aa", "Fold", PROTOCOL_VERSION))
        msg("hello, everything", ConnectMessage.Hello("77aa", "Fold", PROTOCOL_VERSION, verify = true, visit = true))
        msg("synced", ConnectMessage.Synced(mapOf("Seidr: Profile" to "{}", "Seidr: Settings" to "")))
        msg("own, holding", ConnectMessage.Own(OwnNote("77aa", "Fold", "phone", 12, Hold(1_800_000_000_000, shared, 1_800_000_200_000,
            Peer("cast1", "Kitchen speaker", listOf("192.0.2.7"), 8009, Peer.KIND_SPEAKER, cast = true), listOf(member), mapOf("v1" to 4L)))))
        msg("own, asking", ConnectMessage.Own(OwnNote("77aa", "Fold", "phone", 13, ask = OwnAsk("0b6f", "v2", listOf(NumberedOp(1, ShareOp.Play(true))), 5))))
        msg("shared, asking", ConnectMessage.Shared(ShareNote(ask = Ask("a-visit", "77aa", "robin", "0b6f"))))
        msg("shared, a room", ConnectMessage.Shared(ShareNote(room = Room("0b6f", listOf(member), shared, 9, "S0VZ", 31, "0011223344556677", listOf(Played("s1|k1", 1, 2)), "77aa"))))
        msg("knock", ConnectMessage.Knock("kit", listOf("00112233445566aa")))
        msg("knock, wanting in", ConnectMessage.Knock("kit", listOf("00112233445566aa"), Ask("a-visit", "77aa", "robin", "0b6f", "sam", key = "S0VZ")))
        msg("here", ConnectMessage.Here("robin", "0b6f", "Car phone", "phone", listOf("00112233445566aa")))
        msg("guest", ConnectMessage.Guest("https://music.example", "robin", "not a real password", "visit-1"))
        msg("guest, everything", ConnectMessage.Guest("https://music.example", "kit", "pw", "visit-1", true, "teal", "robin", true, true, true, listOf(member)))
        msg("signin", ConnectMessage.SignIn("https://music.example", "robin", "pw"))
        msg("signin, a kid", ConnectMessage.SignIn("https://music.example", "kit", "pw", "robin"))
        msg("signin, the guest account", ConnectMessage.SignIn("https://music.example", "visitor", "pw", "robin", true))
        msg("signedin", ConnectMessage.SignedIn())
        msg("signedin, it didn't work", ConnectMessage.SignedIn("Wrong password"))
        msg("ended", ConnectMessage.Ended("Someone else is playing here"))
        msg("state", state)
        msg("state, everything", state.copy(ack = 9, version = 4, queue = listOf(song, bare), index = 1, positionMs = 61_000, bufferedMs = 90_000, durationMs = 201_000,
            playWhenReady = true, playbackState = 3, repeat = 2, shuffle = true, volume = 7, maxVolume = 15, volumeSteps = true, session = "visit-1", members = listOf(member),
            requests = listOf(Sharing.Request("r1", "alex", false))))
        msg("state, can be joined and nobody has", state.copy(members = emptyList()))
        msg("state, an empty queue isn't an unchanged one", state.copy(queue = emptyList()))
        for ((n, op) in listOf(
            "set" to RemoteOp.SetQueue(listOf(song, bare), 1, 0), "set, everything" to RemoteOp.SetQueue(listOf(bare), 0, 5_000, false, true, 1),
            "add" to RemoteOp.Add(2, listOf(bare)), "move" to RemoteOp.Move(1, 3, 0), "remove" to RemoteOp.Remove(1, 3), "seek" to RemoteOp.Seek(0, 9_000), "seek, next" to RemoteOp.Seek(2, 0, 9),
            "play" to RemoteOp.Play(true), "pause" to RemoteOp.Play(false), "prepare" to RemoteOp.Prepare, "stop" to RemoteOp.Stop, "repeat" to RemoteOp.Repeat(2), "shuffle" to RemoteOp.Shuffle(true),
            "volume" to RemoteOp.Volume(5), "volume, a press" to RemoteOp.Volume(5, -1), "release" to RemoteOp.Release(), "release, going on elsewhere" to RemoteOp.Release("0b6f"),
            "private" to RemoteOp.Private(true), "answer" to RemoteOp.Answer("r1", true), "letgo" to RemoteOp.LetGo("a-visit"), "letgo, everyone" to RemoteOp.LetGo(),
        )) msg("op: $n", ConnectMessage.Op(7, op))
    }

    @Test fun reading() = record("connect/reading", listOf(PROTOCOL),
        "JSON a peer might send, as Android's host reads it: `means` with every field written, or `refused`, which ends the line. The oddities are kotlinx.serialization's, " +
            "and every note and message goes through it.") {
        val st = """"ack":0,"version":1,"index":0,"positionMs":0,"playWhenReady":false,"playbackState":1,"repeat":0,"shuffle":false"""
        for ((name, text) in listOf(
            "a hello up to 1.9.3 has no version" to """{"type":"hello","id":"tv","name":"TV"}""",
            "unknown fields" to """{"type":"hello","id":"tv","name":"TV","version":9,"new":{"a":[1,2]}}""",
            "type needn't come first" to """{"id":"tv","type":"hello","name":"TV"}""",
            "an unknown message" to """{"type":"dance","id":"tv"}""",
            "no type" to """{"id":"tv","name":"TV"}""",
            "a type that isn't text" to """{"type":1}""",
            "a field that must be there is missing" to """{"type":"hello","id":"tv"}""",
            "null where there must be something" to """{"type":"hello","id":"tv","name":null}""",
            "null for a field with a default" to """{"type":"hello","id":"tv","name":"TV","version":null}""",
            "null for one that may be" to """{"type":"op","seq":1,"op":{"type":"release","to":null}}""",
            "a number in quotes" to """{"type":"hello","id":"tv","name":"TV","version":"6"}""",
            "true in quotes" to """{"type":"hello","id":"tv","name":"TV","visit":"true"}""",
            "a number for text" to """{"type":"hello","id":7,"name":"TV"}""",
            "true for text" to """{"type":"hello","id":true,"name":"TV"}""",
            "a whole number with a point" to """{"type":"hello","id":"tv","name":"TV","version":6.0}""",
            "a whole number with an exponent" to """{"type":"hello","id":"tv","name":"TV","version":6e0}""",
            "a number too big" to """{"type":"hello","id":"tv","name":"TV","version":99999999999}""",
            "the same key twice" to """{"type":"hello","id":"tv","name":"TV","name":"Telly"}""",
            "a comma too many" to """{"type":"hello","id":"tv","name":"TV",}""",
            "text without quotes" to """{"type":"hello","id":tv,"name":"TV"}""",
            "something after it" to """{"type":"hello","id":"tv","name":"TV"} x""",
            "spaces round it" to " \n{\"type\":\"hello\",\"id\":\"tv\",\"name\":\"TV\"}\n",
            "a list" to "[]", "nothing" to "", "null" to "null",
            "a raw line break in text" to "{\"type\":\"hello\",\"id\":\"tv\",\"name\":\"T\nV\"}",
            "a sender that says no more than it needs" to """{"type":"guest","url":"u","username":"home","password":"p","session":"s","kidOf":"robin","once":true,"open":true}""",
            "an op" to """{"type":"op","seq":1,"op":{"type":"seek","index":0,"positionMs":9000}}""",
            "an unknown op" to """{"type":"op","seq":1,"op":{"type":"dance"}}""",
            "an op without its type" to """{"type":"op","seq":1,"op":{"play":true}}""",
            "a volume from 1.16" to """{"type":"op","seq":1,"op":{"type":"volume","volume":5}}""",
            "a song with no artist or album" to """{"type":"op","seq":1,"op":{"type":"add","index":0,"entries":[{"key":"a|1","songId":"a","title":"A"}]}}""",
            "a song with no title" to """{"type":"op","seq":1,"op":{"type":"add","index":0,"entries":[{"key":"a|1","songId":"a"}]}}""",
            "gains as whole numbers" to """{"type":"op","seq":1,"op":{"type":"add","index":0,"entries":[{"key":"a|1","songId":"a","title":"A","trackGain":-7,"albumGain":1e-1}]}}""",
            "a state that says little" to """{"type":"state",$st}""",
            "a state from 1.16, with no volumeSteps" to """{"type":"state",$st,"volume":7,"maxVolume":15}""",
            "a field we don't know inside a member" to """{"type":"state",$st,"members":[{"session":"v","user":"kit","device":"d","mood":"fine"}]}""",
            "a share note of a later version is still a message" to """{"type":"shared","note":{"v":2,"ask":{"session":"v","device":"d","toUser":"robin","toDevice":"t"}}}""",
        )) {
            val r = try { obj("means" to full(ConnectMessage.serializer(), host { seal(it, deflate(text.toByteArray()), "c", 1) }.first.receive())) } catch (e: java.io.IOException) { refusal(e) }
            case("name" to name, "json" to text, "out" to r)
        }
    }

    // --- Bluetooth ---------------------------------------------------------------------

    @Test fun bluetooth() = record("connect/bluetooth", listOf("share/ShareRules.kt", "share/Nearby.kt"),
        "The service data a host advertises over Bluetooth LE under `service`, what's read out of it, the filter that finds it, and the hashes that show two devices are on one server. " +
            "The rest of the advert is put together by the phone's Bluetooth stack, so it isn't here.") {
        shared("service", field(Nearby::class.java, "SERVICE").toString())
        for ((psm, tag) in listOf(0x80 to "0011223344556677", 0xff to "ffeeddccbbaa9988", 0x25 to "0000000000000000"))
            call("advert", null, obj("psm" to psm, "tag" to tag), ShareRules.advert(psm, tag))
        val good = ShareRules.advert(0xc1, "0011223344556677")
        for ((n, b) in listOf("ours" to good, "longer" to good + byteArrayOf(1, 2), "one short" to good.copyOf(9), "a later version" to good.copyOf().also { it[0] = 2 },
            "empty" to ByteArray(0), "none" to null)) call("readAdvert", n, b, ShareRules.readAdvert(b)?.let { (psm, tag) -> obj("psm" to psm, "tag" to tag) })
        for ((n, t) in listOf("anyone" to null, "one" to "0011223344556677")) call("advertFilter", n, t, ShareRules.advertFilter(t).let { obj("data" to it.first, "mask" to it.second) })

        val salt = Chance.bytes("places salt", 32)
        fun pl(id: String, name: String, public: Boolean = true) = Playlist(id, name, public = public)
        fun places(name: String, l: List<Playlist>, salt: ByteArray) =
            call("places", name, obj("lists" to l.map { obj("id" to it.id, "name" to it.name, "public" to it.public) }, "salt" to salt), ShareRules.places(l, salt))
        val few = listOf(pl("p1", "Road mix"), pl("p2", "Private", false), pl("p3", "Seidr: Listening"), pl("p4", "Seidr: Queue"), pl("p5", " Seidr: Profile "), pl("p6", "seidr: small s"), pl("p7", "Seidr:no space"))
        places("public ones only, Seidr's own first, never a shared queue's", few, salt)
        places("another salt", few, ByteArray(32))
        places("none", emptyList(), salt)
        places("more than fit: 40 of each, by the hash of the id", (1..45).map { pl("x$it", "Mix $it") } + (1..42).map { pl("s$it", "Seidr: Listening") }, salt)
    }
}
