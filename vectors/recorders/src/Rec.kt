package eu.bradshaw.seidr.vectors

import kotlinx.serialization.KSerializer
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.lang.reflect.Modifier
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.Provider
import java.security.SecureRandom
import java.security.SecureRandomSpi
import java.security.Security
import java.security.spec.ECGenParameterSpec
import java.util.Base64
import java.util.zip.GZIPInputStream

/*
 * What the recorders share. A recorder is a JUnit test that calls Android's own code and
 * writes what it said; nothing here may hold an expected answer.
 */

/** Everything written goes under this folder; `record.sh` sets it. */
private val OUT = File(requireNotNull(System.getenv("SEIDR_VECTORS_OUT")) { "run these through record.sh" })
private val COMMIT = System.getenv("SEIDR_VECTORS_COMMIT") ?: "unknown"

/** One file of recordings. [from]: the Android files its answers come from, under `app/src/main/java/eu/bradshaw/seidr/`. */
class Rec(private val path: String, private val from: List<String>, private val about: String) {
    private val extra = linkedMapOf<String, JsonElement>()
    private val cases = mutableListOf<JsonElement>()

    /** Something the cases refer to by name, or how they were made. */
    fun shared(name: String, value: Any?) { extra[name] = j(value) }

    fun case(vararg parts: Pair<String, Any?>) { cases += obj(*parts) }

    /** A call to [fn] that's expected to be clear from its [input] alone. */
    fun call(fn: String, name: String?, input: Any?, out: Any?) =
        case(*listOfNotNull("fn" to fn, name?.let { "name" to it }, "in" to input, "out" to out).toTypedArray())

    fun write() {
        val all = obj("about" to about, "from" to from, "commit" to COMMIT) + extra + ("cases" to JsonArray(cases))
        val f = File(OUT, "$path.json")
        f.parentFile!!.mkdirs()
        val names = cases.mapNotNull { ((it as? JsonObject)?.let { o -> o["fn"].toString() to o["name"] })?.takeIf { p -> p.second != null } }
        val twice = names.groupingBy { it }.eachCount().filterValues { it > 1 }.keys
        check(twice.isEmpty()) { "$path: two cases have one name: $twice" }
        f.writeText(StringBuilder().also { pretty(JsonObject(all), 0, it) }.append('\n').toString())
    }
}

fun record(path: String, from: List<String>, about: String, body: Rec.() -> Unit) = Rec(path, from, about).apply(body).write()

fun obj(vararg parts: Pair<String, Any?>) = JsonObject(LinkedHashMap<String, JsonElement>().apply { for ((k, v) in parts) put(k, j(v)) })

private const val WIDE = 150

/** JSON with one thing to a line, but anything short enough kept on one. */
private fun pretty(e: JsonElement, indent: Int, out: StringBuilder) {
    val flat = flat(e)
    if ((indent > 0 && flat.length + indent <= WIDE) || e is JsonPrimitive) { out.append(flat); return }
    val pad = " ".repeat(indent + 1)
    when (e) {
        is JsonObject -> {
            out.append("{\n")
            e.entries.forEachIndexed { i, (k, v) ->
                out.append(pad).append(JsonPrimitive(k)).append(": ")
                pretty(v, indent + 1, out)
                out.append(if (i < e.size - 1) ",\n" else "\n")
            }
            out.append(" ".repeat(indent)).append('}')
        }
        is JsonArray -> {
            out.append("[\n")
            // Numbers and short words fill the line.
            if (e.all { it is JsonPrimitive && it.toString().length < 24 }) {
                val line = StringBuilder(pad)
                e.forEachIndexed { i, v ->
                    val s = v.toString() + if (i < e.size - 1) ", " else ""
                    if (line.length + s.length > WIDE) { out.append(line.trimEnd()).append('\n'); line.setLength(0); line.append(pad) }
                    line.append(s)
                }
                out.append(line.trimEnd()).append('\n')
            } else e.forEachIndexed { i, v ->
                out.append(pad)
                pretty(v, indent + 1, out)
                out.append(if (i < e.size - 1) ",\n" else "\n")
            }
            out.append(" ".repeat(indent)).append(']')
        }
        else -> out.append(flat)
    }
}

