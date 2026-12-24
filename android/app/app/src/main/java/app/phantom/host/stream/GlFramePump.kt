package app.phantom.host.stream

import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLContext
import android.opengl.EGLDisplay
import android.opengl.EGLExt
import android.opengl.EGLSurface
import android.opengl.GLES11Ext
import android.opengl.GLES20
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.view.Surface
import app.phantom.host.core.EncoderDepth
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.abs

/**
 * Encoder alimentato dalla GPU (dalla 1.7.0).
 *
 * Fino alla 1.6.3 il display virtuale disegnava direttamente sulla superficie dell'encoder: ogni cambiamento dello
 * schermo diventava un frame codificato, anche quando la rete era ferma. Quei frame finivano in coda e, con la coda
 * piena, lo scarto alla sorgente li buttava e ripartiva da un keyframe: nei test del 09/12 su 5G ~55 keyframe al
 * minuto, ognuno con un'immagine ferma e un picco di bitrate.
 *
 * Qui il display virtuale disegna in una texture ([inputSurface], una `SurfaceTexture`) e un thread OpenGL copia
 * l'immagine sulla superficie dell'encoder solo quando [mayEncode] lo consente (la coda di invio non è piena, vedi
 * `PhantomHost.encodeAllowed`) e non più spesso di `maxFps`. Se la rete è ferma l'immagine aspetta; al via libera si
 * codifica la più recente come un frame normale: nessun frame codificato si butta, quindi nessun keyframe per
 * ripartire. È lo stesso schema di scrcpy dalla 3.0 (display virtuale → texture → OpenGL → encoder), che gira anche
 * nel worker `app_process` della modalità Root.
 *
 * Dalla 1.7.1 si aspetta anche l'encoder: un'immagine nuova parte solo se l'encoder ne ha meno di
 * tante (3 all'inizio, poi decide [EncoderDepth]) ancora in lavorazione (disegnate e non ancora uscite, vedi [onEncoded]). Con la 1.7.0 il disegno
 * non aspettava: quando l'encoder non teneva i 60 fps (a 864×1920 nei test del 10/12 ne faceva 39) le immagini si
 * accodavano davanti a lui e la «codifica» arrivava a 463 ms, lo stesso difetto della 1.5.0 (232 ms) che sul percorso
 * senza GPU risolve `KEY_MAX_FPS_TO_ENCODER`. Così l'attesa resta qui, dove si tiene solo l'immagine più recente.
 *
 * Dalla 1.7.2 il contesto OpenGL chiede la priorità alta (`EGL_IMG_context_priority`, come il compositore di Android):
 * la copia è un lavoro da niente, ma con un gioco che occupa la GPU restava in coda dietro ai suoi disegni.
 *
 * Se qualcosa va storto dentro OpenGL l'errore finisce in [failure]: la sessione torna al percorso di prima.
 */
