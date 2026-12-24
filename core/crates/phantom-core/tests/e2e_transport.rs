//! Prove end-to-end con il mittente QUIC modellato ([`phantom_netsim::transport::ModelSender`]): coda dei datagrammi,
//! finestra e ritmo d'invio alla BBR, scarto alla sorgente dell'host ([`Host::plan_frame`]) come nell'app.
//!
//! Il banco di `e2e_netsim` spedisce ogni pacchetto appena prodotto, quindi non vede la coda di invio dell'host né la
//! stima della banda del trasporto: non riproduceva la trappola del 5G dei test del 25/11 (bitrate fermo al minimo,
//! svuotamenti continui, qualità crollata dopo ogni ritorno dal background). Questo sì.
//!
//! Tutto a tempo virtuale; le prove con `#[ignore]` stampano i numeri per confrontare le versioni
//! (`cargo test --release -p phantom-core --test e2e_transport -- --ignored --nocapture`).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use phantom_core::pacing::LinkKind;
use phantom_core::phantom_netsim::transport::{ModelSender, SenderConfig};
use phantom_core::phantom_netsim::{DeliveryOpportunities, Dir, LinkConfig, NetSim, Rng};
use phantom_core::phantom_proto::AudioCodec;
use phantom_core::probe::DeliveryTrace;
use phantom_core::{Client, Host, SessionConfig};

/// Uno scenario: collegamento, eventi, tipo di collegamento per l'host e parametri della sessione.
#[derive(Clone)]
struct Scenario {
    name: &'static str,
    link: LinkConfig,
    back: LinkConfig,
    events: LinkEvents,
    /// Eventi sul ritorno (iPhone → host: ping, statistiche e conferme del trasporto).
    back_events: LinkEvents,
    kind: LinkKind,
    fps: u64,
    seconds: u64,
    /// Bitrate di partenza, minimo e massimo (bit/s), come li imposta l'app.
    start_bps: u64,
    min_bps: u64,
    max_bps: u64,
    /// Finestre di background dell'iPhone: (inizio, fine) in µs.
    pauses: Vec<(u64, u64)>,
    /// Minimo temporaneo del trasporto al ritorno dal background.
    use_floor: bool,
    /// In P2P, minimo permanente del trasporto legato al bitrate obiettivo (dalla 1.6.1, come `send_frame_via`).
    p2p_floor: bool,
    /// Contenuto come lo schermo di un telefono: a tratti fermo (l'encoder con input da Surface non produce frame),
    /// a tratti con piccoli cambiamenti, a tratti in movimento. `false`: l'encoder riempie sempre il bitrate obiettivo.
    phone_content: bool,
    /// Encoder trattenuto alla sorgente con la coda piena (`Host::encode_allowed`, pipeline GPU dalla 1.7.0); `false`:
    /// come fino alla 1.6.3, i frame si codificano sempre e lo scarto li butta dopo.
    gated: bool,
}

/// Stato del contenuto dello schermo (vedi `Scenario::phone_content`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    /// Niente cambia: nessun frame.
    Still,
    /// Piccoli cambiamenti (cursore, orologio, animazioni piccole): frame piccoli, pochi al secondo.
    Light,
    /// Scorrimento, video, gioco: l'encoder usa tutto il bitrate.
    Moving,
}

/// Numeri di una prova.
#[derive(Debug, Default)]
struct Outcome {
    frames_encoded: u64,
    frames_delivered: u64,
    /// Bitrate obiettivo medio fuori dai primi 5 s e fuori dalle pause (bit/s).
    avg_target_bps: f64,
    /// Frazione del tempo (stessa finestra) con obiettivo ≥ 5,5 Mbit/s (soglia per salire a 720p 60 fps).
    share_above_720p: f64,
    drains: u64,
    skipped: u64,
    keyframes: u64,
    latency_p50_ms: f64,
    latency_p95_ms: f64,
    /// Somma dei buchi tra due frame mostrati oltre 200 ms (fuori dalle pause), in secondi.
    frozen_s: f64,
    /// Dopo ogni ritorno dal background: secondi prima del primo frame mostrato (media).
    resume_recovery_s: f64,
    /// Datagrammi video ritrasmessi su richiesta, rispetto ai primari.
    retransmit_ratio: f64,
    /// Frame dati per persi dal client (scaduti, scartati in attesa di un keyframe esclusi).
    lost_frames: u64,
    /// Richieste di keyframe del client (ripetizioni comprese).
    key_requests: u64,
    /// Frame saltati alla sorgente o non codificati, sul totale dei frame che lo schermo ha offerto.
    skipped_share: f64,
}

fn pct(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * q).round() as usize]
}

fn in_pause(pauses: &[(u64, u64)], t: u64) -> bool {
    pauses.iter().any(|&(a, b)| t >= a && t < b + 2_000_000)
}

