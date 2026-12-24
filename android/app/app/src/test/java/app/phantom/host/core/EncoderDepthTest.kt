package app.phantom.host.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class EncoderDepthTest {
    /** Fa girare `seconds` finestre con un encoder simulato: frame al secondo in funzione delle immagini in lavorazione. */
    private fun run(d: EncoderDepth, seconds: Int, from: Int = 0, fps: (Int) -> Double): Int {
        var highest = 0
        for (s in from until from + seconds) {
            d.onWindow(s * 1000L, fps(d.depth), loaded = true)
            highest = maxOf(highest, d.depth)
        }
        return highest
    }

    @Test
    fun aPipelineLimitedByOurCapGetsMoreImages() {
        // 88 ms per immagine, ma l'encoder ne regge 60 al secondo: servono più immagini insieme
        val d = EncoderDepth()
        run(d, 60) { n -> minOf(60.0, n / 0.088) }
        assertEquals(5, d.depth)
    }

    @Test
    fun anEncoderAtItsLimitGetsFewerImages() {
        // 35 fps comunque: ogni immagine in più è solo ritardo
        val d = EncoderDepth()
        run(d, 60) { 35.0 }
        assertEquals(2, d.depth)
    }

    @Test
    fun aGoodValueIsRarelyDisturbed() {
        // con 2 si perde, con 4 non si guadagna: resta 3, e nel secondo minuto si prova al massimo due volte
        val d = EncoderDepth()
        val model = { n: Int -> if (n <= 2) 40.0 else 57.0 }
        run(d, 60, 0, model)
        var away = 0
        for (s in 60 until 180) {
            d.onWindow(s * 1000L, model(d.depth), loaded = true)
            if (d.depth != 3) away++
        }
        assertTrue("secondi fuori dal valore giusto: $away su 120", away <= 16)
    }

    @Test
    fun withoutImagesWaitingNothingIsTried() {
        val d = EncoderDepth()
        for (s in 0 until 60) {
            d.onWindow(s * 1000L, 20.0, loaded = false)
            assertEquals(3, d.depth)
        }
    }
}
