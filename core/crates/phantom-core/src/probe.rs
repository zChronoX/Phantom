//! Prova di rete (dalla 1.6.3).
//!
//! Il banco di prova (`e2e_transport`) ha sbagliato più volte la previsione sul 5G, perché il collegamento lo
//! immaginavamo noi. La prova di rete lo misura: per [`NET_PROBE_DURATION_US`] l'host ferma il video e spedisce
//! pacchetti pieni a [`NET_PROBE_RATE_BPS`], più di quanto Phantom userà mai in P2P, così il collegamento lavora al
//! limite; il client registra quando arriva ogni pacchetto. Il risultato è una **traccia delle opportunità di
//! consegna** (quanti pacchetti passano in ogni intervallo di 10 ms, blocchi compresi), nello stile di Mahimahi: il
//! banco la riproduce pacchetto per pacchetto ([`DeliveryTrace`]).
//!
//! Il ritardo si misura senza sincronia degli orologi: arrivo sull'orologio del client meno partenza sull'orologio
//! dell'host, rispetto al minimo della prova. La deriva tra i due orologi in 90 s (qualche ms) è trascurabile.

use std::fmt::Write as _;

pub use phantom_proto::{NET_PROBE_DURATION_US, NET_PROBE_RATE_BPS};

/// Ampiezza di un intervallo della traccia (µs).
pub const BUCKET_US: u64 = 10_000;
/// Intervalli per riga nella traccia testuale.
const BUCKETS_PER_LINE: usize = 100;
/// Un silenzio fra due arrivi di almeno questo tempo è un blocco (µs).
pub const STALL_US: u64 = 200_000;
/// Prima riga della traccia nel testo della diagnosi.
pub const TRACE_HEADER: &str = "traccia v1";
/// Prima riga dei campioni di RTT nel testo della diagnosi.
pub const RTT_HEADER: &str = "rtt v1";
/// Pacchetti massimi registrati (a 24 Mbit/s e 1200 B sono ~225 000 in 90 s).
const MAX_ARRIVALS: usize = 400_000;

/// Un pacchetto della prova arrivato al client.
#[derive(Clone, Copy, Debug)]
struct Arrival {
    seq: u32,
    /// Arrivo sull'orologio del client (µs).
    at_us: u64,
    /// Arrivo meno partenza (orologi diversi: conta solo rispetto al minimo).
    owd_raw: i64,
    bytes: u16,
}

/// Un pacchetto della prova come lo vede il client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbePacket {
    /// Identificativo della prova.
    pub probe_id: u32,
    /// Numero progressivo nella prova.
    pub seq: u32,
    /// Partenza sull'orologio dell'host (µs).
    pub t_host_us: u64,
    /// Ritmo della prova (kbit/s).
    pub rate_kbps: u32,
    /// Durata della prova (ms).
    pub duration_ms: u32,
    /// Dimensione del datagramma (byte).
    pub bytes: usize,
}

/// Registratore della prova di rete sul client.
#[derive(Debug, Default)]
pub struct ProbeRecorder {
    probe_id: Option<u32>,
    requested_us: Option<u64>,
    rate_kbps: u32,
    duration_ms: u32,
    arrivals: Vec<Arrival>,
    rtts: Vec<(u64, u32)>,
}

/// A che punto è la prova di rete, per l'interfaccia.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeProgress {
    /// La prova è in corso (chiesta e non ancora finita).
    pub running: bool,
    /// Secondi trascorsi dalla richiesta.
    pub elapsed_s: u32,
    /// Durata prevista (s).
    pub duration_s: u32,
    /// Pacchetti arrivati finora.
    pub received: u32,
}

impl ProbeRecorder {
    /// Il client ha chiesto una prova adesso: si dimentica quella precedente.
    pub fn requested(&mut self, now_us: u64) {
        *self = ProbeRecorder {
            requested_us: Some(now_us),
            duration_ms: (NET_PROBE_DURATION_US / 1000) as u32,
            ..ProbeRecorder::default()
        };
    }

    /// Un pacchetto della prova è arrivato.
    pub fn record(&mut self, now_us: u64, packet: ProbePacket) {
        let ProbePacket { probe_id, seq, t_host_us, rate_kbps, duration_ms, bytes } = packet;
        if self.probe_id != Some(probe_id) {
            // prima pacchetto di una prova nuova (anche se la richiesta è partita da un'altra copia dell'app)
            let requested_us = self.requested_us.filter(|_| self.probe_id.is_none()).unwrap_or(now_us);
            *self = ProbeRecorder {
                probe_id: Some(probe_id),
                requested_us: Some(requested_us),
                rate_kbps,
                duration_ms,
                ..ProbeRecorder::default()
            };
        }
        if self.arrivals.len() >= MAX_ARRIVALS {
            return;
        }
        let owd_raw = now_us as i64 - t_host_us as i64;
        self.arrivals.push(Arrival { seq, at_us: now_us, owd_raw, bytes: bytes.min(usize::from(u16::MAX)) as u16 });
    }

