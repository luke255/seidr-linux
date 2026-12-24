package eu.bradshaw.seidr.ui.wrapped
import androidx.compose.ui.graphics.Color
internal object WrappedColours { val Cream = Color(0xFFF8F1E1.toInt()) }
fun h(c: Color) = "%06x".format(c.v and 0xFFFFFF)
fun b(f: Float) = "%08x".format(f.toRawBits())
fun main(a: Array<String>) { for (y in 1900..2199) { val w = WrappedYear.of(y)
  println(listOf("$y", h(w.ground), h(w.card), h(w.ink), listOf(w.pink,w.orange,w.yellow,w.sky,w.blue).joinToString(",") { h(it.colour) }, w.brightWords.joinToString(",") { h(it) }, w.lettering.joinToString(",") { h(it) },
   w.confetti.ordinal, w.wave.ordinal, b(w.phase), b(w.pitch),
   w.ribbons.joinToString(";") { r -> listOf(r.a.x,r.a.y,r.b.x,r.b.y,r.width).joinToString(" ") { b(it) } + " " + (if (r.tail) 1 else 0) + " " + r.colours.joinToString(",") { h(it) } },
   w.flakes.joinToString(";") { f -> listOf(f.x,f.y,f.size,f.turn,f.fall,f.spin).joinToString(" ") { b(it) } + " " + h(f.colour) }).joinToString("|")) } }
