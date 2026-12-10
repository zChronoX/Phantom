import Foundation

// Test del riepilogo della sessione (dalla 1.7.1). Senza XCTest: si compila con swiftc (vedi run-tests.sh).

var failures = 0
func check(_ cond: Bool, _ msg: String) {
    print((cond ? "ok   " : "FAIL ") + msg)
    if !cond { failures += 1 }
}

let t0 = Date(timeIntervalSince1970: 1_800_000_000)

func sample(
    _ i: Int,
    link: String = "P2P diretto",
    active: Bool = true,
    connection: Int = 1,
    frames: Int = 30,
    latency: Double = 80,
    host: SessionHostSample?,
    ok: UInt64,
    lost: UInt64 = 0,
    keyLoss: UInt64 = 0
) -> SessionSampleInput {
    SessionSampleInput(
        at: t0.addingTimeInterval(Double(i) * 0.5),
        seconds: 0.5,
        link: link,
        videoActive: active,
        connectionId: connection,
        framesReceived: frames,
        receivedMbps: 12,
        latenciesMs: [Double](repeating: latency, count: frames),
        host: host,
        framesOk: ok,
        framesLost: lost,
        keyRequestsAfterLoss: keyLoss,
        keyRequestsDecoder: 0
    )
}

check(SessionSummary.delta(UInt32(10), UInt32(4)) == 6, "differenza normale")
check(SessionSummary.delta(UInt32(3), UInt32(40)) == 3, "contatore ripartito: conta il valore nuovo")

// due minuti di P2P a 60 fps: 1 keyframe di avvio, 1 periodico, 2 chiesti dall'iPhone, 120 immagini trattenute
var s = SessionSummary()
var host = SessionHostSample(targetKbps: 14_800, encodeLatencyUs: 55_000)
for i in 0..<240 {
    if i == 0 { host.keyframes += 1; host.keyframesRestart += 1 }
    if i == 100 { host.keyframes += 1; host.keyframesPeriodic += 1 }
    if i == 150 || i == 200 { host.keyframes += 1; host.keyframesClient += 1 }
    host.framesHeld += 1
    host.framesSkipped += 1
    s.add(sample(i, host: host, ok: UInt64((i + 1) * 30)))
}
let p2p = s.links["P2P diretto"]
check(p2p != nil, "c'è il collegamento P2P")
if let b = p2p {
    check(abs(b.seconds - 120) < 0.01, "due minuti di video (\(b.seconds) s)")
    check(b.keyframes == 4 && b.networkKeyframes == 2, "keyframe per causa (\(b.keyframes), rete \(b.networkKeyframes))")
    check(b.framesHeld == 240 && b.framesSkipped == 0, "trattenute separate dai frame buttati (\(b.framesHeld), \(b.framesSkipped))")
    check(b.latencyPercentile(0.95) == 80, "latenza p95 dall'istogramma")
    check(SessionBucket.median(b.targetsMbps) == 14.8, "obiettivo mediano")
    let criteria = SessionSummary.criteria(b)
    check(criteria.contains("1.0 no"), "un keyframe di rete al minuto non passa il criterio (\(criteria))")
    check(criteria.contains("14.8 sì") && criteria.contains("80 sì"), "bitrate e latenza passano (\(criteria))")
}

// background e prova di rete non contano, ma i contatori si aggiornano lo stesso
var bg = SessionSummary()
var h2 = SessionHostSample(targetKbps: 10_000)
bg.add(sample(0, host: h2, ok: 30))
h2.keyframes = 5
h2.keyframesRestart = 5
bg.add(sample(1, active: false, host: h2, ok: 30))
bg.add(sample(2, host: h2, ok: 60))
check(bg.links["P2P diretto"]?.keyRestart == 0, "i keyframe del background non contano")
check(abs((bg.links["P2P diretto"]?.seconds ?? 0) - 1.0) < 0.01, "il tempo del background non conta")

// riconnessione: i contatori ripartono da zero e non diventano differenze negative
var rc = SessionSummary()
rc.add(sample(0, connection: 1, host: SessionHostSample(keyframes: 50, keyframesClient: 50), ok: 9000))
rc.add(sample(1, link: "LAN", connection: 2, host: SessionHostSample(keyframes: 1, keyframesRestart: 1), ok: 30))
check(rc.links["LAN"]?.keyRestart == 1 && rc.links["LAN"]?.framesOk == 30, "dopo la riconnessione si conta da zero")
check(rc.linkOrder == ["P2P diretto", "LAN"], "ordine dei collegamenti")

let text = s.report()
check(text.contains("[P2P diretto · 2 min 0 s]"), "intestazione del collegamento")
check(text.contains("Minuto per minuto"), "minuto per minuto")
check(SessionSummary().report().hasPrefix("Nessun dato"), "senza dati")
check(SessionSummary.duration(3725) == "1 h 2 min" && SessionSummary.duration(42) == "42 s", "durate")

if failures > 0 {
    print("\(failures) test falliti")
    exit(1)
}
print("tutti i test del riepilogo passati")