    /// Un campione di RTT (dai ping di sempre) durante la prova.
    pub fn record_rtt(&mut self, now_us: u64, rtt_us: u32) {
        if self.is_running(now_us) && self.rtts.len() < 10_000 {
            self.rtts.push((now_us, rtt_us));
        }
    }

    fn is_running(&self, now_us: u64) -> bool {
        // margine di 5 s per i ritardatari e per una partenza in ritardo dell'host
        self.requested_us.is_some_and(|t| now_us < t + u64::from(self.duration_ms) * 1000 + 5_000_000)
    }

    /// A che punto è la prova, se ne è stata chiesta una.
    pub fn progress(&self, now_us: u64) -> Option<ProbeProgress> {
        let t = self.requested_us?;
        Some(ProbeProgress {
            running: self.is_running(now_us),
            elapsed_s: (now_us.saturating_sub(t) / 1_000_000) as u32,
            duration_s: self.duration_ms / 1000,
            received: self.arrivals.len() as u32,
        })
    }

    /// Riassunto e traccia della prova in testo, per la diagnosi; `None` se non è arrivato nessun pacchetto.
    pub fn report(&self) -> Option<String> {
        let first = self.arrivals.first()?;
        let last = self.arrivals.last()?;
        let base_owd = self.arrivals.iter().map(|a| a.owd_raw).min()?;
        let span_us = last.at_us.saturating_sub(first.at_us).max(1);
        let packet_bytes = self.arrivals.iter().map(|a| a.bytes).max().unwrap_or(0);
        let max_seq = self.arrivals.iter().map(|a| a.seq).max().unwrap_or(0);
        let sent = u64::from(max_seq) + 1;
        let received = self.arrivals.len() as u64;
        let total_bytes: u64 = self.arrivals.iter().map(|a| u64::from(a.bytes)).sum();

        // intervalli da 10 ms: arrivati, ritardo minimo in più, persi (i buchi nella numerazione si attribuiscono
        // all'intervallo del pacchetto che li rivela)
        let n_buckets = (span_us / BUCKET_US + 1) as usize;
        let mut counts = vec![0u32; n_buckets];
        let mut min_extra = vec![u32::MAX; n_buckets];
        let mut lost = vec![0u32; n_buckets];
        let mut highest: Option<u32> = None;
        let mut extras: Vec<u32> = Vec::with_capacity(self.arrivals.len());
        let mut longest_stall = 0u64;
        let mut stalls = 0u32;
        let mut prev_at = first.at_us;
        for a in &self.arrivals {
            let b = ((a.at_us - first.at_us) / BUCKET_US) as usize;
            let extra = ((a.owd_raw - base_owd) / 1000).clamp(0, i64::from(u32::MAX)) as u32;
            counts[b] += 1;
            min_extra[b] = min_extra[b].min(extra);
            extras.push(extra);
            match highest {
                Some(h) if a.seq > h => {
                    lost[b] += a.seq - h - 1;
                    highest = Some(a.seq);
                }
                None => {
                    lost[b] += a.seq;
                    highest = Some(a.seq);
                }
                _ => {}
            }
            let gap = a.at_us.saturating_sub(prev_at);
            if gap >= STALL_US {
                stalls += 1;
                longest_stall = longest_stall.max(gap);
            }
            prev_at = a.at_us;
        }
        let lost_total: u64 = lost.iter().map(|&l| u64::from(l)).sum();
        extras.sort_unstable();
        let pct = |p: f64| extras[((extras.len() - 1) as f64 * p) as usize];
        // consegna per secondo (massima e minima sui secondi interi)
        let per_s: Vec<u64> = counts
            .chunks(100)
            .filter(|c| c.len() == 100)
            .map(|c| c.iter().map(|&n| u64::from(n)).sum::<u64>())
            .collect();
        let to_mbps = |pkts: u64| pkts as f64 * f64::from(packet_bytes) * 8.0 / 1e6;
        let mut rtts: Vec<u32> = self.rtts.iter().map(|&(_, r)| r).collect();
        rtts.sort_unstable();

        let mut out = String::new();
        let _ = writeln!(
            out,
            "Prova {} · {:.0} s di arrivi · ritmo chiesto {:.1} Mbit/s · pacchetti da {} B · spediti {} · arrivati {} · persi {} ({:.2}%)",
            self.probe_id.unwrap_or(0),
            span_us as f64 / 1e6,
            f64::from(self.rate_kbps) / 1000.0,
            packet_bytes,
            sent,
            received,
            lost_total,
            lost_total as f64 * 100.0 / sent.max(1) as f64,
        );
        let _ = writeln!(
            out,
            "Consegna media {:.1} Mbit/s · per secondo: massima {:.1}, minima {:.1} · blocchi di almeno {} ms: {} (il più lungo {} ms)",
            total_bytes as f64 * 8.0 / span_us as f64,
            per_s.iter().copied().max().map_or(0.0, to_mbps),
            per_s.iter().copied().min().map_or(0.0, to_mbps),
            STALL_US / 1000,
            stalls,
            longest_stall / 1000,
        );
        let _ = writeln!(
            out,
            "Ritardo in più rispetto al minimo: p50 {} ms, p95 {} ms, massimo {} ms",
            pct(0.5),
            pct(0.95),
            pct(1.0)
        );
        // arrivi finiti molto prima della fine della prova: non è la rete che consegna poco, è qualcosa che si è rotto a
        // metà (nella prova del 09/12 un cambio di percorso di iroh con pacchetti più piccoli, corretto nella 1.7.0)
        let expected_us = u64::from(self.duration_ms) * 1000;
        if span_us + 5_000_000 < expected_us {
            let _ = writeln!(
                out,
                "Arrivi finiti a {:.0} s su {} s: il resto non è arrivato (percorso cambiato o collegamento caduto)",
                span_us as f64 / 1e6,
                expected_us / 1_000_000
            );
        }
        if !rtts.is_empty() {
            let rp = |p: f64| rtts[((rtts.len() - 1) as f64 * p) as usize] / 1000;
            let _ = writeln!(
                out,
                "RTT dei ping durante la prova: minimo {} ms, p50 {} ms, p95 {} ms",
                rtts[0] / 1000,
                rp(0.5),
                rp(0.95)
            );
        }
        let _ = writeln!(
            out,
            "{TRACE_HEADER} · intervalli da {} ms dal primo arrivo · pacchetti da {} B · per intervallo «arrivati:ritardo ms[:persi]», «-» = nessun arrivo",
            BUCKET_US / 1000,
            packet_bytes
        );
        for line in (0..n_buckets).collect::<Vec<_>>().chunks(BUCKETS_PER_LINE) {
            let tokens: Vec<String> = line
                .iter()
                .map(|&b| {
                    if counts[b] == 0 {
                        "-".to_owned()
                    } else if lost[b] > 0 {
                        format!("{}:{}:{}", counts[b], min_extra[b], lost[b])
                    } else {
                        format!("{}:{}", counts[b], min_extra[b])
                    }
                })
                .collect();
            let _ = writeln!(out, "{}", tokens.join(" "));
        }
        if !self.rtts.is_empty() {
            let _ = writeln!(out, "{RTT_HEADER} · «ms dal primo arrivo:RTT ms»");
            let tokens: Vec<String> = self
                .rtts
                .iter()
                .map(|&(t, r)| format!("{}:{}", t.saturating_sub(first.at_us) as i64 / 1000, r / 1000))
                .collect();
            for chunk in tokens.chunks(BUCKETS_PER_LINE) {
                let _ = writeln!(out, "{}", chunk.join(" "));
            }
        }
        Some(out)
    }
}