fn run(sc: &Scenario, seed: u64) -> Outcome {
    let mut sim = NetSim::new(seed, sc.link.clone(), sc.back.clone());
    let mut rng = Rng::new(seed ^ 0x5EED);
    let cfg = SessionConfig {
        start_bitrate_bps: sc.start_bps,
        min_bitrate_bps: sc.min_bps,
        max_bitrate_bps: sc.max_bps,
        audio_enabled: true,
        ..SessionConfig::default()
    };
    let mut host = Host::new(cfg.clone());
    let mut client = Client::new(cfg);
    let sender_cfg = if sc.kind == LinkKind::Lan { SenderConfig::lan() } else { SenderConfig::p2p() };
    let mut sender = ModelSender::new(sender_cfg);
    let mut acks: BinaryHeap<Reverse<(u64, u64)>> = BinaryHeap::new();

    let frame_us = 1_000_000 / sc.fps;
    let end = sc.seconds * 1_000_000;
    let mut next_frame = 300_000;
    let mut next_audio = 0u64;
    let mut frame_id = 0u32;
    let mut encoded = 0u64;
    let mut capture: HashMap<u32, u64> = HashMap::new();
    let mut latencies = Vec::new();
    let mut seen = 0usize;
    let mut last_shown: Option<u64> = None;
    let mut frozen_us = 0u64;
    let mut shown_at: Vec<u64> = Vec::new();
    let mut targets: Vec<(u64, u64)> = Vec::new();
    let mut paused_now = false;
    let mut last_pause_sent = 0u64;
    let mut next_event = 0usize;
    let mut events = sc.events.clone();
    let mut floor_for: Option<u64> = None;
    events.sort_by_key(|e| e.0);
    let mut back_events = sc.back_events.clone();
    back_events.sort_by_key(|e| e.0);
    let mut next_back = 0usize;
    let mut cur_back = sc.back.clone();
    let mut ack_rng = Rng::new(seed ^ 0xACC);
    let mut content_rng = Rng::new(seed ^ 0xC0_7E);
    let mut content = Content::Moving;
    let mut content_until = 0u64;
    let mut last_light = 0u64;
    let mut last_ack_at = 0u64;
    // un cambiamento dello schermo non codificato perché l'encoder era trattenuto: al via libera si codifica l'immagine
    // più recente (la pipeline GPU dell'app ridisegna l'ultima)
    let mut pending_refresh = false;

    let mut t = 0u64;
    while t < end {
        while next_event < events.len() && events[next_event].0 <= t {
            sim.set_config(Dir::AtoB, events[next_event].1.clone());
            next_event += 1;
        }
        while next_back < back_events.len() && back_events[next_back].0 <= t {
            cur_back = back_events[next_back].1.clone();
            sim.set_config(Dir::BtoA, cur_back.clone());
            next_back += 1;
        }
        sim.advance_to(t);

        // iPhone: background e ritorno
        let should_pause = sc.pauses.iter().any(|&(a, b)| t >= a && t < b);
        if should_pause && (!paused_now || t - last_pause_sent >= 1_000_000) {
            if let Some(d) = client.video_pause(true) {
                sim.send(Dir::BtoA, d);
            }
            paused_now = true;
            last_pause_sent = t;
        } else if !should_pause && paused_now {
            for _ in 0..2 {
                if let Some(d) = client.video_pause(false) {
                    sim.send(Dir::BtoA, d);
                }
            }
            if let Some(d) = client.request_keyframe(t) {
                sim.send(Dir::BtoA, d);
            }
            paused_now = false;
        }

        // host: audio (sempre, anche in background) e video
        if t >= next_audio {
            if let Some(d) = host.send_audio(AudioCodec::AacLc, 48_000, 2, false, t, &[0u8; 300]) {
                sender.enqueue(d);
            }
            next_audio += 21_333;
        }
        // minimo del trasporto, come `send_frame_via` nell'app: in P2P permanente, in LAN solo al ritorno dal background
        // dalla 1.7.0 anche in LAN (con l'encoder trattenuto: dopo uno schermo fermo il trasporto aveva dimenticato la
        // banda e la coda trattenuta abbassava il bitrate)
        if sc.p2p_floor && (sc.kind != LinkKind::Lan || sc.gated) {
            if !host.video_paused(t) {
                // dalla 1.7.0 il ritmo lo decide il controllo del bitrate (`transport_rate_bps`), come in `send_frame_via`
                sender.set_floor(host.rate().transport_rate_bps(), t + 2_000_000);
            }
        } else if let Some(start) = host.resume_ramp(t) {
            if sc.use_floor && floor_for != Some(start) {
                floor_for = Some(start);
                sender.set_floor(host.target_bitrate_bps() * 5 / 4, start + phantom_core::RAMP_GRACE_US);
            }
        }
        if sc.phone_content && t >= content_until {
            // tratti da ~1–6 s: fermo 40%, leggero 25%, in movimento 35%
            let r = content_rng.next_f64();
            content = if r < 0.40 {
                Content::Still
            } else if r < 0.65 {
                Content::Light
            } else {
                Content::Moving
            };
            content_until = t + 1_000_000 + content_rng.up_to(5_000_000);
        }
        while t >= next_frame {
            let bps = host.target_bitrate_bps();
            // schermo fermo: l'encoder non produce nulla (salvo un keyframe chiesto); leggero: ~5 frame piccoli al secondo
            let changed = match content {
                Content::Moving => true,
                Content::Light => next_frame.saturating_sub(last_light) >= 200_000,
                Content::Still => false,
            };
            let produce = changed || pending_refresh || host.wants_keyframe(t);
            if !produce {
                next_frame += frame_us;
                continue;
            }
            if sc.gated && !host.encode_allowed(t, sender.queued_bytes(), sender.capacity(), sc.kind, true) {
                pending_refresh = true;
                next_frame += frame_us;
                continue;
            }
            pending_refresh = false;
            if content == Content::Light {
                last_light = next_frame;
            }
            if !in_pause(&sc.pauses, next_frame) && next_frame >= 5_000_000 {
                targets.push((next_frame, bps));
            }
            let key = host.wants_keyframe(t);
            let avg = (bps / sc.fps / 8) as f64;
            let size = if key {
                (avg * 6.0).max(6_000.0)
            } else if content == Content::Light {
                (avg * 0.1).max(400.0)
            } else {
                avg * (0.6 + rng.next_f64() * 0.8)
            };
            let plan = host.plan_frame(t, key, sender.queued_bytes(), sender.capacity(), sc.kind);
            if !plan.paused {
                encoded += 1;
            }
            if !plan.paused && !plan.skip {
                let data = vec![0x5Au8; (size as usize).max(200)];
                capture.insert(frame_id, t);
                let mut bytes = 0usize;
                let mut overflows = 0u32;
                for d in host.send_frame(frame_id, key, t, &data) {
                    bytes += d.len();
                    if sender.enqueue(d) {
                        overflows += 1;
                    }
                }
                frame_id += 1;
                host.frame_sent(t, key, bytes, overflows, sc.kind);
            }
            next_frame += frame_us;
        }

        // trasporto: quello che la finestra e il ritmo lasciano partire
        for (id, d) in sender.poll(t) {
            let mut wire = id.to_be_bytes().to_vec();
            wire.extend_from_slice(&d);
            sim.send(Dir::AtoB, wire);
        }
        while let Some(&Reverse((at, id))) = acks.peek() {
            if at > t {
                break;
            }
            acks.pop();
            sender.on_ack(id, at);
        }

        // client
        for d in client.tick(t) {
            sim.send(Dir::BtoA, d);
        }
        while let Some((arr, wire)) = sim.recv(Dir::AtoB) {
            let id = u64::from_be_bytes(wire[..8].try_into().expect("id"));
            // le conferme fanno la strada del ritorno: con eventi sul ritorno ne subiscono ritardi e jitter (in ordine)
            let ack_at = if back_events.is_empty() {
                arr + sc.back.base_delay_us
            } else {
                (arr + cur_back.base_delay_us + ack_rng.up_to(cur_back.jitter_us)).max(last_ack_at)
            };
            last_ack_at = ack_at;
            acks.push(Reverse((ack_at, id)));
            for r in client.on_datagram(arr, &wire[8..]) {
                sim.send(Dir::BtoA, r);
            }
        }
        while let Some((arr, d)) = sim.recv(Dir::BtoA) {
            for r in host.on_datagram(arr, &d) {
                sender.enqueue(r);
            }
        }
        while seen < client.delivered.len() {
            let f = &client.delivered[seen];
            seen += 1;
            if let Some(&cap) = capture.get(&f.frame.frame_id) {
                latencies.push((t - cap) as f64 / 1000.0);
            }
            if let Some(prev) = last_shown {
                let gap = t - prev;
                if gap > 200_000 && !in_pause(&sc.pauses, prev) && prev >= 2_000_000 {
                    frozen_us += gap - frame_us;
                }
            }
            last_shown = Some(t);
            shown_at.push(t);
        }
        if std::env::var_os("PHANTOM_TIMELINE").is_some() && t.is_multiple_of(1_000_000) && t > 0 {
            let cuts = host.rate_cuts();
            let pace = host.rate().last_pace();
            println!(
                "  t={:>3}s tagli c{}/p{}/s{} consegnato {:>4}% · obiettivo {:>5.1} Mbit/s · coda vista {:>4} ms · stima trasporto {:>5.1} · finestra {:>6} B · coda {:>6} B · svuotamenti {} · saltati {} · consegnati {} · datagrammi {} ritrasmessi {} parità 1:{} · persi rete {}",
                t / 1_000_000,
                cuts.congestion,
                cuts.heavy_loss,
                cuts.drain,
                pace.map_or(-1, |p| (p.ratio() * 100.0) as i64),
                host.target_bitrate_bps() as f64 / 1e6,
                client.queue_delay_us(t).map_or(-1, |q| (q / 1000) as i64),
                sender.bw_estimate_bps().unwrap_or(0) as f64 / 1e6,
                sender.window(t),
                sender.queued_bytes(),
                host.queue_drains(),
                host.frames_skipped(),
                client.delivered.len(),
                host.stats().datagrams,
                host.stats().retransmitted,
                host.fec_group(),
                sim.stats(Dir::AtoB).lost + sim.stats(Dir::AtoB).queue_drops
            );
        }
        t += 250;
    }

    // ritorno dal background: quanto passa prima del primo frame mostrato
    let mut recoveries = Vec::new();
    for &(_, b) in &sc.pauses {
        if b >= end {
            continue;
        }
        let first = shown_at.iter().find(|&&ts| ts >= b);
        recoveries.push(first.map_or((end - b) as f64 / 1e6, |ts| (ts - b) as f64 / 1e6));
    }

    let n = targets.len().max(1) as f64;
    Outcome {
        frames_encoded: encoded,
        frames_delivered: client.delivered.len() as u64,
        avg_target_bps: targets.iter().map(|(_, v)| *v as f64).sum::<f64>() / n,
        share_above_720p: targets.iter().filter(|(_, v)| *v >= 5_500_000).count() as f64 / n,
        drains: host.queue_drains(),
        skipped: host.frames_skipped(),
        keyframes: host.stats().keyframes_sent,
        latency_p50_ms: pct(&mut latencies.clone(), 0.5),
        latency_p95_ms: pct(&mut latencies, 0.95),
        frozen_s: frozen_us as f64 / 1e6,
        resume_recovery_s: if recoveries.is_empty() {
            0.0
        } else {
            recoveries.iter().sum::<f64>() / recoveries.len() as f64
        },
        retransmit_ratio: host.stats().retransmitted as f64 / host.stats().datagrams.max(1) as f64,
        lost_frames: {
            let v = client.video_stats();
            v.dropped_timeout + v.dropped_stale + v.dropped_overflow
        },
        key_requests: client.video_stats().keyframe_requests,
        skipped_share: (host.frames_skipped() + host.encoder_holds().1) as f64
            / (encoded + host.encoder_holds().1).max(1) as f64,
    }
}