private fun flat(e: JsonElement): String = when (e) {
    is JsonObject -> e.entries.joinToString(", ", "{", "}") { (k, v) -> "${JsonPrimitive(k)}: ${flat(v)}" }
    is JsonArray -> e.joinToString(", ", "[", "]") { flat(it) }
    else -> e.toString()
}

// --- Values -------------------------------------------------------------------------------

/** Exact: the bits, and the number for people. */
fun f32(x: Float): JsonElement = JsonObject(linkedMapOf("f32" to JsonPrimitive("%08x".format(x.toRawBits())), "is" to readable(x.toDouble())))
fun f64(x: Double): JsonElement = JsonObject(linkedMapOf("f64" to JsonPrimitive("%016x".format(x.toRawBits())), "is" to readable(x)))
/** Several at once: the bits, then the numbers. */
fun f32s(x: FloatArray): JsonElement = JsonObject(linkedMapOf(
    "f32" to JsonPrimitive(x.joinToString(" ") { "%08x".format(it.toRawBits()) }), "is" to JsonPrimitive(x.joinToString(" ") { short(it.toDouble()) })))

private fun short(x: Double) = "%.5g".format(java.util.Locale.ROOT, x).let { if ('.' in it && 'e' !in it) it.trimEnd('0').trimEnd('.') else it }
private fun readable(x: Double): JsonElement = if (x.isNaN() || x.isInfinite()) JsonPrimitive(x.toString()) else JsonPrimitive(short(x).toDouble())

fun hex(b: ByteArray): String = b.joinToString("") { "%02x".format(it) }
fun unhex(s: String): ByteArray = s.chunked(2).map { it.toInt(16).toByte() }.toByteArray()

/**
 * Any answer as JSON: bytes as hex, enums by name, floats exactly ([f32]), a data class by its
 * fields, with `is` naming which it is when it's one of several.
 */
fun j(v: Any?): JsonElement = when (v) {
    null -> JsonNull
    is JsonElement -> v
    is String -> JsonPrimitive(v)
    is Boolean -> JsonPrimitive(v)
    is Float -> f32(v)
    is Double -> f64(v)
    is Number -> JsonPrimitive(v)
    is Enum<*> -> JsonPrimitive(v.name)
    is ByteArray -> JsonPrimitive(hex(v))
    is IntArray -> JsonArray(v.map { JsonPrimitive(it) })
    is Pair<*, *> -> JsonArray(listOf(j(v.first), j(v.second)))
    is IndexedValue<*> -> JsonPrimitive(v.index)
    is Map<*, *> -> JsonObject(LinkedHashMap<String, JsonElement>().apply { for ((k, x) in v) put(k.toString(), j(x)) })
    is Iterable<*> -> JsonArray(v.map(::j))
    is java.time.temporal.TemporalAccessor -> JsonPrimitive(v.toString())
    else -> {
        val c = v.javaClass
        require(c.name.startsWith("eu.bradshaw.seidr")) { "how should ${c.name} look?" }
        val out = LinkedHashMap<String, JsonElement>()
        if (c.interfaces.any { it.name.startsWith("eu.bradshaw.seidr") }) out["is"] = JsonPrimitive(c.simpleName)
        for (f in c.declaredFields) {
            if (Modifier.isStatic(f.modifiers) || f.name.startsWith("$")) continue
            f.isAccessible = true
            out[f.name] = j(f.get(v))
        }
        JsonObject(out)
    }
}

/** With every field written, defaults and nulls too: what a value means, however little of it was sent. */
private val whole = Json { encodeDefaults = true; explicitNulls = true }
fun <T> full(s: KSerializer<T>, v: T): JsonElement = whole.encodeToJsonElement(s, v)

fun parse(s: String): JsonElement = Json.parseToJsonElement(s)