/// Un intervallo della traccia.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceBucket {
    /// Pacchetti arrivati.
    pub arrived: u32,
    /// Ritardo minimo in più rispetto al minimo della prova (ms), se è arrivato qualcosa.
    pub extra_delay_ms: Option<u32>,
    /// Pacchetti persi rivelati in questo intervallo.
    pub lost: u32,
}

/// Traccia di una prova di rete letta dal testo della diagnosi: opportunità di consegna per intervallo.
#[derive(Clone, Debug, PartialEq)]
pub struct DeliveryTrace {
    /// Ampiezza di un intervallo (µs).
    pub bucket_us: u64,
    /// Dimensione dei pacchetti della prova (byte).
    pub packet_bytes: u32,
    /// Intervalli in ordine.
    pub buckets: Vec<TraceBucket>,
    /// Campioni di RTT: (ms dal primo arrivo, RTT in ms).
    pub rtts: Vec<(i64, u32)>,
}

impl DeliveryTrace {
    /// Legge la traccia dal testo di una diagnosi (o dal solo riassunto della prova). `None` se non c'è.
    pub fn parse(text: &str) -> Option<DeliveryTrace> {
        let mut lines = text.lines().map(str::trim).skip_while(|l| !l.starts_with(TRACE_HEADER));
        let header = lines.next()?;
        let bucket_ms: u64 = number_after(header, "intervalli da ")?;
        let packet_bytes: u32 = number_after(header, "pacchetti da ")?;
        let mut buckets = Vec::new();
        let mut rtts = Vec::new();
        let mut in_rtt = false;
        for line in lines {
            if line.starts_with(RTT_HEADER) {
                in_rtt = true;
                continue;
            }
            if line.is_empty() || line.starts_with("==") {
                break;
            }
            if in_rtt {
                for tok in line.split_whitespace() {
                    let mut p = tok.split(':');
                    let (Some(t), Some(r)) =
                        (p.next().and_then(|v| v.parse().ok()), p.next().and_then(|v| v.parse().ok()))
                    else {
                        return finish(bucket_ms, packet_bytes, buckets, rtts);
                    };
                    rtts.push((t, r));
                }
                continue;
            }
            for tok in line.split_whitespace() {
                if tok == "-" {
                    buckets.push(TraceBucket { arrived: 0, extra_delay_ms: None, lost: 0 });
                    continue;
                }
                let mut p = tok.split(':');
                let arrived = p.next().and_then(|v| v.parse().ok());
                let delay = p.next().and_then(|v| v.parse().ok());
                let lost = p.next().map_or(Some(0), |v| v.parse().ok());
                match (arrived, delay, lost) {
                    (Some(arrived), Some(d), Some(lost)) => {
                        buckets.push(TraceBucket { arrived, extra_delay_ms: Some(d), lost })
                    }
                    // una riga che non è traccia (testo successivo): fine
                    _ => return finish(bucket_ms, packet_bytes, buckets, rtts),
                }
            }
        }
        finish(bucket_ms, packet_bytes, buckets, rtts)
    }

