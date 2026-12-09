package app.phantom.host.stream

enum class CaptureMode(val label: String) {
    ROOT("Root (cattura + tocco/tastiera)"),
    SHIZUKU("Shizuku (controllo completo senza root)"),
    MEDIA_PROJECTION("Standard (video; controllo con Accessibilità)"),
}

enum class StreamProfile(val maxShortSide: Int, val fps: Int, val label: String) {
    P1080_120(1080, 120, "1080p · 120 fps (predefinito)"),
    P1080_60(1080, 60, "1080p · 60 fps (bilanciato)"),
    P720_60(720, 60, "720p · 60 fps (leggero)"),
}

data class HostRunConfig(
    val port: Int = 47800,
    val profile: StreamProfile = StreamProfile.P1080_120,
    val preferHevc: Boolean = true,
    val mode: CaptureMode = CaptureMode.ROOT,
    /** Intra-refresh: rinfresco graduale al posto dei keyframe periodici interi (meno picchi, sperimentale). */
    val intraRefresh: Boolean = false,
    /**
     * Encoder alimentato dalla GPU (dalla 1.7.0): il display virtuale disegna in una texture e si passa l'immagine
     * all'encoder solo quando la rete la può portare. Spento: come fino alla 1.6.3 (display virtuale direttamente
     * sull'encoder). Se la GPU non parte si torna da soli al percorso di prima.
     */
    val gpuFeed: Boolean = true,
)