/// Media di più seed.
fn average(sc: &Scenario, seeds: std::ops::Range<u64>) -> Outcome {
    let runs: Vec<Outcome> = seeds.map(|s| run(sc, s)).collect();
    let k = runs.len() as f64;
    let avg = |f: &dyn Fn(&Outcome) -> f64| runs.iter().map(f).sum::<f64>() / k;
    Outcome {
        frames_encoded: avg(&|o| o.frames_encoded as f64) as u64,
        frames_delivered: avg(&|o| o.frames_delivered as f64) as u64,
        avg_target_bps: avg(&|o| o.avg_target_bps),
        share_above_720p: avg(&|o| o.share_above_720p),
        drains: avg(&|o| o.drains as f64).round() as u64,
        skipped: avg(&|o| o.skipped as f64).round() as u64,
        keyframes: avg(&|o| o.keyframes as f64).round() as u64,
        latency_p50_ms: avg(&|o| o.latency_p50_ms),
        latency_p95_ms: avg(&|o| o.latency_p95_ms),
        frozen_s: avg(&|o| o.frozen_s),
        resume_recovery_s: avg(&|o| o.resume_recovery_s),
        retransmit_ratio: avg(&|o| o.retransmit_ratio),
        lost_frames: avg(&|o| o.lost_frames as f64).round() as u64,
        key_requests: avg(&|o| o.key_requests as f64).round() as u64,
        skipped_share: avg(&|o| o.skipped_share),
    }
}