    /// Durata coperta dalla traccia (µs).
    pub fn duration_us(&self) -> u64 {
        self.buckets.len() as u64 * self.bucket_us
    }

    /// Consegna media (bit/s).
    pub fn mean_bps(&self) -> f64 {
        let pkts: u64 = self.buckets.iter().map(|b| u64::from(b.arrived)).sum();
        pkts as f64 * f64::from(self.packet_bytes) * 8.0 * 1e6 / self.duration_us().max(1) as f64
    }

    /// RTT minimo dei ping durante la prova (ms), se registrato.
    pub fn min_rtt_ms(&self) -> Option<u32> {
        self.rtts.iter().map(|&(_, r)| r).min()
    }

    /// Probabilità di perdita per intervallo (parti per milione), per il banco (dalla 1.7.0). La prova attribuisce i
    /// pacchetti persi all'intervallo del primo arrivo dopo il buco: quelli persi durante un blocco si ridistribuiscono
    /// sugli intervalli vuoti che lo precedono (persi lì, cioè mandati mentre il collegamento era fermo).
    pub fn loss_ppm(&self) -> Vec<u32> {
        let n = self.buckets.len();
        let mut lost = vec![0u64; n];
        for (b, bucket) in self.buckets.iter().enumerate() {
            if bucket.lost == 0 {
                continue;
            }
            let empty_before = self.buckets[..b].iter().rev().take_while(|x| x.arrived == 0).count();
            let span = empty_before as u64 + 1;
            let l = u64::from(bucket.lost);
            for (k, slot) in lost[b - empty_before..=b].iter_mut().enumerate() {
                *slot += l / span + u64::from((k as u64) < l % span);
            }
        }
        self.buckets
            .iter()
            .zip(lost)
            .map(|(bucket, l)| {
                let total = l + u64::from(bucket.arrived);
                (l * 1_000_000).checked_div(total).map_or(0, |ppm| ppm as u32)
            })
            .collect()
    }

