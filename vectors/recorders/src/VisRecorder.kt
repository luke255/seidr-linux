package eu.bradshaw.seidr.vectors

import eu.bradshaw.seidr.vis.Autotune
import eu.bradshaw.seidr.vis.LogoMotion
import org.junit.Test

class VisRecorder : Recorder() {
    // --- Autotune -------------------------------------------------------------------------------

    /** A made-up device: how long a frame takes it, in whole nanoseconds, shown on the next tick of a 60 Hz panel. */
    private class Load(val base: Long, val pixels: Long)

    @Test fun autotune() = record("vis/autotune", listOf("vis/Autotune.kt"),
        "Autotune, fed made-up frames. Each case starts one with `start`, `target` and `qualityFirst`, its first onFrame at 1 s. `steps` in order: {frames, dt} calls onFrame that many times, each dt ns after the last; " +
            "{said} is what the last of them returned, if not NONE, and where that left it; {preset} is presetChanged and {retarget} is retarget, both at the last frame's time.") {
        shared("levels", Autotune.LEVELS.map { listOf(it.scale, it.meshX, it.meshY, it.transitions) })
        class Run(val name: String, val start: Int, val target: Float, val quality: Boolean = false) {
            val a = Autotune(start, target, quality); var now = 1_000_000_000L; val steps = mutableListOf<Any?>()
            private var n = 0; private var dt = 0L; private var fresh = true
            private fun flush() { if (n > 0) steps += obj("frames" to n, "dt" to dt); n = 0 }
            private fun state() = arrayOf("level" to a.level, "fps" to a.fps, "basis" to a.basisFps, "pace" to a.pace, "typical" to a.typicalLevel())
            /** [seconds] of [load], each frame as long as its quality costs, held to the pace. */
            fun play(seconds: Int, load: Load) { val end = now + seconds * 1_000_000_000L; while (now < end) {
                val s = (a.current.scale * 100).toLong()
                val cost = load.base + load.pixels * s * s / 10_000
                val tick = 16_666_667L; val pace = Math.round(60.0 / a.pace)
                frame(if (fresh) 0 else maxOf((cost + tick - 1) / tick, pace) * tick) } }
            fun frame(d: Long) {
                if (d != dt) { flush(); dt = d }
                now += d; n++; fresh = false
                val r = a.onFrame(now)
                if (r != Autotune.Change.NONE) { flush(); steps += obj("said" to r, *state()) }
            }
            fun preset(known: Int?) { flush(); steps += obj("preset" to known, "changed" to a.presetChanged(now, known), *state()) }
            fun retarget(fps: Float) { flush(); a.retarget(fps, now); steps += obj("retarget" to fps.toInt(), *state()) }
            fun done(r: Rec) { flush(); steps += obj("end" to true, *state()); r.case("name" to name, "start" to start, "target" to target.toInt(), "qualityFirst" to quality, "steps" to steps) }
        }
        fun run(name: String, start: Int, target: Float = 60f, quality: Boolean = false, f: Run.() -> Unit) = Run(name, start, target, quality).also(f).done(this)
        val easy = Load(3_000_000, 5_000_000); val pixels = Load(3_000_000, 60_000_000); val equations = Load(40_000_000, 2_000_000); val hopeless = Load(90_000_000, 5_000_000); val middling = Load(3_000_000, 22_000_000)
        run("plenty of room: up to the best", 4) { play(20, easy) }
        run("too many pixels: down, then feeling for the top", 2) { play(25, pixels) }
        run("a step up that costs frames is the limit", 5) { play(25, middling) }
        run("it isn't the pixels: the quality comes back", 2) { play(15, equations) }
        run("too heavy", 2) { play(15, hopeless) }
        run("quality first: half the frames before anything else", 2, quality = true) { play(20, pixels) }
        run("quality first at 30: nothing to halve", 2, 30f, true) { play(10, pixels) }
        run("30 as a last resort", 3) { play(8, hopeless); retarget(30f); play(12, pixels) }
        run("presets, one after another", 3) { play(15, pixels); preset(null); play(14, easy); preset(9); play(12, middling); preset(null); play(3, hopeless); preset(99); play(5, easy) }
        run("a hitch is let go, twice in a row isn't", 2) { play(3, easy); repeat(3) { frame(50_000_000) }; play(3, easy); repeat(80) { frame(18_500_000) }; play(3, easy) }
        run("a long gap", 2) { play(3, easy); frame(5_000_000_000); play(3, easy) }
        run("a start off the ladder", 99) { play(4, easy) }
    }