fn report(name: &str, o: &Outcome) {
    println!(
        "{name}: obiettivo medio {:.1} Mbit/s · sopra 5,5 Mbit/s {:.0}% · consegnati {}/{} · svuotamenti {} · saltati {} · keyframe {} · latenza p50 {:.0} p95 {:.0} ms · fermo {:.1} s · primo frame dopo il ritorno {:.2} s · ritrasmessi {:.0}% · persi {} · richieste di keyframe {} · saltati {:.1}%",
        o.avg_target_bps / 1e6,
        o.share_above_720p * 100.0,
        o.frames_delivered,
        o.frames_encoded,
        o.drains,
        o.skipped,
        o.keyframes,
        o.latency_p50_ms,
        o.latency_p95_ms,
        o.frozen_s,
        o.resume_recovery_s,
        o.retransmit_ratio * 100.0,
        o.lost_frames,
        o.key_requests,
        o.skipped_share * 100.0,
    );
}

/// Blocchi della radio: per `stall_us` i pacchetti restano fermi e arrivano tutti alla fine (ritardo extra che cala a
/// gradini da 50 ms; il collegamento è FIFO, quindi nessuno sorpassa), uno ogni `every_us` a partire da `from_us`.
fn stalls(link: &LinkConfig, from_us: u64, every_us: u64, stall_us: u64, until_us: u64) -> Vec<(u64, LinkConfig)> {
    let mut ev = Vec::new();
    let mut t = from_us;
    while t + stall_us < until_us {
        let steps = stall_us / 50_000;
        for s in 0..steps {
            let extra = stall_us - s * 50_000;
            ev.push((t + s * 50_000, LinkConfig { base_delay_us: link.base_delay_us + extra, ..link.clone() }));
        }
        ev.push((t + stall_us, link.clone()));
        t += every_us;
    }
    ev
}

/// 5G come nei test del 25/11: RTT ~65 ms con jitter, banda ampia, poche perdite, blocchi della radio da 400 ms ogni
/// 6 s, 30 fps.
fn cellular(seconds: u64) -> Scenario {
    let link = LinkConfig {
        base_delay_us: 30_000,
        jitter_us: 12_000,
        loss: 0.003,
        bandwidth_bps: Some(25_000_000),
        queue_bytes: 1024 * 1024,
        ..LinkConfig::ideal()
    };
    let back = LinkConfig { base_delay_us: 30_000, jitter_us: 6_000, ..LinkConfig::ideal() };
    Scenario {
        name: "5G",
        events: stalls(&link, 6_000_000, 6_000_000, 400_000, seconds * 1_000_000),
        link,
        back,
        back_events: Vec::new(),
        kind: LinkKind::P2pDirect,
        fps: 30,
        seconds,
        start_bps: 6_000_000,
        min_bps: 1_000_000,
        max_bps: 20_000_000,
        pauses: Vec::new(),
        use_floor: true,
        p2p_floor: true,
        phone_content: false,
        gated: true,
    }
}

/// 5G con due passaggi in background da 20 s.
fn cellular_with_pauses(seconds: u64) -> Scenario {
    Scenario {
        name: "5G con background",
        pauses: vec![(20_000_000, 40_000_000), (60_000_000, 80_000_000)],
        ..cellular(seconds)
    }
}

/// Relay lento: 2,5 Mbit/s, RTT 80 ms, coda corta.
fn slow_relay(seconds: u64) -> Scenario {
    let link = LinkConfig {
        base_delay_us: 40_000,
        jitter_us: 4_000,
        loss: 0.002,
        bandwidth_bps: Some(2_500_000),
        queue_bytes: 160 * 1024,
        ..LinkConfig::ideal()
    };
    let back = LinkConfig { base_delay_us: 40_000, jitter_us: 2_000, ..LinkConfig::ideal() };
    Scenario {
        name: "relay lento",
        link,
        back,
        events: Vec::new(),
        back_events: Vec::new(),
        kind: LinkKind::Relay,
        fps: 30,
        seconds,
        start_bps: 6_000_000,
        min_bps: 600_000,
        max_bps: 20_000_000,
        pauses: Vec::new(),
        use_floor: true,
        p2p_floor: true,
        phone_content: false,
        gated: true,
    }
}

/// Wi-Fi di casa dietro un powerline: banda buona, blocchi da 300 ms ogni 8 s, 60 fps.
fn home_wifi(seconds: u64) -> Scenario {
    let link = LinkConfig {
        base_delay_us: 3_000,
        jitter_us: 3_000,
        loss: 0.002,
        bandwidth_bps: Some(60_000_000),
        queue_bytes: 512 * 1024,
        ..LinkConfig::ideal()
    };
    let back = LinkConfig { base_delay_us: 3_000, jitter_us: 2_000, ..LinkConfig::ideal() };
    Scenario {
        name: "Wi-Fi con powerline",
        events: stalls(&link, 8_000_000, 8_000_000, 300_000, seconds * 1_000_000),
        link,
        back,
        back_events: Vec::new(),
        kind: LinkKind::Lan,
        fps: 60,
        seconds,
        start_bps: 12_000_000,
        min_bps: 3_000_000,
        max_bps: 15_000_000,
        pauses: Vec::new(),
        use_floor: true,
        p2p_floor: true,
        phone_content: false,
        gated: true,
    }
}

/// LAN con banda stretta (12 Mbit/s): congestione vera, il bitrate deve scendere sotto la capacità.
fn congested_lan(seconds: u64) -> Scenario {
    let link = LinkConfig {
        base_delay_us: 3_000,
        jitter_us: 1_000,
        bandwidth_bps: Some(12_000_000),
        queue_bytes: 256 * 1024,
        ..LinkConfig::ideal()
    };
    let back = LinkConfig { base_delay_us: 3_000, ..LinkConfig::ideal() };
    Scenario {
        name: "LAN stretta",
        link,
        back,
        events: Vec::new(),
        back_events: Vec::new(),
        kind: LinkKind::Lan,
        fps: 60,
        seconds,
        start_bps: 12_000_000,
        min_bps: 3_000_000,
        max_bps: 32_000_000,
        pauses: Vec::new(),
        use_floor: true,
        p2p_floor: true,
        phone_content: false,
        gated: true,
    }
}

