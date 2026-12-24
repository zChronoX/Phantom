package app.phantom.host.core

/**
 * Quante immagini tenere in lavorazione nell'encoder quando lo schermo ne produce più di quante ne escono (dalla 1.7.2).
 *
 * Con la 1.7.1 erano sempre 3. Nei log dell'11–23/12 l'encoder ha due stati: ~57 fps con 39 ms di codifica, oppure ~35 fps
 * con ~88 ms, a 864p e a 720p allo stesso modo. Tre immagini ogni 88 ms fanno 34 al secondo: da quei numeri non si
 * capisce se il limite è l'encoder (allora 3 sono troppe, aggiungono solo ritardo) o il nostro tetto (allora sono poche).
 * Si prova: ogni tanto si cambia di uno per qualche secondo e si tiene il valore che dà più frame; a parità di frame,
 * il più basso, che dà meno ritardo.
 *
 * Niente dipendenze da Android: si prova nei test JVM. Si usa da un thread solo.
 */
class EncoderDepth(
    private val min: Int = 2,
    private val max: Int = 5,
    start: Int = 3,
) {
    private var base = start.coerceIn(min, max)
    private var trial = 0
    private var baseSum = 0.0
    private var baseCount = 0
    private var trialSum = 0.0
    private var trialCount = 0
    private var skipNext = false
    private var nextTrialMs = 0L
    private var upNext = true
    private var failures = 0

    /** Immagini ammesse in lavorazione adesso. */
    val depth: Int get() = if (trial != 0) trial else base

    /**
     * Una finestra di circa un secondo: frame usciti dall'encoder al secondo, e se per buona parte del tempo c'erano
     * immagini che aspettavano l'encoder (senza, i frame dipendono da quanto si muove lo schermo e non dicono nulla).
     */
    fun onWindow(nowMs: Long, fps: Double, loaded: Boolean) {
        if (!loaded) {
            // la prova non è confrontabile: si riparte da capo
            trial = 0
            resetSamples()
            return
        }
        if (skipNext) {
            // la prima finestra dopo un cambio mescola i due valori
            skipNext = false
            return
        }
        if (trial == 0) {
            baseSum += fps
            baseCount++
            if (baseCount < WINDOWS || nowMs < nextTrialMs) {
                if (baseCount >= 2 * WINDOWS) {
                    // si tiene la media recente
                    baseSum /= 2
                    baseCount /= 2
                }
                return
            }
            var next = if (upNext) base + 1 else base - 1
            if (next !in min..max) {
                upNext = !upNext
                next = if (upNext) base + 1 else base - 1
            }
            if (next !in min..max) return
            trial = next
            trialSum = 0.0
            trialCount = 0
            skipNext = true
            return
        }
        trialSum += fps
        trialCount++
        if (trialCount < WINDOWS) return
        val before = baseSum / baseCount
        val after = trialSum / trialCount
        val better = if (trial > base) after >= before * UP_GAIN else after >= before * DOWN_KEEP
        if (better) {
            base = trial
            failures = 0
            nextTrialMs = nowMs
        } else {
            failures++
            // le due direzioni sono peggiori: il valore è giusto, si riprova di rado
            nextTrialMs = nowMs + if (failures >= 2) RETRY_LONG_MS else RETRY_MS
            upNext = !upNext
            skipNext = true
        }
        trial = 0
        resetSamples()
    }

    private fun resetSamples() {
        baseSum = 0.0
        baseCount = 0
        trialSum = 0.0
        trialCount = 0
    }

    companion object {
        /** Finestre per ogni misura. */
        private const val WINDOWS = 3
        /** Un'immagine in più si tiene solo se porta almeno il 10% di frame in più. */
        private const val UP_GAIN = 1.10
        /** Una in meno si tiene se non se ne perde più del 4%. */
        private const val DOWN_KEEP = 0.96
        private const val RETRY_MS = 5_000L
        private const val RETRY_LONG_MS = 60_000L
    }
}