class GlFramePump(
    private val encoderSurface: Surface,
    private val width: Int,
    private val height: Int,
    maxFps: Int,
    /** Via libera all'encoder; il parametro dice se si chiede per un'immagine nuova (non un nuovo tentativo). */
    private val mayEncode: (fresh: Boolean) -> Boolean,
) : AutoCloseable {
    private val thread = HandlerThread("phantom-gl", Process.THREAD_PRIORITY_URGENT_DISPLAY).apply { start() }
    private val handler = Handler(thread.looper)
    private val minIntervalNs = 1_000_000_000L / maxFps.coerceAtLeast(1)

    // Stato OpenGL: solo dal thread `phantom-gl`.
    private var eglDisplay: EGLDisplay = EGL14.EGL_NO_DISPLAY
    private var eglContext: EGLContext = EGL14.EGL_NO_CONTEXT
    private var eglSurface: EGLSurface = EGL14.EGL_NO_SURFACE
    private var program = 0
    private var textureId = 0
    private var aPosition = -1
    private var aTexCoord = -1
    private var uTexMatrix = -1
    private var uSampler = -1
    private var surfaceTexture: SurfaceTexture? = null
    private var surface: Surface? = null
    private val texMatrix = FloatArray(16)
    private val quad: FloatBuffer = floatBuffer(
        // x, y, s, t: due triangoli a tutto schermo
        -1f, -1f, 0f, 0f,
        1f, -1f, 1f, 0f,
        -1f, 1f, 0f, 1f,
        1f, 1f, 1f, 1f,
    )

    /** Il display ha già mandato almeno un'immagine (prima un ridisegno darebbe un frame nero). */
    private var hasImage = false
    /** Un'immagine arrivata dal display e non ancora passata all'encoder. */
    private var pending = false
    /** L'immagine in attesa va disegnata con l'istante attuale (ridisegno chiesto, non un frame nuovo). */
    private var pendingIsRefresh = false
    /** L'immagine in attesa è già stata contata fra quelle trattenute. */
    private var pendingCountedHeld = false
    /** L'immagine in attesa è già stata contata fra quelle che aspettano l'encoder. */
    private var pendingCountedBusy = false
    private var lastDrawNs = 0L
    private var lastPtsNs = 0L
    private var retryScheduled = false
    @Volatile
    private var released = false
    @Volatile
    private var closed = false

    /** Errore di OpenGL o dell'encoder durante la sessione (la sessione torna al percorso senza GPU). */
    @Volatile
    var failure: Throwable? = null
        private set

    /** Immagini passate all'encoder. */
    val framesDrawn = AtomicLong(0)
    /** Immagini arrivate dal display mentre l'encoder era trattenuto (codificate dopo, o sostituite da una più nuova). */
    val framesHeld = AtomicLong(0)
    /** Immagini che hanno aspettato perché l'encoder era ancora occupato con le precedenti (dalla 1.7.1). */
    val framesEncoderBusy = AtomicLong(0)
    /** Volte in cui l'encoder non ha restituito le immagini attese entro [ENCODER_STALL_NS] e il conto è ripartito. */
    val encoderResyncs = AtomicLong(0)
    /** Immagini più numerose rimaste in lavorazione nell'encoder (per il log, si azzera con [takeMaxInFlight]). */
    private val maxInFlightSeen = AtomicInteger(0)

    /** Quante immagini tenere in lavorazione. Solo dal thread `phantom-gl`. */
    private val encoderDepth = EncoderDepth()
    private var depthWindowNs = 0L
    private var depthFrames = 0
    private var depthBusy = 0L
    @Volatile
    private var currentDepth = encoderDepth.depth

    /** Attesa media fra la cattura e il passaggio all'encoder (somma in ns e immagini, vedi [takeWaitMs]). */
    private val waitSumNs = AtomicLong(0)
    private val waitCount = AtomicInteger(0)

    /** Il contesto OpenGL ha ottenuto la priorità alta. */
    @Volatile
    var highPriority = false
        private set

    /** Immagini disegnate e non ancora uscite dall'encoder. */
    private val inFlight = AtomicInteger(0)
    @Volatile
    private var lastEncodedNs = 0L

    /** Superficie su cui far disegnare il display virtuale. */
    val inputSurface: Surface

    init {
        val latch = CountDownLatch(1)
        var error: Throwable? = null
        handler.post {
            try {
                setUp()
            } catch (t: Throwable) {
                error = t
                tearDown()
            } finally {
                latch.countDown()
            }
        }
        if (!latch.await(SETUP_TIMEOUT_MS, TimeUnit.MILLISECONDS)) {
            released = true
            thread.quitSafely()
            throw IllegalStateException("OpenGL non pronto entro $SETUP_TIMEOUT_MS ms")
        }
        error?.let {
            thread.quitSafely()
            throw it
        }
        inputSurface = surface ?: throw IllegalStateException("superficie di ingresso mancante")
    }

    /**
     * Ridisegna l'immagine corrente anche se lo schermo è fermo (con l'istante attuale): serve quando si chiede un
     * keyframe, che altrimenti aspetterebbe il prossimo cambiamento dello schermo.
     */
    fun refresh() {
        if (released) return
        handler.post {
            if (released || surfaceTexture == null || !hasImage) return@post
            if (!pending) {
                pending = true
                pendingIsRefresh = true
                pendingCountedHeld = false
                pendingCountedBusy = false
            }
            drawWhenAllowed()
        }
    }

    /**
     * L'encoder ha restituito un frame (da chiamare dal thread che legge l'uscita dell'encoder, per ogni frame che non
     * sia solo configurazione): libera un posto e, se un'immagine aspettava, la disegna subito. Un frame ripetuto
     * dall'encoder da solo (`KEY_REPEAT_PREVIOUS_FRAME_AFTER`) non ha un'immagine corrispondente: il conto non scende
     * sotto zero.
     */
    fun onEncoded() {
        lastEncodedNs = System.nanoTime()
        while (true) {
            val n = inFlight.get()
            if (n <= 0 || inFlight.compareAndSet(n, n - 1)) break
        }
        if (released) return
        handler.post {
            noteEncodedForDepth()
            drawWhenAllowed()
        }
    }

    /** Una finestra al secondo per [EncoderDepth]. */
    private fun noteEncodedForDepth() {
        val now = System.nanoTime()
        if (depthWindowNs == 0L) {
            depthWindowNs = now
            depthBusy = framesEncoderBusy.get()
            depthFrames = 0
            return
        }
        depthFrames++
        val elapsed = now - depthWindowNs
        if (elapsed < DEPTH_WINDOW_NS) return
        val busy = framesEncoderBusy.get()
        // carico: almeno metà dei frame usciti aveva dietro un'immagine che aspettava l'encoder. Una finestra lunga vuol
        // dire che lo schermo si era fermato, e non dice nulla
        val loaded = elapsed < 2 * DEPTH_WINDOW_NS && depthFrames >= 10 && (busy - depthBusy) * 2 >= depthFrames
        encoderDepth.onWindow(now / 1_000_000L, depthFrames * 1e9 / elapsed, loaded)
        currentDepth = encoderDepth.depth
        depthWindowNs = now
        depthBusy = busy
        depthFrames = 0
    }

    /** Immagini ammesse adesso in lavorazione nell'encoder (per il log). */
    val depth: Int get() = currentDepth

    /** Attesa media (ms) fra la cattura dello schermo e il passaggio all'encoder dall'ultima chiamata, per il log. */
    fun takeWaitMs(): Long {
        val n = waitCount.getAndSet(0)
        val sum = waitSumNs.getAndSet(0)
        return if (n > 0) sum / n / 1_000_000L else 0L
    }

    /** Il massimo di immagini in lavorazione nell'encoder visto dall'ultima chiamata (per il log). */
    fun takeMaxInFlight(): Int = maxInFlightSeen.getAndSet(inFlight.get())

    /**
     * Smette di passare immagini all'encoder (da chiamare prima di fermare l'encoder): un disegno in corso che fallisce
     * perché l'encoder se ne va non conta come errore. Poi [close].
     */
    fun stop() {
        released = true
    }

    override fun close() {
        if (closed) return
        closed = true
        released = true
        val latch = CountDownLatch(1)
        handler.post {
            try {
                tearDown()
            } finally {
                latch.countDown()
            }
        }
        latch.await(CLOSE_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        thread.quitSafely()
    }

    private fun setUp() {
        eglDisplay = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
        check(eglDisplay != EGL14.EGL_NO_DISPLAY) { "eglGetDisplay: nessun display" }
        val version = IntArray(2)
        check(EGL14.eglInitialize(eglDisplay, version, 0, version, 1)) { "eglInitialize: ${eglError()}" }
        val attributes = intArrayOf(
            EGL14.EGL_RED_SIZE, 8,
            EGL14.EGL_GREEN_SIZE, 8,
            EGL14.EGL_BLUE_SIZE, 8,
            EGL14.EGL_ALPHA_SIZE, 8,
            EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
            EGL_RECORDABLE_ANDROID, 1,
            EGL14.EGL_NONE,
        )
        val configs = arrayOfNulls<EGLConfig>(1)
        val count = IntArray(1)
        check(EGL14.eglChooseConfig(eglDisplay, attributes, 0, configs, 0, 1, count, 0) && count[0] > 0) {
            "eglChooseConfig: ${eglError()}"
        }
        val config = configs[0] ?: throw IllegalStateException("eglChooseConfig: nessuna configurazione")
        val extensions = EGL14.eglQueryString(eglDisplay, EGL14.EGL_EXTENSIONS).orEmpty()
        if (extensions.contains("EGL_IMG_context_priority")) {
            // è una richiesta: il driver può dare meno (o rifiutare, e allora si crea il contesto normale)
            eglContext = EGL14.eglCreateContext(
                eglDisplay,
                config,
                EGL14.EGL_NO_CONTEXT,
                intArrayOf(
                    EGL14.EGL_CONTEXT_CLIENT_VERSION, 2,
                    EGL_CONTEXT_PRIORITY_LEVEL_IMG, EGL_CONTEXT_PRIORITY_HIGH_IMG,
                    EGL14.EGL_NONE,
                ),
                0,
            )
            if (eglContext != EGL14.EGL_NO_CONTEXT) {
                val got = IntArray(1)
                highPriority = EGL14.eglQueryContext(eglDisplay, eglContext, EGL_CONTEXT_PRIORITY_LEVEL_IMG, got, 0) &&
                    got[0] == EGL_CONTEXT_PRIORITY_HIGH_IMG
            }
            EGL14.eglGetError()
        }
        if (eglContext == EGL14.EGL_NO_CONTEXT) {
            eglContext = EGL14.eglCreateContext(
                eglDisplay,
                config,
                EGL14.EGL_NO_CONTEXT,
                intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE),
                0,
            )
        }
        check(eglContext != EGL14.EGL_NO_CONTEXT) { "eglCreateContext: ${eglError()}" }
        eglSurface = EGL14.eglCreateWindowSurface(eglDisplay, config, encoderSurface, intArrayOf(EGL14.EGL_NONE), 0)
        check(eglSurface != EGL14.EGL_NO_SURFACE) { "eglCreateWindowSurface: ${eglError()}" }
        check(EGL14.eglMakeCurrent(eglDisplay, eglSurface, eglSurface, eglContext)) { "eglMakeCurrent: ${eglError()}" }

        program = buildProgram(VERTEX_SHADER, FRAGMENT_SHADER)
        aPosition = GLES20.glGetAttribLocation(program, "aPosition")
        aTexCoord = GLES20.glGetAttribLocation(program, "aTexCoord")
        uTexMatrix = GLES20.glGetUniformLocation(program, "uTexMatrix")
        uSampler = GLES20.glGetUniformLocation(program, "sTexture")
        check(aPosition >= 0 && aTexCoord >= 0 && uTexMatrix >= 0) { "shader: attributi mancanti" }

        val ids = IntArray(1)
        GLES20.glGenTextures(1, ids, 0)
        textureId = ids[0]
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, textureId)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE)
        checkGl("texture")

        val st = SurfaceTexture(textureId)
        // il display virtuale disegna già alla misura dell'encoder: la copia è 1:1
        st.setDefaultBufferSize(width, height)
        st.setOnFrameAvailableListener({ onFrameAvailable() }, handler)
        surfaceTexture = st
        surface = Surface(st)
    }

    private fun onFrameAvailable() {
        if (released) return
        try {
            // si prende sempre l'immagine più recente (quelle intermedie si perdono, ed è giusto così)
            surfaceTexture?.updateTexImage() ?: return
            hasImage = true
            pending = true
            pendingIsRefresh = false
            pendingCountedHeld = false
            pendingCountedBusy = false
            drawWhenAllowed()
        } catch (t: Throwable) {
            fail(t)
        }
    }

    /** Disegna l'immagine in attesa se l'encoder può riceverla adesso; altrimenti riprova più tardi. */
    private fun drawWhenAllowed() {
        if (released || !pending || failure != null) return
        val now = System.nanoTime()
        val wait = lastDrawNs + minIntervalNs - now
        if (lastDrawNs != 0L && wait > 0) {
            retryIn(wait)
            return
        }
        // prima l'encoder: con troppe immagini in lavorazione la nuova aspetta qui (onEncoded la ridisegna appena si
        // libera un posto). Se l'encoder non restituisce nulla per un po' (sospeso, o ha scartato un'immagine) il conto
        // riparte, per non fermarsi per sempre
        if (inFlight.get() >= currentDepth) {
            val last = maxOf(lastEncodedNs, lastDrawNs)
            if (now - last < ENCODER_STALL_NS) {
                if (!pendingCountedBusy) {
                    pendingCountedBusy = true
                    framesEncoderBusy.incrementAndGet()
                }
                retryIn(BUSY_RETRY_NS)
                return
            }
            inFlight.set(0)
            encoderResyncs.incrementAndGet()
        }
        val allowed = try {
            mayEncode(!pendingCountedHeld)
        } catch (_: Throwable) {
            true
        }
        if (!allowed) {
            if (!pendingCountedHeld) {
                pendingCountedHeld = true
                framesHeld.incrementAndGet()
            }
            retryIn(HOLD_RETRY_NS)
            return
        }
        try {
            draw(now)
        } catch (t: Throwable) {
            fail(t)
        }
    }

    private fun retryIn(delayNs: Long) {
        if (retryScheduled) return
        retryScheduled = true
        val ms = ((delayNs + 999_999L) / 1_000_000L).coerceAtLeast(1L)
        handler.postDelayed({
            retryScheduled = false
            drawWhenAllowed()
        }, ms)
    }

    private fun draw(nowNs: Long) {
        val st = surfaceTexture ?: return
        st.getTransformMatrix(texMatrix)
        GLES20.glViewport(0, 0, width, height)
        GLES20.glUseProgram(program)
        GLES20.glActiveTexture(GLES20.GL_TEXTURE0)
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, textureId)
        if (uSampler >= 0) GLES20.glUniform1i(uSampler, 0)
        GLES20.glUniformMatrix4fv(uTexMatrix, 1, false, texMatrix, 0)
        quad.position(0)
        GLES20.glVertexAttribPointer(aPosition, 2, GLES20.GL_FLOAT, false, STRIDE, quad)
        GLES20.glEnableVertexAttribArray(aPosition)
        quad.position(2)
        GLES20.glVertexAttribPointer(aTexCoord, 2, GLES20.GL_FLOAT, false, STRIDE, quad)
        GLES20.glEnableVertexAttribArray(aTexCoord)
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
        GLES20.glDisableVertexAttribArray(aPosition)
        GLES20.glDisableVertexAttribArray(aTexCoord)
        checkGl("disegno")
        // istante del frame: quello di cattura del display (stesso orologio di `System.nanoTime`), così la latenza
        // misurata comprende anche l'attesa; per un ridisegno o un orologio diverso, adesso. Sempre crescente: l'encoder
        // scarta i frame che non vanno avanti nel tempo
        val captured = st.timestamp
        var pts = if (pendingIsRefresh || captured <= 0L || abs(nowNs - captured) > CLOCK_SKEW_NS) nowNs else captured
        if (pts <= lastPtsNs) pts = lastPtsNs + 1_000L
        EGLExt.eglPresentationTimeANDROID(eglDisplay, eglSurface, pts)
        check(EGL14.eglSwapBuffers(eglDisplay, eglSurface)) { "eglSwapBuffers: ${eglError()}" }
        if (!pendingIsRefresh && pts == captured) {
            waitSumNs.addAndGet((nowNs - captured).coerceAtLeast(0L))
            waitCount.incrementAndGet()
        }
        lastPtsNs = pts
        lastDrawNs = nowNs
        pending = false
        pendingIsRefresh = false
        framesDrawn.incrementAndGet()
        val n = inFlight.incrementAndGet()
        maxInFlightSeen.accumulateAndGet(n) { a, b -> maxOf(a, b) }
    }

    private fun fail(t: Throwable) {
        // con la pipeline in chiusura (l'encoder se ne va) gli errori sono attesi
        if (!released && failure == null) failure = t
    }

    private fun tearDown() {
        try {
            surfaceTexture?.setOnFrameAvailableListener(null)
        } catch (_: Throwable) {
        }
        try {
            surface?.release()
        } catch (_: Throwable) {
        }
        try {
            surfaceTexture?.release()
        } catch (_: Throwable) {
        }
        surface = null
        surfaceTexture = null
        if (eglDisplay != EGL14.EGL_NO_DISPLAY) {
            try {
                if (program != 0) GLES20.glDeleteProgram(program)
                if (textureId != 0) GLES20.glDeleteTextures(1, intArrayOf(textureId), 0)
            } catch (_: Throwable) {
            }
            try {
                EGL14.eglMakeCurrent(eglDisplay, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
                if (eglSurface != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(eglDisplay, eglSurface)
                if (eglContext != EGL14.EGL_NO_CONTEXT) EGL14.eglDestroyContext(eglDisplay, eglContext)
                EGL14.eglReleaseThread()
                // su Android il display EGL conta le inizializzazioni: questa chiude solo la nostra
                EGL14.eglTerminate(eglDisplay)
            } catch (_: Throwable) {
            }
        }
        program = 0
        textureId = 0
        eglSurface = EGL14.EGL_NO_SURFACE
        eglContext = EGL14.EGL_NO_CONTEXT
        eglDisplay = EGL14.EGL_NO_DISPLAY
    }

    private fun buildProgram(vertexSource: String, fragmentSource: String): Int {
        val vs = compile(GLES20.GL_VERTEX_SHADER, vertexSource)
        val fs = compile(GLES20.GL_FRAGMENT_SHADER, fragmentSource)
        val p = GLES20.glCreateProgram()
        check(p != 0) { "glCreateProgram" }
        GLES20.glAttachShader(p, vs)
        GLES20.glAttachShader(p, fs)
        GLES20.glLinkProgram(p)
        val status = IntArray(1)
        GLES20.glGetProgramiv(p, GLES20.GL_LINK_STATUS, status, 0)
        GLES20.glDeleteShader(vs)
        GLES20.glDeleteShader(fs)
        if (status[0] == 0) {
            val log = GLES20.glGetProgramInfoLog(p)
            GLES20.glDeleteProgram(p)
            throw IllegalStateException("glLinkProgram: $log")
        }
        return p
    }

    private fun compile(type: Int, source: String): Int {
        val shader = GLES20.glCreateShader(type)
        check(shader != 0) { "glCreateShader" }
        GLES20.glShaderSource(shader, source)
        GLES20.glCompileShader(shader)
        val status = IntArray(1)
        GLES20.glGetShaderiv(shader, GLES20.GL_COMPILE_STATUS, status, 0)
        if (status[0] == 0) {
            val log = GLES20.glGetShaderInfoLog(shader)
            GLES20.glDeleteShader(shader)
            throw IllegalStateException("glCompileShader: $log")
        }
        return shader
    }

    private fun checkGl(what: String) {
        val error = GLES20.glGetError()
        check(error == GLES20.GL_NO_ERROR) { "OpenGL ($what): 0x${Integer.toHexString(error)}" }
    }

    private fun eglError(): String = "0x${Integer.toHexString(EGL14.eglGetError())}"

    companion object {
        /** `EGL_RECORDABLE_ANDROID`: superficie adatta a un encoder (costante di `EGLExt` da Android 8). */
        private const val EGL_RECORDABLE_ANDROID = 0x3142
        private const val SETUP_TIMEOUT_MS = 3_000L
        private const val CLOSE_TIMEOUT_MS = 1_000L
        /** Con l'encoder trattenuto si richiede il via libera ogni tanto (ns). */
        private const val HOLD_RETRY_NS = 4_000_000L
        /** Finestra di misura per [EncoderDepth] (ns). */
        private const val DEPTH_WINDOW_NS = 1_000_000_000L
        /** Costanti di `EGL_IMG_context_priority` (non ci sono in `EGL14`). */
        private const val EGL_CONTEXT_PRIORITY_LEVEL_IMG = 0x3100
        private const val EGL_CONTEXT_PRIORITY_HIGH_IMG = 0x3101
        /** Encoder occupato: si riprova dopo questo tempo (ns), oltre al ridisegno appena esce un frame. */
        private const val BUSY_RETRY_NS = 2_000_000L
        /** Nessun frame dall'encoder per così tanto con immagini in lavorazione: il conto riparte (ns). */
        private const val ENCODER_STALL_NS = 250_000_000L
        /** Istante di cattura più lontano di così da adesso: orologio diverso, si usa adesso (ns). */
        private const val CLOCK_SKEW_NS = 5_000_000_000L
        private const val STRIDE = 4 * 4

        private val VERTEX_SHADER = """
            attribute vec4 aPosition;
            attribute vec4 aTexCoord;
            uniform mat4 uTexMatrix;
            varying vec2 vTexCoord;
            void main() {
                gl_Position = aPosition;
                vTexCoord = (uTexMatrix * aTexCoord).xy;
            }
        """.trimIndent()

        private val FRAGMENT_SHADER = """
            #extension GL_OES_EGL_image_external : require
            precision mediump float;
            varying vec2 vTexCoord;
            uniform samplerExternalOES sTexture;
            void main() {
                gl_FragColor = texture2D(sTexture, vTexCoord);
            }
        """.trimIndent()

        private fun floatBuffer(vararg values: Float): FloatBuffer =
            ByteBuffer.allocateDirect(values.size * 4).order(ByteOrder.nativeOrder()).asFloatBuffer().apply {
                put(values)
                position(0)
            }
    }
}