/// 5G come nei test del 02/12 (bitrate fermo a 1 Mbit/s per 35 minuti con la 1.6.0): RTT ~70 ms con jitter, perdite
/// casuali dell'1% (il Wi-Fi del powerline a cui è attaccato il Redmi è anche su questo percorso), blocchi della radio
/// da 700 ms ogni 5 s, 30 fps.
fn cellular_lossy(seconds: u64) -> Scenario {
    let link = LinkConfig {
        base_delay_us: 33_000,
        jitter_us: 15_000,
        loss: 0.01,
        bandwidth_bps: Some(25_000_000),
        queue_bytes: 1024 * 1024,
        ..LinkConfig::ideal()
    };
    let back = LinkConfig { base_delay_us: 33_000, jitter_us: 6_000, ..LinkConfig::ideal() };
    Scenario {
        name: "5G con perdite (02/12)",
        events: stalls(&link, 5_000_000, 5_000_000, 700_000, seconds * 1_000_000),
        link,
        back,
        back_events: Vec::new(),
        kind: LinkKind::P2pDirect,
        fps: 30,
        seconds,
        start_bps: 6_000_000,
        min_bps: 1_000_000,
        max_bps: 20_000_000,
        pauses: Vec::new(),
        use_floor: true,
        p2p_floor: true,
        phone_content: false,
        gated: true,
    }
}

/// A casa ma in P2P (test del 02/12 sera: RTT 11–17 ms, 1,7 Mbit/s medi contro 13,4 in LAN): Wi-Fi del powerline con
/// l'1,5% di perdite casuali e blocchi da 300 ms ogni 8 s.
fn home_p2p(seconds: u64) -> Scenario {
    let link = LinkConfig {
        base_delay_us: 7_000,
        jitter_us: 3_000,
        loss: 0.015,
        bandwidth_bps: Some(40_000_000),
        queue_bytes: 512 * 1024,
        ..LinkConfig::ideal()
    };
    let back = LinkConfig { base_delay_us: 7_000, jitter_us: 2_000, ..LinkConfig::ideal() };
    Scenario {
        name: "casa via P2P",
        events: stalls(&link, 8_000_000, 8_000_000, 300_000, seconds * 1_000_000),
        link,
        back,
        back_events: Vec::new(),
        kind: LinkKind::P2pDirect,
        fps: 30,
        seconds,
        start_bps: 6_000_000,
        min_bps: 1_000_000,
        max_bps: 20_000_000,
        pauses: Vec::new(),
        use_floor: true,
        p2p_floor: true,
        phone_content: false,
        gated: true,
    }
}

/// Eventi su un collegamento: (istante in µs, nuova configurazione).
type LinkEvents = Vec<(u64, LinkConfig)>;

/// Episodi della radio cellulare: ritardi in più su andata e ritorno che durano qualche centinaio di ms (lo
/// scheduler e i cicli di risparmio della radio, che a bitrate basso intervengono più spesso) e blocchi più lunghi. Il
/// ritardo in più scende a gradini da 25 ms; il collegamento è FIFO, quindi nessuno sorpassa.
fn radio_episodes(link: &LinkConfig, back: &LinkConfig, seconds: u64, seed: u64) -> (LinkEvents, LinkEvents) {
    let mut rng = Rng::new(seed);
    let (mut fwd, mut rev) = (Vec::new(), Vec::new());
    let end = seconds * 1_000_000;
    let mut t = 1_500_000u64;
    while t < end {
        // un blocco vero ogni ~8 s in media, altrimenti un episodio di ritardo
        let stall = rng.chance(0.15);
        let (extra, dur) = if stall {
            (400_000 + rng.up_to(800_000), 400_000 + rng.up_to(800_000))
        } else {
            (30_000 + rng.up_to(150_000), 150_000 + rng.up_to(450_000))
        };
        // il ritardo può cadere sull'andata, sul ritorno o su entrambi
        let which = rng.up_to(3);
        let steps = (extra / 25_000).max(1);
        for s in 0..=steps {
            let at = t + dur * s / steps;
            let e = extra.saturating_sub(s * 25_000).min(extra);
            let e = if s == steps { 0 } else { e };
            if which != 1 {
                fwd.push((at, LinkConfig { base_delay_us: link.base_delay_us + e, ..link.clone() }));
            }
            if which != 0 {
                rev.push((at, LinkConfig { base_delay_us: back.base_delay_us + e, ..back.clone() }));
            }
        }
        t += dur + 300_000 + rng.up_to(2_400_000);
    }
    (fwd, rev)
}

/// 5G come nei test della 1.6.1 (05–07/12): RTT 45–150 ms che oscilla di continuo anche a 1 Mbit/s (l'HUD dava una
/// «coda» stabile di 12–29 ms), blocchi da mezzo secondo e più, poche perdite; la banda c'è (ogni sessione parte a
/// 10–14,6 Mbit/s per 5–30 s senza perdite), ma il bitrate è rimasto a 1,0 Mbit/s per quasi tutto il tempo.
fn cellular_dec(seconds: u64) -> Scenario {
    let link = LinkConfig {
        base_delay_us: 22_000,
        jitter_us: 12_000,
        loss: 0.002,
        bandwidth_bps: Some(30_000_000),
        queue_bytes: 768 * 1024,
        ..LinkConfig::ideal()
    };
    // l'uplink del 5G (richiesta e assegnazione dello slot) aggiunge 0–50 ms a ogni pacchetto dell'iPhone
    let back = LinkConfig { base_delay_us: 22_000, jitter_us: 50_000, ..LinkConfig::ideal() };
    let (events, back_events) = radio_episodes(&link, &back, seconds, 0x5_6D);
    Scenario {
        name: "5G reale (05–07/12)",
        link,
        back,
        events,
        back_events,
        kind: LinkKind::P2pDirect,
        fps: 30,
        seconds,
        start_bps: 6_000_000,
        min_bps: 1_000_000,
        max_bps: 20_000_000,
        pauses: Vec::new(),
        use_floor: true,
        p2p_floor: true,
        phone_content: true,
        gated: true,
    }
}

