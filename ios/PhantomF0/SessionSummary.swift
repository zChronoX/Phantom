import Foundation

// Riepilogo dell'intera sessione per la diagnosi (dalla 1.7.1).
//
// Fino alla 1.7.0 la diagnosi conteneva solo la fotografia dell'HUD nel momento in cui la si preparava: dopo una prova
// di rete l'encoder era appena ripartito (nel 5G del 10/12 «0 fps») e i criteri «ci siamo» non si potevano verificare.
// Qui si accumula la telemetria di tutta la sessione, finestra per finestra (~0,5 s), separata per tipo di
// collegamento e minuto per minuto, escludendo il background e le prove di rete.
//
// Solo Foundation e tipi propri (niente binding del core): si prova con swiftc da solo (vedi Tests/run-tests.sh).

/// Contatori cumulativi del rapporto dell'host (dalla 1.7.1; da un host più vecchio i campi nuovi valgono 0).
struct SessionHostSample {
    var targetKbps: UInt32 = 0
    /// Tempo medio dalla cattura all'uscita dall'encoder nell'ultimo secondo (µs).
    var encodeLatencyUs: UInt32 = 0
    var keyframes: UInt32 = 0
    var keyframesPeriodic: UInt32 = 0
    var keyframesClient: UInt32 = 0
    var keyframesHost: UInt32 = 0
    var keyframesRestart: UInt32 = 0
    /// Frame saltati alla sorgente, immagini trattenute comprese.
    var framesSkipped: UInt32 = 0
    /// Immagini non codificate perché la coda di invio era piena (comprese in `framesSkipped`).
    var framesHeld: UInt32 = 0
    /// Immagini che hanno aspettato l'encoder ancora occupato.
    var framesEncoderBusy: UInt32 = 0
}

/// Una finestra della telemetria.
struct SessionSampleInput {
    var at: Date
    /// Durata della finestra (s).
    var seconds: Double
    /// Collegamento: «LAN», «P2P diretto», «P2P relay».
    var link: String
    /// `false` in background e durante la prova di rete: la finestra non conta.
    var videoActive: Bool
    /// Identità della connessione: cambia a ogni riconnessione (i contatori ripartono da zero).
    var connectionId: Int
    var framesReceived: Int
    var receivedMbps: Double
    var latenciesMs: [Double]
    var host: SessionHostSample?
    // contatori cumulativi del client
    var framesOk: UInt64
    var framesLost: UInt64
    var keyRequestsAfterLoss: UInt64
    var keyRequestsDecoder: UInt64
}

/// Totali di un collegamento o di un minuto.
struct SessionBucket {
    var seconds = 0.0
    var framesReceived = 0
    /// Obiettivo dell'host a ogni finestra (Mbit/s).
    var targetsMbps: [Double] = []
    /// Bitrate ricevuto nelle finestre con lo schermo in movimento (Mbit/s).
    var movingMbps: [Double] = []
    /// Latenze dalla cattura al decoder, a gradini di 1 ms (l'ultimo raccoglie tutto da 3 s in su).
    var latencyHistogram = [Int](repeating: 0, count: 3001)
    var latencyCount = 0
    /// Tempo di codifica riportato dall'host (ms), uno per finestra.
    var encodeMs: [Double] = []
    var keyPeriodic: UInt64 = 0
    var keyClient: UInt64 = 0
    var keyHost: UInt64 = 0
    var keyRestart: UInt64 = 0
    /// Keyframe da un host che non dice la causa (prima della 1.7.1).
    var keyUnknown: UInt64 = 0
    var framesOk: UInt64 = 0
    var framesLost: UInt64 = 0
    /// Frame buttati dopo la codifica (svuotamenti della coda).
    var framesSkipped: UInt64 = 0
    var framesHeld: UInt64 = 0
    var framesEncoderBusy: UInt64 = 0
    var keyRequestsAfterLoss: UInt64 = 0
    var keyRequestsDecoder: UInt64 = 0

    var keyframes: UInt64 { keyPeriodic + keyClient + keyHost + keyRestart + keyUnknown }
    /// Keyframe dovuti alla rete (chiesti dall'iPhone o dall'host): sono quelli che il criterio vuole sotto 1 al minuto.
    var networkKeyframes: UInt64 { keyClient + keyHost + keyUnknown }
    /// Tutte le immagini che lo schermo ha prodotto e che potevano diventare frame.
    var producedFrames: UInt64 { framesOk + framesLost + framesSkipped + framesHeld }

    mutating func addLatencies(_ values: [Double]) {
        for v in values where v.isFinite && v >= 0 {
            let i = min(Int(v.rounded()), latencyHistogram.count - 1)
            latencyHistogram[i] += 1
            latencyCount += 1
        }
    }