    /// Ritardo in più del verso di ritorno (iPhone → host) ai campioni di RTT: (ms dal primo arrivo, ms in più), cioè
    /// RTT − RTT minimo − ritardo in più dell'andata in quell'istante, mai sotto zero. Sul 5G l'uplink ha un suo jitter
    /// (nella prova del 09/12: p50 19 ms, p90 33 ms) che rallenta conferme e statistiche: il banco lo riproduce.
    pub fn uplink_extra_ms(&self) -> Vec<(u64, u32)> {
        let Some(min_rtt) = self.min_rtt_ms() else { return Vec::new() };
        let bucket_ms = (self.bucket_us / 1000).max(1);
        let mut fwd = Vec::with_capacity(self.buckets.len());
        let mut last = 0u32;
        for b in &self.buckets {
            if let Some(d) = b.extra_delay_ms {
                last = d;
            }
            fwd.push(last);
        }
        self.rtts
            .iter()
            .filter(|&&(t, _)| t >= 0)
            .map(|&(t, r)| {
                let i = ((t as u64 / bucket_ms) as usize).min(fwd.len().saturating_sub(1));
                let f = fwd.get(i).copied().unwrap_or(0);
                (t as u64, r.saturating_sub(min_rtt).saturating_sub(f))
            })
            .collect()
    }
}

fn finish(
    bucket_ms: u64,
    packet_bytes: u32,
    buckets: Vec<TraceBucket>,
    rtts: Vec<(i64, u32)>,
) -> Option<DeliveryTrace> {
    if buckets.is_empty() || bucket_ms == 0 || packet_bytes == 0 {
        return None;
    }
    Some(DeliveryTrace { bucket_us: bucket_ms * 1000, packet_bytes, buckets, rtts })
}

/// Il numero che segue `prefix` in `s`.
fn number_after<T: std::str::FromStr>(s: &str, prefix: &str) -> Option<T> {
    let rest = &s[s.find(prefix)? + prefix.len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2 s a 2 pacchetti ogni ms, con un blocco di 300 ms (l'arretrato arriva dopo, con ritardo) e due perdite.
    fn recorded() -> ProbeRecorder {
        let mut r = ProbeRecorder::default();
        r.requested(0);
        let mut seq = 0u32;
        for ms in 0..2000u64 {
            for k in 0..2u64 {
                let t_host = 1_000_000 + ms * 1000 + k * 500;
                let delay = if (500..800).contains(&ms) { 800 - ms } else { 0 };
                let arrive = 5_000_000 + t_host - 1_000_000 + 30_000 + delay * 1000;
                if seq == 100 || seq == 2501 {
                    seq += 1;
                    continue;
                }
                r.record(
                    arrive,
                    ProbePacket {
                        probe_id: 7,
                        seq,
                        t_host_us: t_host,
                        rate_kbps: 24_000,
                        duration_ms: 90_000,
                        bytes: 1200,
                    },
                );
                r.record_rtt(arrive, 60_000);
                seq += 1;
            }
        }
        r
    }

    #[test]
    fn report_summarises_and_round_trips_through_the_trace() {
        let r = recorded();
        let text = r.report().expect("riassunto");
        assert!(text.contains("persi 2"), "{text}");
        assert!(text.contains("blocchi di almeno 200 ms: 1"), "{text}");
        let t =
            DeliveryTrace::parse(&format!("== Prova di rete ==\n{text}\n== Altro ==\nnon traccia")).expect("traccia");
        assert_eq!(t.bucket_us, BUCKET_US);
        assert_eq!(t.packet_bytes, 1200);
        let arrived: u32 = t.buckets.iter().map(|b| b.arrived).sum();
        assert_eq!(arrived, 3998);
        assert_eq!(t.buckets.iter().map(|b| b.lost).sum::<u32>(), 2);
        // il blocco: nessun arrivo per 300 ms (30 intervalli di fila vuoti)
        let longest_empty = t.buckets.split(|b| b.arrived > 0).map(<[TraceBucket]>::len).max().unwrap_or(0);
        assert!((29..=31).contains(&longest_empty), "intervalli vuoti di fila: {longest_empty}");
        // consegna media vicina ai 2 pacchetti/ms da 1200 B (19,2 Mbit/s)
        assert!((t.mean_bps() - 19.2e6).abs() < 1.0e6, "{}", t.mean_bps());
        assert_eq!(t.min_rtt_ms(), Some(60));
    }

    #[test]
    fn no_arrivals_no_report_and_no_trace() {
        let mut r = ProbeRecorder::default();
        r.requested(0);
        assert!(r.report().is_none());
        assert!(DeliveryTrace::parse("niente qui").is_none());
        let p = r.progress(10_000_000).expect("chiesta");
        assert!(p.running);
        assert_eq!((p.elapsed_s, p.received), (10, 0));
        assert!(!r.progress(NET_PROBE_DURATION_US + 6_000_000).expect("chiesta").running);
    }
}