/// 5G in auto (test della 1.7.1, 11–23/12): il ritardo sale da solo di 120–300 ms per qualche secondo (cambi di cella,
/// attese dello scheduler) su andata, ritorno o entrambi, mentre la banda resta e la consegna è al passo. Il controllo
/// lo scambiava per una coda nostra: metà dei tagli dei log aveva «consegnato ≥ 97%», fino a sotto 3 Mbit/s.
fn cellular_drive(seconds: u64) -> Scenario {
    let base = cellular_dec(seconds);
    let link = LinkConfig { bandwidth_bps: Some(20_000_000), loss: 0.003, ..base.link.clone() };
    let back = LinkConfig { jitter_us: 20_000, ..base.back.clone() };
    let mut rng = Rng::new(0xCA_12);
    let (mut events, mut back_events) = (Vec::new(), Vec::new());
    let mut t = 3_000_000u64;
    while t < seconds * 1_000_000 {
        let extra = 120_000 + rng.up_to(180_000);
        let dur = 2_000_000 + rng.up_to(5_000_000);
        let which = rng.up_to(3);
        for (at, e) in [(t, extra), (t + dur, 0)] {
            if which != 1 {
                events.push((at, LinkConfig { base_delay_us: link.base_delay_us + e, ..link.clone() }));
            }
            if which != 0 {
                back_events.push((at, LinkConfig { base_delay_us: back.base_delay_us + e, ..back.clone() }));
            }
        }
        t += dur + 2_000_000 + rng.up_to(5_000_000);
    }
    Scenario {
        name: "5G in auto, ritardo che sale da solo",
        link,
        back,
        events,
        back_events,
        phone_content: false,
        ..base
    }
}

/// Collegamento misurato da una prova di rete (dalla 1.6.3): l'andata segue la traccia intervallo per intervallo
/// (blocchi compresi), il ritorno ha metà del RTT minimo misurato e il jitter tipico dell'uplink del 5G. Il contenuto è
/// quello di un telefono (schermo a tratti fermo).
fn from_trace(trace: &DeliveryTrace, seconds: u64) -> Scenario {
    let half_rtt = u64::from(trace.min_rtt_ms().unwrap_or(50)) * 1000 / 2;
    // Prova che chiedeva più della banda (13 e 14/12 in movimento: ritardo in più di oltre un secondo): le perdite sono la
    // coda della rete mobile che trabocca per la prova stessa, non perdite del collegamento. Dove il ritardo è alto non si
    // ripetono come casuali: nel banco la coda, profonda quanto quella misurata, trabocca da sola se la si riempie.
    let mut delays: Vec<u32> = trace.buckets.iter().filter_map(|b| b.extra_delay_ms).collect();
    delays.sort_unstable();
    let deep_ms = delays.get(delays.len() / 2).copied().unwrap_or(0);
    let saturated = deep_ms >= SATURATED_MS;
    let mut loss_ppm = trace.loss_ppm();
    if saturated {
        let mut last = 0;
        for (l, b) in loss_ppm.iter_mut().zip(&trace.buckets) {
            last = b.extra_delay_ms.unwrap_or(last);
            if last >= SATURATED_MS {
                *l = 0;
            }
        }
    }
    let deep_bytes = (trace.mean_bps() / 8.0 * f64::from(deep_ms) / 1000.0) as usize;
    let link = LinkConfig {
        base_delay_us: half_rtt,
        queue_bytes: if saturated { deep_bytes.max(64 * 1024) } else { 768 * 1024 },
        opportunities: Some(std::sync::Arc::new(DeliveryOpportunities {
            bucket_us: trace.bucket_us,
            packet_bytes: trace.packet_bytes,
            packets: trace.buckets.iter().map(|b| b.arrived).collect(),
            // dalla 1.7.0 anche le perdite misurate (prima la traccia nel banco non perdeva nulla)
            loss_ppm,
        })),
        ..LinkConfig::ideal()
    };
    let back = LinkConfig { base_delay_us: half_rtt, jitter_us: 8_000, ..LinkConfig::ideal() };
    // ritorno: il jitter dell'uplink misurato dai ping della prova (dalla 1.7.0; prima 20 ms uniformi), ripetuto
    // come la traccia
    let extras = trace.uplink_extra_ms();
    let period_ms = trace.duration_us() / 1000;
    let mut back_events = Vec::new();
    if !extras.is_empty() && period_ms > 0 {
        let mut base = 0u64;
        while base < seconds * 1000 {
            for &(t, extra) in &extras {
                let at = base + t;
                if at >= seconds * 1000 {
                    break;
                }
                back_events.push((
                    at * 1000,
                    LinkConfig { base_delay_us: half_rtt + u64::from(extra) * 1000, ..back.clone() },
                ));
            }
            base += period_ms;
        }
    }
    Scenario {
        name: "traccia registrata",
        link,
        back,
        events: Vec::new(),
        back_events,
        kind: LinkKind::P2pDirect,
        fps: 30,
        seconds,
        start_bps: 6_000_000,
        min_bps: 1_000_000,
        max_bps: 20_000_000,
        pauses: Vec::new(),
        use_floor: true,
        p2p_floor: true,
        phone_content: true,
        gated: true,
    }
}

/// Ritardo in più (mediana, ms) oltre il quale la prova di rete ha riempito la coda del collegamento.
const SATURATED_MS: u32 = 300;