    /// Percentile della latenza (ms), `nil` senza campioni.
    func latencyPercentile(_ q: Double) -> Double? {
        guard latencyCount > 0 else { return nil }
        let rank = max(1, Int((Double(latencyCount) * q).rounded(.up)))
        var seen = 0
        for (ms, n) in latencyHistogram.enumerated() {
            seen += n
            if seen >= rank { return Double(ms) }
        }
        return Double(latencyHistogram.count - 1)
    }

    static func median(_ values: [Double]) -> Double? {
        percentile(values, 0.5)
    }

    static func percentile(_ values: [Double], _ q: Double) -> Double? {
        guard !values.isEmpty else { return nil }
        let sorted = values.sorted()
        let i = min(sorted.count - 1, max(0, Int((Double(sorted.count - 1) * q).rounded())))
        return sorted[i]
    }
}

/// Accumula la telemetria della sessione e la scrive per la diagnosi. Si usa da una coda sola (`ioQueue`).
struct SessionSummary {
    /// Finestre con almeno così tanti frame al secondo contano come «schermo in movimento» per il bitrate ricevuto.
    static let movingFps = 20.0
    /// Righe del minuto per minuto, al massimo (le più vecchie si tolgono).
    static let maxMinutes = 240

    private(set) var startedAt: Date?
    private(set) var links: [String: SessionBucket] = [:]
    private(set) var linkOrder: [String] = []
    private(set) var minutes: [(key: String, link: String, bucket: SessionBucket)] = []

    private var lastConnection: Int?
    private var prevHost = SessionHostSample()
    private var prevOk: UInt64 = 0
    private var prevLost: UInt64 = 0
    private var prevKeyLoss: UInt64 = 0
    private var prevKeyDecoder: UInt64 = 0

    init() {}

    /// Contatore cumulativo che può ripartire da zero (connessione nuova, encoder nuovo): se scende, conta il valore
    /// nuovo per intero.
    static func delta<T: BinaryInteger>(_ now: T, _ before: T) -> UInt64 {
        now >= before ? UInt64(now - before) : UInt64(now)
    }

    mutating func add(_ s: SessionSampleInput) {
        if startedAt == nil { startedAt = s.at }
        if lastConnection != s.connectionId {
            // connessione nuova: i contatori dell'host e del client ripartono da zero
            lastConnection = s.connectionId
            prevHost = SessionHostSample()
            prevOk = 0
            prevLost = 0
            prevKeyLoss = 0
            prevKeyDecoder = 0
        }
        var b = SessionBucket()
        b.framesOk = Self.delta(s.framesOk, prevOk)
        b.framesLost = Self.delta(s.framesLost, prevLost)
        b.keyRequestsAfterLoss = Self.delta(s.keyRequestsAfterLoss, prevKeyLoss)
        b.keyRequestsDecoder = Self.delta(s.keyRequestsDecoder, prevKeyDecoder)
        prevOk = s.framesOk
        prevLost = s.framesLost
        prevKeyLoss = s.keyRequestsAfterLoss
        prevKeyDecoder = s.keyRequestsDecoder
        if let h = s.host {
            let total = Self.delta(h.keyframes, prevHost.keyframes)
            b.keyPeriodic = Self.delta(h.keyframesPeriodic, prevHost.keyframesPeriodic)
            b.keyClient = Self.delta(h.keyframesClient, prevHost.keyframesClient)
            b.keyHost = Self.delta(h.keyframesHost, prevHost.keyframesHost)
            b.keyRestart = Self.delta(h.keyframesRestart, prevHost.keyframesRestart)
            let known = b.keyPeriodic + b.keyClient + b.keyHost + b.keyRestart
            b.keyUnknown = total > known ? total - known : 0
            let skippedAll = Self.delta(h.framesSkipped, prevHost.framesSkipped)
            b.framesHeld = Self.delta(h.framesHeld, prevHost.framesHeld)
            b.framesSkipped = skippedAll > b.framesHeld ? skippedAll - b.framesHeld : 0
            b.framesEncoderBusy = Self.delta(h.framesEncoderBusy, prevHost.framesEncoderBusy)
            prevHost = h
        }
        guard s.videoActive, s.seconds > 0 else { return }
        b.seconds = s.seconds
        b.framesReceived = s.framesReceived
        if let h = s.host, h.targetKbps > 0 {
            b.targetsMbps.append(Double(h.targetKbps) / 1000.0)
        }
        if s.seconds > 0, Double(s.framesReceived) / s.seconds >= Self.movingFps {
            b.movingMbps.append(s.receivedMbps)
        }
        b.addLatencies(s.latenciesMs)
        if let h = s.host, h.encodeLatencyUs > 0, s.framesReceived > 0 {
            b.encodeMs.append(Double(h.encodeLatencyUs) / 1000.0)
        }

        if links[s.link] == nil {
            links[s.link] = SessionBucket()
            linkOrder.append(s.link)
        }
        links[s.link]?.merge(b)

        let key = Self.minuteFormatter.string(from: s.at)
        if let last = minutes.last, last.key == key {
            var m = last.bucket
            m.merge(b)
            minutes[minutes.count - 1] = (key: key, link: s.link, bucket: m)
        } else {
            minutes.append((key: key, link: s.link, bucket: b))
            if minutes.count > Self.maxMinutes { minutes.removeFirst(minutes.count - Self.maxMinutes) }
        }
    }