/** What [f] returned, or how it refused. */
fun outcome(f: () -> Any?): JsonElement = try { obj("ok" to f()) } catch (e: Exception) { refusal(e) }
fun refusal(e: Throwable): JsonObject = obj("refused" to e.javaClass.simpleName, "why" to e.message?.substringBefore('\n')?.takeIf { e.javaClass.name.startsWith("java.io.IOException") || e.javaClass.name.startsWith("eu.bradshaw") })

/** The JSON inside a note's comment (after [prefix]). Only to show it: what's proved is `decode`. */
fun unpack(comment: String, prefix: String): String =
    GZIPInputStream(ByteArrayInputStream(Base64.getDecoder().decode(comment.removePrefix(prefix)))).use { it.readBytes() }.decodeToString()

fun gzip(b: ByteArray): ByteArray = ByteArrayOutputStream().also { o -> java.util.zip.GZIPOutputStream(o).use { it.write(b) } }.toByteArray()
fun b64(b: ByteArray): String = Base64.getEncoder().encodeToString(b)

/** A private field of Android's, so that what's recorded is what it holds rather than a copy. */
fun field(owner: Class<*>, name: String, of: Any? = null): Any? = owner.getDeclaredField(name).apply { isAccessible = true }.get(of)

// --- Chance -------------------------------------------------------------------------------

/**
 * `SecureRandom()` gives what [Chance.with] says: the n-th request on a thread is the start of
 * SHA-256(label/n/0) SHA-256(label/n/1)… Android's code runs as it is, with nonces that never change.
 */
object Chance {
    private class Stream(val label: String) { var calls = 0 }
    private val here = ThreadLocal<Stream?>()

    fun fill(out: ByteArray) {
        val s = here.get() ?: Stream("nobody asked for this").also(here::set)
        bytes("${s.label}/${s.calls++}", out.size).copyInto(out)
    }

    fun <T> with(label: String, f: () -> T): T {
        val was = here.get()
        here.set(Stream(label))
        try { return f() } finally { here.set(was) }
    }

    /** [n] made-up bytes, always the same for [label]. */
    fun bytes(label: String, n: Int): ByteArray {
        val out = ByteArrayOutputStream()
        var i = 0
        while (out.size() < n) out.write(MessageDigest.getInstance("SHA-256").digest("$label/${i++}".toByteArray()))
        return out.toByteArray().copyOf(n)
    }

    /** A P-256 key pair that's always the same for [label]. */
    fun keys(label: String): KeyPair = with(label) { KeyPairGenerator.getInstance("EC").run { initialize(ECGenParameterSpec("secp256r1")); generateKeyPair() } }

    fun install() { if (Security.getProvider("SeidrVectors") == null) Security.insertProviderAt(FixedProvider(), 1) }
}

class FixedRandom : SecureRandomSpi() {
    override fun engineSetSeed(seed: ByteArray) {}
    override fun engineNextBytes(bytes: ByteArray) = Chance.fill(bytes)
    override fun engineGenerateSeed(n: Int) = ByteArray(n).also(Chance::fill)
}

/** Key pairs from the usual maker, drawing on [Chance]. */
class FixedKeys : java.security.KeyPairGeneratorSpi() {
    private val real = KeyPairGenerator.getInstance("EC", "SunEC")
    override fun initialize(size: Int, random: SecureRandom?) = real.initialize(size, SecureRandom())
    override fun initialize(spec: java.security.spec.AlgorithmParameterSpec, random: SecureRandom?) = real.initialize(spec, SecureRandom())
    override fun generateKeyPair(): KeyPair = real.generateKeyPair()
}

private class FixedProvider : Provider("SeidrVectors", 1.0, "the same bytes every time") {
    init {
        put("SecureRandom.SeidrVectors", FixedRandom::class.java.name)
        put("KeyPairGenerator.EC", FixedKeys::class.java.name)
    }
}

/** Every recorder's base: chance is fixed before any of Android's classes can ask for it. */
abstract class Recorder {
    companion object {
        init {
            Chance.install()
            java.util.Locale.setDefault(java.util.Locale.UK)
            java.util.TimeZone.setDefault(java.util.TimeZone.getTimeZone("UTC"))
        }
    }
}