/// Scenario dalla prova di rete contenuta nel file indicato da `PHANTOM_TRACE` (una diagnosi dell'iPhone).
fn trace_from_env(seconds: u64) -> Option<Scenario> {
    let path = std::env::var("PHANTOM_TRACE").ok()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let trace = DeliveryTrace::parse(&text)?;
    eprintln!(
        "traccia {path}: {:.0} s, consegna media {:.1} Mbit/s, RTT minimo {:?} ms",
        trace.duration_us() as f64 / 1e6,
        trace.mean_bps() / 1e6,
        trace.min_rtt_ms()
    );
    Some(from_trace(&trace, seconds))
}

/// Tutta la catena della prova di rete: registratore del client → testo della diagnosi → lettura → simulatore. Una
/// traccia sintetica da 12 Mbit/s con un blocco di 1 s ogni 8 s: il video passa, i blocchi si vedono.
#[test]
fn recorded_trace_replays_in_the_bench() {
    let mut rec = phantom_core::probe::ProbeRecorder::default();
    rec.requested(0);
    let mut seq = 0u32;
    let mut t_us = 0u64;
    // 12 Mbit/s con pacchetti da 1200 B: uno ogni 800 µs; nei blocchi l'arretrato arriva alla fine
    while t_us < 30_000_000 {
        let in_stall = t_us % 8_000_000 >= 7_000_000;
        let arrive = if in_stall { t_us - t_us % 8_000_000 + 8_000_000 } else { t_us } + 40_000;
        let packet = phantom_core::probe::ProbePacket {
            probe_id: 1,
            seq,
            t_host_us: t_us,
            rate_kbps: 24_000,
            duration_ms: 90_000,
            bytes: 1200,
        };
        rec.record(arrive, packet);
        if seq.is_multiple_of(125) {
            rec.record_rtt(arrive, 80_000);
        }
        seq += 1;
        t_us += 800;
    }
    let text = rec.report().expect("resoconto");
    let trace = DeliveryTrace::parse(&text).expect("traccia");
    assert!((trace.mean_bps() / 1e6 - 12.0).abs() < 1.0, "consegna {:.1}", trace.mean_bps() / 1e6);
    let o = average(&from_trace(&trace, 40), 1..3);
    report("traccia sintetica (12 Mbit/s, blocco di 1 s ogni 8 s)", &o);
    assert!(
        o.frames_delivered as f64 > o.frames_encoded as f64 * 0.6,
        "consegnati {}/{}",
        o.frames_delivered,
        o.frames_encoded
    );
    assert!(o.avg_target_bps > 3_000_000.0, "bitrate {:.1}", o.avg_target_bps / 1e6);
}

#[test]
#[ignore]
fn transport_report() {
    // con `PHANTOM_TRACE=<diagnosi con la prova di rete>` anche il collegamento misurato
    if let Some(sc) = trace_from_env(120) {
        report(sc.name, &average(&sc, 1..4));
        report("traccia registrata, encoder non trattenuto", &average(&Scenario { gated: false, ..sc }, 1..4));
    }
    // `PHANTOM_ONLY`: per tarare, solo la traccia e i 5G
    if std::env::var_os("PHANTOM_ONLY").is_some() {
        for sc in [cellular_dec(120), cellular_drive(120), cellular(90), cellular_lossy(90)] {
            report(sc.name, &average(&sc, 1..4));
        }
        return;
    }
    for sc in [
        cellular_dec(120),
        cellular_drive(120),
        cellular(90),
        cellular_with_pauses(100),
        cellular_lossy(90),
        home_p2p(60),
        slow_relay(60),
        home_wifi(60),
        congested_lan(40),
    ] {
        report(sc.name, &average(&sc, 1..4));
    }
    for sc in [home_wifi(60), home_p2p(60), slow_relay(60), congested_lan(40)] {
        let name = format!("{}, schermo da telefono", sc.name);
        report(&name, &average(&Scenario { phone_content: true, ..sc }, 1..4));
    }
    for sc in [cellular_lossy(90), home_p2p(60)] {
        let name = format!("{}, senza minimo P2P", sc.name);
        report(&name, &average(&Scenario { p2p_floor: false, ..sc }, 1..4));
    }
    let sc = Scenario { use_floor: false, p2p_floor: false, ..cellular_with_pauses(100) };
    report("5G con background, senza minimo", &average(&sc, 1..4));
}

#[test]
#[ignore]
fn transport_timeline() {
    let sc = match std::env::var("PHANTOM_SCENARIO").as_deref() {
        Ok("relay") => slow_relay(30),
        Ok("5g") => cellular(40),
        Ok("5g-perdite") => cellular_lossy(40),
        Ok("casa-p2p") => home_p2p(40),
        Ok("5g-reale") => cellular_dec(60),
        Ok("5g-auto") => cellular_drive(60),
        Ok("traccia") => trace_from_env(120).expect("PHANTOM_TRACE: file di diagnosi con la prova di rete"),
        Ok("wifi") => home_wifi(40),
        Ok("wifi-vecchio") => Scenario { gated: false, ..home_wifi(40) },
        Ok("lan-stretta") => congested_lan(30),
        _ => cellular_with_pauses(60),
    };
    report(sc.name, &run(&sc, 1));
}

/// Il ritorno dal background su 5G: senza il minimo temporaneo del trasporto il primo frame arriva dopo ~5 s (il «0 fps»
/// dei test del 25/11), con il minimo in meno di un secondo e senza buttare il bitrate.
#[test]
fn resume_on_cellular_shows_video_within_a_second() {
    let with = average(&cellular_with_pauses(100), 1..3);
    let without = average(&Scenario { use_floor: false, p2p_floor: false, ..cellular_with_pauses(100) }, 1..3);
    report("con minimo", &with);
    report("senza minimo", &without);
    assert!(with.resume_recovery_s < 1.0, "primo frame dopo {:.2} s", with.resume_recovery_s);
    assert!(without.resume_recovery_s > 2.0 * with.resume_recovery_s, "il minimo serve davvero");
    // dalla 1.7.0 i frame non si buttano dopo l'encoder ma non si codificano: si contano nella quota dei saltati
    assert!(
        with.skipped_share * 2.0 < without.skipped_share,
        "meno frame saltati: {:.1}% contro {:.1}%",
        with.skipped_share * 100.0,
        without.skipped_share * 100.0
    );
    assert!(with.avg_target_bps >= 8_000_000.0, "bitrate medio {:.1} Mbit/s", with.avg_target_bps / 1e6);
}