    // --- The logo -------------------------------------------------------------------------------

    @Test fun logo() = record("vis/logo", listOf("vis/LogoMotion.kt"),
        "LogoMotion, fed made-up sound a frame of the screen at a time. Each case is one object at `rate` Hz; `sound` is a list of [steps, frames a step, kind, amp, half]. A step calls step(pcm, frames, rate, dt) with dt = frames/rate as 32-bit, `frames` stereo frames of: " +
            "square: +16384 while (i / half) is even, else -16384, both sides, i counting on from the case's first frame; noise: x = (x * 1103515245 + 12345) mod 2^31 from x = 1, one for left then one for right, ((x >> 16) & 32767) - 16384. Each is times amp, over 2^24. " +
            "`still` is a step with no sound: step(empty, 0, rate, 1/60). `seen` has the state after some steps, counted from 1: `circles` as twelve 32-bit floats, `shade`, `dropping`.") {
        fun run(name: String, rate: Int, every: Int, vararg sound: List<Any>) {
            val m = LogoMotion(); var x = 1L; var at = 0L; var n = 0; val seen = mutableListOf<Any?>(); var was = false
            seen += obj("step" to 0, "circles" to f32s(m.circles), "shade" to m.shade, "dropping" to m.dropping)
            for (s in sound) { val steps = s[0] as Int; val frames = s[1] as Int; val kind = s[2] as String; val amp = s[3] as Int; val half = s[4] as Int
                repeat(steps) {
                    if (kind == "still") m.step(FloatArray(0), 0, rate, 1 / 60f)
                    else {
                        val pcm = FloatArray(frames * 2) { i ->
                            val v = if (kind == "square") (if ((at + i / 2) / half % 2 == 0L) 16_384 else -16_384) else { x = (x * 1_103_515_245L + 12_345L) and 0x7fffffffL; ((x shr 16) and 32_767L).toInt() - 16_384 }
                            (v * amp) / 16_777_216f
                        }
                        at += frames
                        m.step(pcm, frames, rate, frames / rate.toFloat())
                    }
                    n++
                    if (n % every == 0 || m.dropping != was) seen += obj("step" to n, "circles" to f32s(m.circles), "shade" to m.shade, "dropping" to m.dropping)
                    was = m.dropping
                }
            }
            case("name" to name, "rate" to rate, "sound" to sound.toList(), "seen" to seen)
        }
        run("silence", 48_000, 30, listOf(60, 800, "square", 0, 100)); run("nothing yet", 48_000, 30, listOf(60, 0, "still", 0, 1))
        run("bass", 48_000, 15, listOf(90, 800, "square", 700, 400), listOf(60, 800, "square", 20, 400)); run("treble", 44_100, 15, listOf(90, 735, "square", 300, 3))
        run("noise", 44_100, 20, listOf(120, 735, "noise", 400, 1)); run("noise, at 192 kHz", 192_000, 20, listOf(60, 3_200, "noise", 400, 1))
        run("quiet, then loud: a drop", 48_000, 20, listOf(300, 800, "noise", 60, 1), listOf(240, 800, "square", 900, 300), listOf(60, 0, "still", 0, 1))
        run("a pause isn't one, and nor is another too soon", 48_000, 60, listOf(300, 800, "noise", 60, 1), listOf(70, 800, "square", 0, 1), listOf(200, 800, "square", 900, 300), listOf(300, 800, "noise", 60, 1), listOf(120, 800, "square", 900, 300))
        call("pole", null, "150, 250, 2500 and 4000 Hz, at 44100, 48000 and 192000", f32s(FloatArray(12) { LogoMotion.pole(listOf(150f, 250f, 2_500f, 4_000f)[it % 4], listOf(44_100, 48_000, 192_000)[it / 4]) }))
    }
}