    static let minuteFormatter: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "HH:mm"
        return f
    }()

    /// Testo per la diagnosi.
    func report() -> String {
        guard startedAt != nil else {
            return "Nessun dato: la sessione non ha ancora mostrato video."
        }
        var lines: [String] = []
        let total = links.values.reduce(0.0) { $0 + $1.seconds }
        lines.append("Video attivo per \(Self.duration(total)) (esclusi background e prove di rete).")
        lines.append("I valori sono di tutta la sessione, non di un solo istante come la fotografia dell'HUD.")
        for link in linkOrder {
            guard let b = links[link], b.seconds >= 1 else { continue }
            lines.append("")
            lines.append("[\(link) · \(Self.duration(b.seconds))]")
            lines.append(contentsOf: Self.describe(b).map { "  " + $0 })
            if link.hasPrefix("P2P") {
                lines.append("  " + Self.criteria(b))
            }
        }
        if !minutes.isEmpty {
            lines.append("")
            lines.append("Minuto per minuto (obiettivo e ricevuto in Mbit/s, latenza p95, keyframe dovuti alla rete/tutti, immagini non codificate):")
            for m in minutes where m.bucket.seconds >= 1 {
                let b = m.bucket
                var target = "–"
                if let t = SessionBucket.median(b.targetsMbps) { target = Self.f1(t) }
                let rx = Self.f1(Self.receivedMbps(b))
                var p95 = "–"
                if let p = b.latencyPercentile(0.95) { p95 = "\(Int(p)) ms" }
                var line = "\(m.key) · \(m.link) · obiettivo \(target) · ricevuto \(rx) · latenza p95 \(p95)"
                line += " · keyframe \(b.networkKeyframes)/\(b.keyframes)"
                line += " · non codificate \(Self.percent(b.framesHeld, b.producedFrames))"
                let bad = b.framesLost + b.framesSkipped
                if bad > 0 { line += " · persi o buttati \(bad)" }
                lines.append(line)
            }
        }
        return lines.joined(separator: "\n")
    }

    static func describe(_ b: SessionBucket) -> [String] {
        var out: [String] = []
        let minutes = max(b.seconds / 60.0, 1.0 / 60.0)
        let target = SessionBucket.median(b.targetsMbps)
        let low = SessionBucket.percentile(b.targetsMbps, 0.1)
        let moving = SessionBucket.median(b.movingMbps)
        var bitrate = "Bitrate: obiettivo mediano "
        if let t = target { bitrate += "\(f1(t)) Mbit/s" } else { bitrate += "–" }
        if let low = low { bitrate += " (10% del tempo sotto \(f1(low)))" }
        bitrate += " · ricevuto mediano con lo schermo in movimento "
        if let m = moving { bitrate += "\(f1(m)) Mbit/s" } else { bitrate += "–" }
        out.append(bitrate)
        var latency = "Latenza cattura → decoder: p50 \(num(b.latencyPercentile(0.5))), "
        latency += "p95 \(num(b.latencyPercentile(0.95))), p99 \(num(b.latencyPercentile(0.99))) ms · codifica media "
        if !b.encodeMs.isEmpty {
            let mean = b.encodeMs.reduce(0, +) / Double(b.encodeMs.count)
            latency += "\(num(mean)) ms (p95 \(num(SessionBucket.percentile(b.encodeMs, 0.95))) ms)"
        } else {
            latency += "–"
        }
        out.append(latency)
        let produced = b.producedFrames
        var frames = "Frame: ricevuti \(b.framesOk), persi \(b.framesLost) (\(percent(b.framesLost, produced))), "
        frames += "buttati dall'host \(b.framesSkipped) (\(percent(b.framesSkipped, produced)))"
        frames += " · immagini non codificate perché la rete era piena \(b.framesHeld) (\(percent(b.framesHeld, produced)))"
        frames += ", in attesa dell'encoder \(b.framesEncoderBusy)"
        out.append(frames)
        var keys = "Keyframe: \(b.keyframes) (\(f1(Double(b.keyframes) / minutes)) al minuto) · periodici \(b.keyPeriodic), "
        keys += "chiesti dall'iPhone \(b.keyClient), dall'host \(b.keyHost), di avvio \(b.keyRestart)"
        if b.keyUnknown > 0 { keys += ", senza causa (host prima della 1.7.1) \(b.keyUnknown)" }
        keys += " · richieste dell'iPhone: per perdite \(b.keyRequestsAfterLoss), per il decoder \(b.keyRequestsDecoder)"
        out.append(keys)
        return out
    }

    /// I criteri «ci siamo» decisi l'08/12 per il 5G in auto.
    static func criteria(_ b: SessionBucket) -> String {
        let minutes = max(b.seconds / 60.0, 1.0 / 60.0)
        let lostShare = b.producedFrames > 0 ? Double(b.framesLost + b.framesSkipped) / Double(b.producedFrames) : 0
        let keyRate = Double(b.networkKeyframes) / minutes
        let target = SessionBucket.median(b.targetsMbps)
        let p95 = b.latencyPercentile(0.95)
        var lostOk: Bool?
        if b.producedFrames > 0 { lostOk = lostShare < 0.02 }
        var targetOk: Bool?
        if let t = target { targetOk = t > 4 }
        var latencyOk: Bool?
        if let p = p95 { latencyOk = p < 150 }
        var text = "Criteri: frame persi o buttati < 2% → \(pct(lostShare)) \(mark(lostOk))"
        text += " · keyframe dovuti alla rete < 1 al minuto → \(f1(keyRate)) \(mark(keyRate < 1))"
        text += " · obiettivo mediano > 4 Mbit/s → \(num1(target)) \(mark(targetOk))"
        text += " · latenza p95 < 150 ms → \(num(p95)) \(mark(latencyOk))"
        return text
    }

    static func mark(_ ok: Bool?) -> String {
        guard let ok = ok else { return "?" }
        return ok ? "sì" : "no"
    }

    /// Numero intero o trattino.
    static func num(_ v: Double?) -> String {
        guard let v = v, v.isFinite else { return "–" }
        return "\(Int(v.rounded()))"
    }

    /// Numero con un decimale o trattino.
    static func num1(_ v: Double?) -> String {
        guard let v = v, v.isFinite else { return "–" }
        return f1(v)
    }

    static func receivedMbps(_ b: SessionBucket) -> Double {
        // media pesata sul tempo: le finestre sono tutte di circa mezzo secondo
        b.movingMbps.isEmpty ? 0 : b.movingMbps.reduce(0, +) / Double(b.movingMbps.count)
    }

    static func duration(_ seconds: Double) -> String {
        let s = Int(seconds.rounded())
        if s < 60 { return "\(s) s" }
        if s < 3600 { return "\(s / 60) min \(s % 60) s" }
        return "\(s / 3600) h \((s % 3600) / 60) min"
    }

    static func f1(_ v: Double) -> String { String(format: "%.1f", v) }

    static func pct(_ share: Double) -> String { String(format: "%.1f%%", share * 100) }

    static func percent(_ part: UInt64, _ whole: UInt64) -> String {
        whole == 0 ? "0%" : pct(Double(part) / Double(whole))
    }
}

extension SessionBucket {
    mutating func merge(_ o: SessionBucket) {
        seconds += o.seconds
        framesReceived += o.framesReceived
        targetsMbps.append(contentsOf: o.targetsMbps)
        movingMbps.append(contentsOf: o.movingMbps)
        if o.latencyCount > 0 {
            for i in 0..<latencyHistogram.count { latencyHistogram[i] += o.latencyHistogram[i] }
            latencyCount += o.latencyCount
        }
        encodeMs.append(contentsOf: o.encodeMs)
        keyPeriodic += o.keyPeriodic
        keyClient += o.keyClient
        keyHost += o.keyHost
        keyRestart += o.keyRestart
        keyUnknown += o.keyUnknown
        framesOk += o.framesOk
        framesLost += o.framesLost
        framesSkipped += o.framesSkipped
        framesHeld += o.framesHeld
        framesEncoderBusy += o.framesEncoderBusy
        keyRequestsAfterLoss += o.keyRequestsAfterLoss
        keyRequestsDecoder += o.keyRequestsDecoder
    }
}