/// Relay lento: niente ritrasmissioni di frammenti solo in ritardo (erano il 65% dei pacchetti) e video quasi mai fermo.
/// 5G in auto: il ritardo sale da solo e il collegamento da 20 Mbit/s porta tutto. Con la 1.7.1 il bitrate si fermava a
/// 3,0 Mbit/s (nei log veri 2,5–2,9).
#[test]
fn a_delay_that_rises_by_itself_does_not_strangle_the_rate() {
    let o = average(&cellular_drive(60), 1..3);
    report("5G in auto", &o);
    assert!(o.avg_target_bps > 7_000_000.0, "bitrate {:.1}", o.avg_target_bps / 1e6);
    assert!(o.skipped_share < 0.05, "non codificati {:.1}%", o.skipped_share * 100.0);
}

#[test]
fn slow_relay_does_not_retransmit_what_is_only_late() {
    let o = average(&slow_relay(40), 1..3);
    report("relay lento", &o);
    assert!(o.retransmit_ratio < 0.05, "ritrasmessi {:.0}%", o.retransmit_ratio * 100.0);
    assert!(o.frozen_s < 1.5, "fermo {:.1} s", o.frozen_s);
    assert!(o.drains <= 8, "svuotamenti {}", o.drains);
    assert!((1_200_000.0..2_500_000.0).contains(&o.avg_target_bps), "bitrate {:.1}", o.avg_target_bps / 1e6);
}

/// 5G a regime con blocchi della radio: bitrate alto e ritrasmissioni contenute.
#[test]
fn cellular_keeps_a_good_bitrate_through_radio_stalls() {
    let o = average(&cellular(60), 1..3);
    report("5G", &o);
    assert!(o.avg_target_bps >= 8_000_000.0, "bitrate {:.1}", o.avg_target_bps / 1e6);
    assert!(o.share_above_720p > 0.8, "sopra la soglia di 720p per il {:.0}%", o.share_above_720p * 100.0);
    assert!(o.retransmit_ratio < 0.1, "ritrasmessi {:.0}%", o.retransmit_ratio * 100.0);
}

/// LAN: Wi-Fi buono resta al massimo utile, quella stretta scende sotto la capacità.
#[test]
fn lan_stays_at_the_top_or_settles_below_capacity() {
    let wifi = average(&home_wifi(40), 1..3);
    report("Wi-Fi", &wifi);
    assert!(wifi.avg_target_bps >= 14_000_000.0, "bitrate {:.1}", wifi.avg_target_bps / 1e6);
    assert!(wifi.latency_p50_ms < 20.0);
    let narrow = average(&congested_lan(30), 1..3);
    report("LAN stretta", &narrow);
    assert!((6_000_000.0..11_000_000.0).contains(&narrow.avg_target_bps), "bitrate {:.1}", narrow.avg_target_bps / 1e6);
}

/// P2P con le perdite casuali del Wi-Fi (test del 02/12): senza il minimo permanente il controllo del trasporto
/// strozza la finestra e il bitrate resta al minimo come nei log (1,0–1,7 Mbit/s); con il minimo sale.
#[test]
fn lossy_p2p_is_not_strangled_by_the_transport() {
    for sc in [home_p2p(40), cellular_lossy(60)] {
        let with = average(&sc, 1..3);
        let without = average(&Scenario { p2p_floor: false, ..sc.clone() }, 1..3);
        report(&format!("{} con minimo", sc.name), &with);
        report(&format!("{} senza minimo", sc.name), &without);
        // senza il minimo il banco riproduceva i log del 02/12 (1,1 e 1,4 Mbit/s); dalla 1.6.2 il controllo del bitrate
        // regge un po' meglio anche senza, ma il minimo resta decisivo
        assert!(
            without.avg_target_bps < with.avg_target_bps * 0.6,
            "senza minimo {:.1}, con {:.1}",
            without.avg_target_bps / 1e6,
            with.avg_target_bps / 1e6
        );
        assert!(with.avg_target_bps >= 8_000_000.0, "bitrate {:.1}", with.avg_target_bps / 1e6);
        assert!(with.frames_delivered > without.frames_delivered);
        // senza minimo a volte non arriva quasi nulla e la latenza non è nemmeno calcolabile (NaN)
        assert!(without.latency_p50_ms.is_nan() || with.latency_p50_ms < without.latency_p50_ms);
    }
}

/// 5G dei test della 1.6.1 (jitter della radio sull'uplink, contenuto da telefono con lo schermo spesso fermo): con la
/// 1.6.1 il bitrate scendeva al minimo come nei log (1,6 Mbit/s medi sul banco, 1,0 nella realtà); dalla 1.6.2 la coda
/// alta abbassa il bitrate solo se il collegamento non consegna quanto si spedisce.
#[test]
fn jittery_cellular_with_a_phone_screen_is_not_stuck_at_the_minimum() {
    let o = average(&cellular_dec(90), 1..3);
    report("5G reale", &o);
    assert!(o.avg_target_bps >= 8_000_000.0, "bitrate {:.1}", o.avg_target_bps / 1e6);
    assert!(o.share_above_720p > 0.6, "sopra la soglia di 720p per il {:.0}%", o.share_above_720p * 100.0);
    assert!(o.keyframes <= 12, "keyframe {}", o.keyframes);
    // LAN e relay con lo stesso contenuto: niente code lunghe in cambio
    let wifi = average(&Scenario { phone_content: true, ..home_wifi(40) }, 1..3);
    report("Wi-Fi, schermo da telefono", &wifi);
    assert!(wifi.avg_target_bps >= 10_000_000.0, "bitrate {:.1}", wifi.avg_target_bps / 1e6);
    assert!(wifi.latency_p50_ms < 20.0);
    let relay = average(&slow_relay(40), 1..3);
    assert!(relay.latency_p50_ms < 260.0, "latenza relay {:.0} ms", relay.latency_p50_ms);
}
