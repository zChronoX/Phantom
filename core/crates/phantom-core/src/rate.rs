//! Controllo del bitrate video (versione 0, prudente).
//!
//! Il client riferisce ogni 200 ms tre cose: quanti frame ha perso per colpa della rete, quanti byte ha ricevuto
//! (da cui l'host ricava la velocità con cui il collegamento consegna davvero) e quanta coda c'è sul collegamento (RTT
//! recente meno RTT di riferimento, misurato con i ping, che viaggiano nella stessa coda del video). Da sole le perdite
//! non bastano: un Wi-Fi disturbato perde pacchetti a raffiche anche quando è scarico, e abbassare il bitrate non lo
//! cura — si perderebbe qualità per nulla. Quindi:
//!
//! - **congestione** = perdite *con* coda alta, oppure coda altissima da sola (latenza che sale). Si scende subito a
//!   poco meno della velocità con cui il collegamento sta consegnando, e si ricorda un tetto lì vicino;
//! - **perdite pesanti** = perdite catastrofiche senza una coda alta a spiegarle (o senza modo di misurarla): si scende
//!   per prudenza di un passo fisso, senza tetto, perché potrebbe essere solo una raffica;
//! - **tutto bene** = coda misurata e bassa: si può salire, anche se c'è qualche perdita;
//! - altrimenti si resta dove si è.
//!
//! **Il passo della consegna (dalla 1.6.2).** L'host sa quanto ha spedito; il client dice quanto ha ricevuto. Sul 5G
//! il RTT oscilla di decine di ms anche con il collegamento scarico (nei test della 1.6.1 l'HUD mostrava una «coda» di
//! 12–29 ms a 1 Mbit/s) e la radio si blocca per qualche centinaio di ms: la coda da sola non basta più a dire
//! «congestione». E l'encoder non riempie il bitrate: a schermo fermo non produce frame, quindi la velocità di consegna
//! non misura la capacità. Prima ogni falso allarme della coda portava il bitrate a quella velocità (con lo schermo
//! fermo, quasi zero) e il controllo restava al minimo per tutta la sessione. Ora, quando il confronto è possibile:
//!
//! - la coda alta è congestione solo se il collegamento **non consegna quanto si spedisce** (confronto su
//!   [`PACE_WINDOW_US`], sfasato di un RTT), e non c'è stato un blocco (un intervallo fra due statistiche senza quasi
//!   nulla consegnato mentre si spediva): a schermo fermo, durante un blocco o con la consegna al passo si resta;
//! - la discesa va a poco meno della velocità di consegna misurata su tutta la finestra, non sugli ultimi 200 ms;
//! - con la consegna al passo, poche perdite e una coda moderata (sotto [`QUEUE_JITTER_US`]) si sale anche se la coda
//!   non è sotto [`QUEUE_LOW_US`]: è il jitter della radio, non una coda nostra.
//!
//! Si parte basso e si sale in fretta («startup») finché non c'è congestione, così il RTT di riferimento viene misurato
//! a collegamento scarico; poi si sale piano e si scende in fretta. Il tetto serve perché sondare di continuo oltre la
//! capacità costerebbe caro: ogni frame perso obbliga a un keyframe e a circa 300 ms di immagine ferma. Si rialza piano
//! ogni qualche secondo, per accorgersi se la capacità è aumentata, e si dimentica dopo un lungo periodo tranquillo.
//!
//! **P2P diretto (dalla 1.7.0).** Sul 5G la coda misurata con i ping oscilla di decine di ms per conto suo, il
//! collegamento si ferma e riparte, i percorsi di iroh cambiano a metà sessione e l'encoder di un telefono riempie il
//! bitrate solo quando lo schermo si muove. Il controllo della 1.6.x, nato per la LAN, in P2P trovava troppe ragioni
//! per scendere e quasi nessuna per salire: nei test del 09/12 la rete consegnava 22 Mbit/s e il bitrate restava a
//! 1–3. In P2P diretto ora ([`judge_p2p`]):
//!
//! - si scende solo se il collegamento **non consegna quanto si spedisce** su una finestra lunga
//!   ([`LONG_PACE_WINDOW_US`]) mentre si spedisce davvero ([`P2P_JUDGE_MIN_LOAD`]), con un segno di coda (ritardo,
//!   trattenute dell'encoder o perdite), oppure se la coda resta enorme per oltre un secondo ([`P2P_OVERLOAD_US`]);
//! - si scende alla **capacità misurata** (consegna divisa per il peso di parità e intestazioni), non a una frazione
//!   della consegna degli ultimi 200 ms, e il tetto che ne resta si rialza ogni pochi secondi;
//! - si sale **senza chiedere che la coda sia bassa** (basta che non ci siano segni contrari), ma mai oltre una volta e
//!   mezza la consegna più alta vista di recente ([`APP_LIMITED_HEADROOM`]): a schermo fermo l'obiettivo non vola
//!   oltre quello che il collegamento ha dimostrato;
//! - dice al trasporto a che ritmo spedire ([`RateController::transport_rate_bps`]): un solo controllo, non due che
//!   si inseguono.
//!
//! LAN e relay restano come prima ([`judge_paced`]).

use std::collections::VecDeque;

use phantom_proto::{Stats, QUEUE_DELAY_UNKNOWN};

/// Perdite (frazione di frame) oltre le quali, con coda alta, si parla di congestione.
pub const LOSS_WITH_QUEUE: f64 = 0.04;
/// Perdite oltre le quali si scende comunque, anche senza una coda alta.
pub const LOSS_ALONE: f64 = 0.30;
/// Coda oltre la quale le perdite contano (µs).
pub const QUEUE_HIGH_US: u32 = 15_000;
/// Coda oltre la quale si scende anche senza perdite (µs): la latenza sta già salendo.
pub const QUEUE_ALONE_US: u32 = 60_000;
/// Coda sotto la quale si può salire (µs).
pub const QUEUE_LOW_US: u32 = 8_000;
/// Fattore applicato al bitrate a ogni riduzione per perdite pesanti, o per congestione se la velocità di consegna non è nota.
pub const DECREASE_FACTOR: f64 = 0.75;
/// Al massimo, in un colpo solo, si scende a questa frazione del bitrate (protegge da misure della velocità sporche).
pub const MAX_CUT_FACTOR: f64 = 0.5;
/// In congestione si scende a questa frazione della velocità con cui il collegamento sta consegnando. Il bitrate
/// dell'encoder è più basso del traffico reale (parità, intestazioni), e serve un margine perché la coda si svuoti.
pub const RX_RATE_FACTOR: f64 = 0.82;
/// Il tetto dopo una congestione è questa frazione della velocità di consegna (o, se non misurabile, del bitrate di allora).
pub const CEILING_RX_FACTOR: f64 = 0.82;
/// Come sopra, rispetto al bitrate quando la velocità di consegna non è nota.
pub const CEILING_FACTOR: f64 = 0.90;
/// Distanza minima tra due riduzioni (µs): la coda ha bisogno di tempo per svuotarsi e per farlo vedere nei ping.
pub const DECREASE_GAP_US: u64 = 300_000;
/// Dopo una riduzione, attesa prima di risalire (µs).
pub const INCREASE_AFTER_US: u64 = 1_000_000;
/// Crescita per finestra durante lo startup.
pub const STARTUP_GROWTH: f64 = 1.25;
/// Crescita per finestra a regime (più un piccolo passo fisso).
pub const STEADY_GROWTH: f64 = 1.04;
/// Passo fisso a regime (bit/s).
pub const STEADY_STEP_BPS: u64 = 50_000;
/// Frame minimi in una finestra perché valga la pena giudicare.
pub const MIN_FRAMES: u32 = 6;
/// Finestra minima per ricavare una velocità di consegna (µs).
pub const MIN_RATE_WINDOW_US: u64 = 100_000;
/// Ogni quanto il tetto si rialza per sondare una capacità maggiore (µs), la prima volta.
pub const CEILING_PROBE_EVERY_US: u64 = 4_000_000;
/// Se una sonda fallisce (nuova congestione con il tetto ancora in vigore) l'intervallo raddoppia, fino a questo massimo (µs).
pub const CEILING_PROBE_MAX_US: u64 = 32_000_000;
/// Di quanto si rialza.
pub const CEILING_PROBE_FACTOR: f64 = 1.10;
/// Taglio del bitrate per uno svuotamento della coda dell'host (stallo del collegamento). Più dolce di quello per
/// congestione: nei test 1.4.0 gli stalli erano soprattutto blocchi brevi della radio, non mancanza di banda, e con
/// 0,75 il bitrate rimbalzava fra 3 e 14 Mbit/s facendo cambiare risoluzione di continuo.
pub const STALL_DECREASE_FACTOR: f64 = 0.85;
/// Tetto dopo uno stallo, rispetto al bitrate di prima.
pub const STALL_CEILING_FACTOR: f64 = 0.95;
/// Il tetto si dimentica dopo questo tempo senza congestioni, ma mai prima di due intervalli di sonda (µs).
pub const CEILING_FORGET_US: u64 = 60_000_000;
/// Finestra del confronto fra spedito e consegnato (µs). Abbastanza lunga da non scambiare per congestione i ritardi
/// di qualche centinaio di ms della radio, abbastanza corta da accorgersi in fretta di una banda che manca.
pub const PACE_WINDOW_US: u64 = 1_500_000;
/// Il confronto vale solo su almeno questo tempo (µs).
pub const PACE_MIN_WINDOW_US: u64 = 800_000;
/// Consegnato sotto questa frazione dello spedito: il collegamento non tiene il passo (con la coda alta, congestione).
pub const BEHIND_RATIO: f64 = 0.85;
/// Come sopra quando oltre alla coda ci sono perdite di frame: le perdite per coda piena tolgono poco al consegnato.
pub const BEHIND_RATIO_WITH_LOSS: f64 = 0.93;
/// Per salire con una coda moderata il consegnato deve essere almeno questa frazione dello spedito.
pub const STEADY_RATIO: f64 = 0.93;
/// Coda sotto la quale, con la consegna al passo e poche perdite, si sale anche oltre [`QUEUE_LOW_US`] (µs): sul 5G il
/// RTT oscilla di decine di ms anche a collegamento scarico.
pub const QUEUE_JITTER_US: u32 = 35_000;
/// Per salire con una coda moderata bisogna aver spedito almeno questa frazione dell'obiettivo: senza traffico il
/// collegamento non ha dimostrato nulla.
pub const CLIMB_MIN_LOAD: f64 = 0.5;
/// Sotto questa frazione dell'obiettivo l'host è quasi fermo (schermo immobile): la coda non dice nulla su di noi.
pub const IDLE_LOAD: f64 = 0.1;
/// Un intervallo fra due statistiche in cui è arrivato meno di questa frazione di quanto era partito è un blocco del
/// collegamento, non una banda più bassa (con poca banda la consegna rallenta ma non si ferma).
pub const SILENCE_RATIO: f64 = 0.1;
/// Per giudicare un blocco l'intervallo deve aver visto partire almeno tanti byte.
const SILENCE_MIN_BYTES: u64 = 2_000;
/// Quota massima della soglia della coda di invio che un keyframe può occupare (vedi
/// [`RateController::on_oversized_keyframe`]).
pub const KEY_QUEUE_SHARE: f64 = 0.6;
/// Statistiche di fila (da 200 ms) con la coda alta oltre le quali è congestione anche con la consegna quasi al passo:
/// superando di poco la capacità si consegna il 90–95% di quanto si spedisce, ma la coda cresce e resta. I ritardi
/// della radio durano meno.
pub const PERSISTENT_QUEUE_WINDOWS: u32 = 3;

/// Finestra lunga del confronto fra spedito e consegnato in P2P diretto (µs): il 5G consegna a strappi (buchi da
/// 20–80 ms più volte al secondo, blocchi più lunghi ogni tanto) e su 1,5 s il consegnato oscillava fra il 65% e il 160%.
pub const LONG_PACE_WINDOW_US: u64 = 4_000_000;
/// La finestra lunga vale da questo tempo in su (µs); prima si usa quella corta.
pub const LONG_PACE_MIN_US: u64 = 2_500_000;
/// In P2P diretto si giudica il collegamento solo se si spedisce almeno questa frazione dell'obiettivo (parità
/// compresa): con poco traffico i ritardi della radio non dicono nulla su di noi.
pub const P2P_JUDGE_MIN_LOAD: f64 = 0.3;
/// In P2P diretto, coda oltre la quale (per [`P2P_OVERLOAD_WINDOWS`] statistiche di fila) si scende anche con la
/// consegna al passo: la latenza sta crescendo davvero (µs).
pub const P2P_OVERLOAD_US: u32 = 120_000;
/// Statistiche di fila (da 200 ms) con la coda oltre [`P2P_OVERLOAD_US`].
pub const P2P_OVERLOAD_WINDOWS: u32 = 5;
/// Consegnato oltre questa frazione dello spedito (senza perdite né encoder trattenuto): il collegamento porta tutto. Un
/// ritardo alto può essere una coda nostra in una rete con molto buffer, o il ritardo del 5G che sale da solo (cambi di
/// cella, scheduler): si vede solo provando a scendere, vedi `DelaySpike`.
pub const SPIKE_AT_PACE_RATIO: f64 = 0.95;
/// Riduzione di prova quando il ritardo è alto con la consegna al passo.
pub const SPIKE_CUT_FACTOR: f64 = 0.9;
/// Si scende ancora nello stesso episodio solo se la coda è scesa almeno a questa frazione di quella della riduzione
/// precedente: allora era (anche) nostra.
pub const SPIKE_HELPED_RATIO: f64 = 0.7;
/// Un episodio finisce quando la coda resta sotto [`P2P_OVERLOAD_US`] per questo tempo (µs).
pub const SPIKE_END_US: u64 = 2_000_000;
/// Fra la riduzione di prova di un episodio e quella del successivo passa almeno questo tempo (µs).
pub const SPIKE_GAP_US: u64 = 10_000_000;
/// In P2P diretto si sale finché la coda resta sotto questa soglia (µs) e non ci sono altri segni contrari.
pub const P2P_CLIMB_QUEUE_US: u32 = 35_000;
/// Crescita per statistica a regime in P2P diretto (circa +13% al secondo).
pub const P2P_GROWTH: f64 = 1.025;
/// In P2P diretto, dopo una congestione si scende alla capacità misurata per questo fattore (margine perché la coda si
/// svuoti), e al massimo fino a [`P2P_MAX_CUT_FACTOR`] del bitrate in un colpo.
pub const P2P_CAPACITY_FACTOR: f64 = 0.9;
/// Vedi [`P2P_CAPACITY_FACTOR`].
pub const P2P_MAX_CUT_FACTOR: f64 = 0.6;
/// In P2P diretto, distanza minima fra due riduzioni (µs): le statistiche arrivano con un RTT di ritardo e la finestra
/// lunga deve vedere l'effetto della riduzione.
pub const P2P_DECREASE_GAP_US: u64 = 1_500_000;
/// In P2P diretto, attesa dopo una riduzione prima di risalire (µs).
pub const P2P_INCREASE_AFTER_US: u64 = 2_000_000;
/// In P2P diretto il tetto si rialza ogni tanto la prima volta (µs), raddoppiando a ogni sonda fallita fino a
/// [`P2P_CEILING_PROBE_MAX_US`].
pub const P2P_CEILING_PROBE_EVERY_US: u64 = 5_000_000;
/// Vedi [`P2P_CEILING_PROBE_EVERY_US`].
pub const P2P_CEILING_PROBE_MAX_US: u64 = 20_000_000;
/// In P2P diretto il tetto si dimentica dopo questo tempo senza congestioni (µs).
pub const P2P_CEILING_FORGET_US: u64 = 45_000_000;
/// In P2P diretto l'obiettivo non sale oltre questo multiplo della consegna più alta vista di recente (convertita in
/// bit dell'encoder): con lo schermo quasi fermo l'encoder non riempie il bitrate e l'obiettivo, senza freni, salirebbe
/// al massimo per poi travolgere il collegamento al primo movimento.
pub const APP_LIMITED_HEADROOM: f64 = 1.5;
/// Finestra in cui si cerca la consegna più alta (µs).
pub const PROVEN_WINDOW_US: u64 = 20_000_000;
/// Ogni campione della consegna dimostrata copre questo tempo (µs).
pub const PROVEN_SAMPLE_US: u64 = 2_000_000;
/// Un trattenuto dell'encoder (coda di invio piena, vedi `Host::encode_allowed`) conta come segno di coda per questo
/// tempo (µs).
pub const HOLD_EVIDENCE_US: u64 = 2_000_000;
/// Il trasporto P2P spedisce almeno a questo multiplo dell'obiettivo (parità compresa): un keyframe parte in fretta e
/// un collegamento che si è fermato smaltisce l'arretrato.
pub const TRANSPORT_RATE_FACTOR: f64 = 2.5;
/// Ritmo minimo del trasporto P2P (bit/s).
pub const TRANSPORT_MIN_RATE_BPS: u64 = 2_000_000;
/// Peso di parità e intestazioni sul bitrate dell'encoder prima di averlo misurato.
pub const DEFAULT_OVERHEAD: f64 = 1.15;

/// Fase del controllo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Salita rapida iniziale.
    Startup,
    /// Salita lenta e discesa rapida.
    Steady,
}

/// Giudizio su una finestra di statistiche.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Il collegamento è congestionato, con la coda a dimostrarlo.
    Congested,
    /// Perdite catastrofiche senza una coda alta a spiegarle (o senza modo di misurarla): si scende per prudenza, ma
    /// non si ricorda un tetto, perché potrebbe essere solo una raffica del Wi-Fi.
    HeavyLoss,
    /// Va tutto bene: si può salire.
    Fine,
    /// Né l'uno né l'altro: si resta.
    Hold,
}

impl Verdict {
    /// Con pochi frame nella finestra l'unico giudizio che conta è la congestione: tutto il resto diventa `Hold`.
    fn congestion_or_hold(self) -> Verdict {
        if self == Verdict::Congested {
            self
        } else {
            Verdict::Hold
        }
    }
}

/// Giudica una finestra: `loss` è la frazione di frame persi, `queue_us` la coda misurata (`None` = non misurabile).
///
/// Una coda misurata e bassa vince su tutto: se la coda è vuota, le perdite non vengono da un collegamento intasato e
/// abbassare il bitrate non le cura (una raffica del Wi-Fi può far perdere anche metà di una finestra).
pub fn judge(loss: f64, queue_us: Option<u32>) -> Verdict {
    match queue_us {
        // senza misura della coda ci si fida solo di perdite catastrofiche
        None if loss >= LOSS_ALONE => Verdict::HeavyLoss,
        None => Verdict::Hold,
        Some(q) if q >= QUEUE_ALONE_US => Verdict::Congested,
        Some(q) if q >= QUEUE_HIGH_US && loss >= LOSS_WITH_QUEUE => Verdict::Congested,
        // coda a metà e perdite catastrofiche: un buffer corto con un forte eccesso di traffico
        Some(q) if q >= QUEUE_LOW_US && loss >= LOSS_ALONE => Verdict::HeavyLoss,
        Some(q) if q < QUEUE_LOW_US => Verdict::Fine,
        Some(_) => Verdict::Hold,
    }
}

/// Perché il bitrate è sceso, per il log (contatori cumulativi).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CutCounters {
    /// Riduzioni per congestione (coda alta e consegna che non tiene il passo, o coda alta che resta).
    pub congestion: u32,
    /// Riduzioni per perdite pesanti.
    pub heavy_loss: u32,
    /// Riduzioni per uno svuotamento della coda dell'host ([`RateController::on_send_stall`]).
    pub drain: u32,
    /// Statistiche con la coda alta che **non** hanno abbassato il bitrate, perché la consegna era al passo, il
    /// collegamento era bloccato o l'host quasi fermo (schermo immobile): i falsi allarmi del jitter (dalla 1.6.2).
    pub spared: u32,
    /// Svuotamenti della coda dell'host che **non** hanno abbassato il bitrate perché il collegamento consegnava
    /// quanto spedito (P2P diretto, dalla 1.6.3): sono blocchi della radio, non banda che manca.
    pub drain_spared: u32,
    /// Riduzioni perché l'encoder restava trattenuto (la coda di invio piena per buona parte del tempo con il
    /// collegamento che si muove: si produce più di quanto passa), dalla 1.7.0.
    pub held: u32,
}

/// Confronto fra quanto l'host ha spedito e quanto il client ha ricevuto in una finestra recente.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    /// Velocità di invio (bit/s), sfasata di un RTT per confrontarla con quella di consegna.
    pub sent_bps: u64,
    /// Velocità di consegna (bit/s).
    pub rx_bps: u64,
    /// Nella finestra c'è stato un intervallo in cui non è arrivato quasi nulla mentre si spediva (blocco).
    pub silence: bool,
}

impl Pace {
    /// Consegnato / spedito.
    pub fn ratio(&self) -> f64 {
        if self.sent_bps == 0 {
            1.0
        } else {
            self.rx_bps as f64 / self.sent_bps as f64
        }
    }
}

/// Come [`judge`], ma con il confronto fra spedito e consegnato (`pace`) e il bitrate attuale (`bitrate_bps`);
/// `persistent` dice che la coda è alta da [`PERSISTENT_QUEUE_WINDOWS`] statistiche di fila. Senza confronto si
/// comporta esattamente come [`judge`]. Vale per LAN e relay, dove il RTT non oscilla per conto suo: la coda alta resta
/// congestione come prima, salvo a schermo fermo e durante un blocco del collegamento, e si sale solo con la coda sotto
/// [`QUEUE_LOW_US`]. Per il P2P diretto vedi [`judge_p2p`].
pub fn judge_paced(
    loss: f64,
    queue_us: Option<u32>,
    pace: Option<Pace>,
    bitrate_bps: u64,
    persistent: bool,
) -> Verdict {
    let (Some(q), Some(p)) = (queue_us, pace) else { return judge(loss, queue_us) };
    let load = p.sent_bps as f64 / bitrate_bps.max(1) as f64;
    let idle = load < IDLE_LOAD;
    let lossy = loss >= LOSS_WITH_QUEUE;
    let behind_ratio = if lossy { BEHIND_RATIO_WITH_LOSS } else { BEHIND_RATIO };
    let behind = !idle && !p.silence && p.ratio() < behind_ratio;
    if q >= QUEUE_ALONE_US || (q >= QUEUE_HIGH_US && lossy) {
        // coda alta: congestione salvo a schermo fermo e durante un blocco del collegamento
        let strict = !idle && !p.silence;
        if behind || strict || (persistent && strict) {
            return Verdict::Congested;
        }
        return if q >= QUEUE_LOW_US && loss >= LOSS_ALONE { Verdict::HeavyLoss } else { Verdict::Hold };
    }
    if q >= QUEUE_LOW_US && loss >= LOSS_ALONE {
        return Verdict::HeavyLoss;
    }
    if q < QUEUE_LOW_US {
        Verdict::Fine
    } else {
        Verdict::Hold
    }
}

/// Giudizio in P2P diretto (dalla 1.7.0, vedi la documentazione del modulo). `pace` è il confronto sulla finestra
/// lunga (o, nei primi secondi, su quella corta), `load` quanto si spedisce rispetto all'obiettivo (parità compresa),
/// `held` dice che l'encoder è stato trattenuto da poco perché la coda di invio era piena, `overload` che la coda è
/// oltre [`P2P_OVERLOAD_US`] da [`P2P_OVERLOAD_WINDOWS`] statistiche di fila.
pub fn judge_p2p(
    loss: f64,
    queue_us: Option<u32>,
    pace: Option<Pace>,
    load: f64,
    held: bool,
    overload: bool,
) -> Verdict {
    let Some(q) = queue_us else { return judge(loss, None) };
    let lossy = loss >= LOSS_WITH_QUEUE;
    let Some(p) = pace else {
        // primi istanti, senza confronto: solo una coda enorme e duratura fa scendere
        return if overload {
            Verdict::Congested
        } else if q < QUEUE_JITTER_US && !lossy {
            Verdict::Fine
        } else {
            Verdict::Hold
        };
    };
    let busy = load >= P2P_JUDGE_MIN_LOAD && !p.silence;
    let behind_ratio = if lossy { BEHIND_RATIO_WITH_LOSS } else { BEHIND_RATIO };
    let behind = busy && p.ratio() < behind_ratio;
    let queue_sign = q >= QUEUE_JITTER_US || held || lossy;
    if (behind && queue_sign) || (overload && busy) {
        return Verdict::Congested;
    }
    if q >= QUEUE_LOW_US && loss >= LOSS_ALONE {
        return Verdict::HeavyLoss;
    }
    if q < P2P_CLIMB_QUEUE_US && !lossy && !behind && !p.silence && !held {
        Verdict::Fine
    } else {
        Verdict::Hold
    }
}

/// Limiti del bitrate.
#[derive(Clone, Copy, Debug)]
pub struct RateConfig {
    /// Bitrate di partenza (bit/s).
    pub start_bps: u64,
    /// Minimo (bit/s).
    pub min_bps: u64,
    /// Massimo (bit/s).
    pub max_bps: u64,
}

/// Contatori del client all'ultima statistica.
#[derive(Clone, Copy, Debug)]
struct Prev {
    ok: u32,
    lost: u32,
    bytes: u32,
    at_us: u64,
}

/// Episodio di ritardo alto con la consegna al passo, in P2P diretto (dalla 1.7.2).
///
/// Nei test in auto dell'11–23/12 più di metà delle riduzioni avveniva con il consegnato al 97% e oltre, a raffica: il
/// 10% ogni volta e un tetto che poi frenava la risalita, fino a 1 Mbit/s su collegamenti che portavano tutto. Ora si
/// scende una volta di prova; se la coda non cala il ritardo non dipende da noi e si resta, altrimenti si continua.
#[derive(Clone, Copy, Debug)]
struct DelaySpike {
    /// Coda alla riduzione di prova più recente (µs).
    cut_queue_us: u32,
    /// Quando è avvenuta (µs).
    cut_at_us: u64,
    /// Ultima statistica con la coda oltre [`P2P_OVERLOAD_US`] (µs).
    last_high_us: u64,
}

/// Tetto ricordato dopo una congestione.
#[derive(Clone, Copy, Debug)]
struct Ceiling {
    bps: u64,
    /// Ultima volta che è stato fissato o rialzato (µs).
    last_move_us: u64,
    /// Ultima congestione (µs).
    last_congestion_us: u64,
    /// Ogni quanto si rialza (µs): raddoppia a ogni sonda fallita.
    probe_every_us: u64,
}

/// Il controllo.
#[derive(Clone, Debug)]
pub struct RateController {
    cfg: RateConfig,
    /// Massimo fissato alla creazione: [`RateController::set_max_bps`] non lo supera mai.
    hard_max_bps: u64,
    bitrate_bps: u64,
    phase: Phase,
    last_decrease_us: Option<u64>,
    prev: Option<Prev>,
    decreases: u32,
    last_verdict: Verdict,
    last_rx_rate_bps: Option<u64>,
    ceiling: Option<Ceiling>,
    /// Byte di payload spediti dall'host: (istante, totale), vedi [`RateController::note_sent`].
    sent: VecDeque<(u64, u64)>,
    /// Statistiche recenti: (istante sull'host, byte ricevuti dal client, byte spediti un RTT prima).
    pace_samples: VecDeque<(u64, u64, u64)>,
    /// Totale ricevuto dal client, senza il giro dei 32 bit del contatore.
    rx_total: u64,
    last_pace: Option<Pace>,
    /// Confronto sulla finestra lunga ([`LONG_PACE_WINDOW_US`]), se copre almeno [`LONG_PACE_MIN_US`].
    long_pace: Option<Pace>,
    /// Statistiche di fila con la coda alta.
    high_queue_streak: u32,
    /// Statistiche di fila con la coda oltre [`P2P_OVERLOAD_US`].
    overload_streak: u32,
    /// Episodio di ritardo alto con la consegna al passo (P2P diretto).
    spike: Option<DelaySpike>,
    cuts: CutCounters,
    /// Collegamento con il RTT che oscilla per conto suo (P2P diretto): vedi [`judge_p2p`].
    jitter_tolerant: bool,
    /// Consegna al secondo vista di recente: (istante, bit/s), per [`APP_LIMITED_HEADROOM`].
    proven: VecDeque<(u64, u64)>,
    /// Ultimo campione per la consegna dimostrata: (istante, totale ricevuto, totale spedito un RTT prima).
    proven_mark: Option<(u64, u64, u64)>,
    /// Byte usciti dall'encoder (frame interi, prima della frammentazione), vedi [`RateController::note_encoded`].
    encoded_total: u64,
    /// Ultimo totale spedito (payload con parità e ritrasmissioni), per il peso di parità e intestazioni.
    sent_total: u64,
    /// Ultimo trattenuto dell'encoder (coda di invio piena), vedi [`RateController::note_hold`].
    last_hold_us: Option<u64>,
}

impl RateController {
    /// Crea il controllo, che parte da `cfg.start_bps` (portato nei limiti).
    pub fn new(cfg: RateConfig) -> Self {
        let max = cfg.max_bps.max(cfg.min_bps);
        let bitrate_bps = cfg.start_bps.clamp(cfg.min_bps, max);
        RateController {
            cfg: RateConfig { max_bps: max, ..cfg },
            hard_max_bps: max,
            bitrate_bps,
            phase: Phase::Startup,
            last_decrease_us: None,
            prev: None,
            decreases: 0,
            last_verdict: Verdict::Hold,
            last_rx_rate_bps: None,
            ceiling: None,
            sent: VecDeque::new(),
            pace_samples: VecDeque::new(),
            rx_total: 0,
            last_pace: None,
            long_pace: None,
            high_queue_streak: 0,
            overload_streak: 0,
            spike: None,
            cuts: CutCounters::default(),
            jitter_tolerant: false,
            proven: VecDeque::new(),
            proven_mark: None,
            encoded_total: 0,
            sent_total: 0,
            last_hold_us: None,
        }
    }

    /// L'encoder ha prodotto `bytes` byte (un frame intero, spedito): con [`RateController::note_sent`] dà il peso di
    /// parità, intestazioni e ritrasmissioni sul bitrate dell'encoder ([`RateController::overhead`]).
    pub fn note_encoded(&mut self, bytes: usize) {
        self.encoded_total = self.encoded_total.saturating_add(bytes as u64);
    }

    /// Byte spediti per ogni byte uscito dall'encoder (parità, intestazioni, ritrasmissioni): tra 1 e 2, e
    /// [`DEFAULT_OVERHEAD`] finché non c'è abbastanza traffico per misurarlo.
    pub fn overhead(&self) -> f64 {
        if self.encoded_total < 200_000 {
            return DEFAULT_OVERHEAD;
        }
        (self.sent_total as f64 / self.encoded_total as f64).clamp(1.0, 2.0)
    }

    /// L'encoder è stato trattenuto perché la coda di invio era piena (`Host::encode_allowed`): per
    /// [`HOLD_EVIDENCE_US`] conta come segno di coda nel giudizio del P2P diretto.
    pub fn note_hold(&mut self, now_us: u64) {
        self.last_hold_us = Some(now_us);
    }

    /// L'encoder è rimasto trattenuto per buona parte del tempo recente con il collegamento che si muove
    /// (`Host::encode_allowed`): si produce più di quanto il collegamento porta. Con l'encoder trattenuto lo spedito
    /// non supera mai il consegnato, quindi il confronto fra i due non può accorgersene: è questo il segno della banda
    /// che manca. Si scende come per una congestione (alla consegna misurata).
    pub fn on_encoder_overload(&mut self, now_us: u64) -> Verdict {
        self.note_hold(now_us);
        let before = self.decreases;
        let congestion = self.cuts.congestion;
        let v = self.apply(now_us, Verdict::Congested);
        if self.decreases > before {
            // la riduzione va contata qui, non fra quelle per la coda delle statistiche
            self.cuts.congestion = congestion;
            self.cuts.held += 1;
        }
        v
    }

    fn held_recently(&self, now_us: u64) -> bool {
        self.last_hold_us.is_some_and(|t| now_us.saturating_sub(t) <= HOLD_EVIDENCE_US)
    }

    /// Consegna più alta vista nella finestra [`PROVEN_WINDOW_US`] (bit/s sul filo), se c'è.
    pub fn proven_bps(&self) -> Option<u64> {
        self.proven.iter().map(|&(_, b)| b).max()
    }

    /// Ritmo a cui il trasporto P2P deve poter spedire (bit/s, dalla 1.7.0): [`TRANSPORT_RATE_FACTOR`] volte l'obiettivo
    /// con parità e intestazioni, e almeno un quarto in più della consegna più alta vista di recente. È il minimo di
    /// ritmo e finestra dato al controllo di congestione di QUIC: così chi decide quanto spedire è solo questo controllo
    /// (BBR resta sotto come rete di sicurezza, e conta solo se vuole spedire di più).
    pub fn transport_rate_bps(&self) -> u64 {
        let by_target = self.bitrate_bps as f64 * self.overhead() * TRANSPORT_RATE_FACTOR;
        let by_proven = self.proven_bps().map_or(0.0, |p| p as f64 * 1.25);
        (by_target.max(by_proven) as u64).max(TRANSPORT_MIN_RATE_BPS)
    }

    /// L'host ha consegnato al trasporto `total_bytes` byte di payload video dall'inizio (contatore cumulativo, come
    /// `rx_bytes` del client: dati, parità e ritrasmissioni). Va chiamata dopo ogni frame e ogni ritrasmissione: abilita
    /// il confronto fra spedito e consegnato (vedi [`judge_paced`]).
    pub fn note_sent(&mut self, now_us: u64, total_bytes: u64) {
        if self.sent.back().is_some_and(|&(_, b)| b == total_bytes) {
            return;
        }
        self.sent_total = total_bytes;
        self.sent.push_back((now_us, total_bytes));
        while self.sent.len() > 2 && self.sent[1].0 + LONG_PACE_WINDOW_US + 2_000_000 < now_us {
            self.sent.pop_front();
        }
    }

    /// Byte spediti fino all'istante `t_us` (0 prima del primo invio).
    fn sent_at(&self, t_us: u64) -> u64 {
        self.sent.iter().take_while(|&&(t, _)| t <= t_us).last().map_or(0, |&(_, b)| b)
    }

    /// Il collegamento ha un RTT che oscilla per conto suo (P2P diretto, cioè 5G o un altro Wi-Fi): la coda alta da sola
    /// non basta per scendere e si può salire con una coda moderata (vedi [`judge_paced`]).
    pub fn set_jitter_tolerant(&mut self, tolerant: bool) {
        self.jitter_tolerant = tolerant;
    }

    /// L'ultimo keyframe non sta nella coda di invio: è grande `key_bytes` e la coda ne regge `queue_limit_bytes`.
    /// Ogni keyframe farebbe ripartire uno svuotamento, che ne chiede un altro: si scende subito al bitrate con cui
    /// un keyframe occupa al massimo [`KEY_QUEUE_SHARE`] della coda (i keyframe crescono con il bitrate). Vale anche
    /// nei primi secondi dopo il ritorno e per gli svuotamenti che non abbassano il bitrate. Restituisce `true` se il
    /// bitrate è sceso.
    pub fn on_oversized_keyframe(&mut self, now_us: u64, key_bytes: usize, queue_limit_bytes: usize) -> bool {
        if key_bytes == 0 || (key_bytes as f64) <= queue_limit_bytes as f64 * KEY_QUEUE_SHARE {
            return false;
        }
        let factor = queue_limit_bytes as f64 * KEY_QUEUE_SHARE / key_bytes as f64;
        let next = ((self.bitrate_bps as f64 * factor) as u64).max(self.cfg.min_bps).min(self.bitrate_bps);
        if next >= self.bitrate_bps {
            return false;
        }
        self.phase = Phase::Steady;
        self.decreases += 1;
        self.cuts.drain += 1;
        let probe_every_us =
            self.ceiling.map_or(CEILING_PROBE_EVERY_US, |c| (c.probe_every_us * 2).min(CEILING_PROBE_MAX_US));
        self.ceiling = Some(Ceiling { bps: next, last_move_us: now_us, last_congestion_us: now_us, probe_every_us });
        self.bitrate_bps = next;
        self.last_decrease_us = Some(now_us);
        true
    }

    /// Uno svuotamento della coda dell'host merita un taglio del bitrate? In P2P diretto (5G) no, se nell'ultima
    /// finestra il collegamento ha consegnato almeno [`BEHIND_RATIO`] di quanto spedito: lo svuotamento viene da un
    /// blocco della radio, non da un bitrate troppo alto, e tagliare non lo evita (nei test della 1.6.2, 86 tagli per
    /// svuotamento con il bitrate già al minimo e la consegna all'85–125%). Senza confronto, o in LAN e relay, sì.
    /// Se no, il caso si conta in [`CutCounters::drain_spared`].
    pub fn drain_justified(&mut self) -> bool {
        if !self.jitter_tolerant {
            return true;
        }
        let Some(p) = self.last_pace else { return true };
        let load = p.sent_bps as f64 / self.bitrate_bps.max(1) as f64;
        let justified = load >= IDLE_LOAD && !p.silence && p.ratio() < BEHIND_RATIO;
        if !justified {
            self.cuts.drain_spared += 1;
        }
        justified
    }

    /// Riduzioni del bitrate per motivo e falsi allarmi ignorati (per il log).
    pub fn cut_counters(&self) -> CutCounters {
        self.cuts
    }

    /// Ultimo confronto fra spedito e consegnato, se c'è.
    pub fn last_pace(&self) -> Option<Pace> {
        self.last_pace
    }

    /// Aggiorna il confronto con una statistica arrivata a `now_us` (`rx_delta` byte nuovi, RTT recente `rtt_us`).
    fn update_pace(&mut self, now_us: u64, rx_delta: u32, rtt_us: u32) {
        if self.sent.is_empty() {
            return;
        }
        self.rx_total = self.rx_total.saturating_add(u64::from(rx_delta));
        // i byte ricevuti adesso sono partiti circa un RTT fa. Il RTT recente, code comprese: il confronto misura la
        // portata (quanto passa), il ritardo lo misurano già i ping (la coda) e lo svuotamento della coda dell'host. Con
        // il RTT di base gli episodi di ritardo della radio sul 5G sembrerebbero banda che manca.
        let lag = u64::from(rtt_us).min(1_000_000);
        let sent = self.sent_at(now_us.saturating_sub(lag));
        self.pace_samples.push_back((now_us, self.rx_total, sent));
        while self.pace_samples.len() > 2 && now_us.saturating_sub(self.pace_samples[1].0) >= LONG_PACE_WINDOW_US {
            self.pace_samples.pop_front();
        }
        self.update_proven(now_us);
        self.last_pace = self.pace_over(now_us, PACE_WINDOW_US, PACE_MIN_WINDOW_US);
        self.long_pace = self.pace_over(now_us, LONG_PACE_WINDOW_US, LONG_PACE_MIN_US);
    }

    /// Confronto fra spedito e consegnato sugli ultimi `window_us` (almeno `min_us` di campioni, altrimenti `None`).
    fn pace_over(&self, now_us: u64, window_us: u64, min_us: u64) -> Option<Pace> {
        let &(_, rx1, sent1) = self.pace_samples.back()?;
        let start = self.pace_samples.iter().position(|&(t, _, _)| now_us.saturating_sub(t) < window_us)?;
        // il campione appena prima della finestra, se c'è, ne fa da inizio
        let start = start.saturating_sub(1);
        let samples = self.pace_samples.range(start..);
        let &(t0, rx0, sent0) = self.pace_samples.get(start)?;
        let dt = now_us.saturating_sub(t0);
        if dt < min_us {
            return None;
        }
        let silence = samples.clone().zip(samples.skip(1)).any(|(a, b)| {
            let out = b.2.saturating_sub(a.2);
            out >= SILENCE_MIN_BYTES && (b.1.saturating_sub(a.1) as f64) < out as f64 * SILENCE_RATIO
        });
        Some(Pace {
            sent_bps: sent1.saturating_sub(sent0) * 8 * 1_000_000 / dt,
            rx_bps: rx1.saturating_sub(rx0) * 8 * 1_000_000 / dt,
            silence,
        })
    }

    /// Consegna dimostrata ogni [`PROVEN_SAMPLE_US`], per [`RateController::proven_bps`]: quanto è arrivato, ma mai più
    /// di quanto è partito nello stesso tempo. Dopo un blocco l'arretrato arriva tutto insieme e da solo farebbe
    /// sembrare il collegamento molto più capace di quanto è.
    fn update_proven(&mut self, now_us: u64) {
        let sent = self.pace_samples.back().map_or(0, |&(_, _, s)| s);
        let Some((t0, rx0, sent0)) = self.proven_mark else {
            self.proven_mark = Some((now_us, self.rx_total, sent));
            return;
        };
        let dt = now_us.saturating_sub(t0);
        if dt < PROVEN_SAMPLE_US {
            return;
        }
        let shown = self.rx_total.saturating_sub(rx0).min(sent.saturating_sub(sent0));
        let bps = shown * 8 * 1_000_000 / dt;
        self.proven.push_back((now_us, bps));
        self.proven_mark = Some((now_us, self.rx_total, sent));
        while self.proven.front().is_some_and(|&(t, _)| now_us.saturating_sub(t) > PROVEN_WINDOW_US) {
            self.proven.pop_front();
        }
    }

    /// Bitrate che l'encoder dovrebbe usare adesso (bit/s).
    pub fn bitrate_bps(&self) -> u64 {
        self.bitrate_bps
    }

    /// Fase corrente.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Numero di riduzioni fatte finora.
    pub fn decreases(&self) -> u32 {
        self.decreases
    }

    /// Ultimo giudizio.
    pub fn last_verdict(&self) -> Verdict {
        self.last_verdict
    }

    /// Tetto attuale (bit/s), se c'è.
    pub fn ceiling_bps(&self) -> Option<u64> {
        self.ceiling.map(|c| c.bps)
    }

    /// Ultima velocità di consegna misurata (bit/s), se la finestra era abbastanza lunga.
    pub fn last_rx_rate_bps(&self) -> Option<u64> {
        self.last_rx_rate_bps
    }

    /// Massimo attuale (bit/s).
    pub fn max_bps(&self) -> u64 {
        self.cfg.max_bps
    }

    /// Cambia il massimo durante la sessione (bit/s), entro `[min, massimo iniziale]`. Serve all'host per non far
    /// salire l'obiettivo molto oltre il bitrate che l'encoder può usare con profitto: un obiettivo di 32 Mbit/s con un
    /// encoder fermo a 15 rende inutili le riduzioni (si taglia l'obiettivo, ma l'encoder non cambia).
    pub fn set_max_bps(&mut self, max_bps: u64) {
        let max = max_bps.clamp(self.cfg.min_bps, self.hard_max_bps);
        self.cfg.max_bps = max;
        self.bitrate_bps = self.bitrate_bps.min(max);
        if let Some(c) = &mut self.ceiling {
            c.bps = c.bps.min(max);
        }
    }

    /// La coda di invio dell'host ha superato la soglia e lo scarto alla sorgente ha dovuto svuotarla (frame saltati e
    /// un keyframe per ripartire). È congestione vista dal lato host, prima ancora che il client misuri perdite o coda:
    /// si scende di un passo fisso e si fissa un tetto. Se succede di nuovo a breve, la sonda del tetto si allontana
    /// (come per ogni congestione), così uno stallo periodico del Wi-Fi porta il bitrate dove lo stallo entra nella
    /// coda invece di provocare un keyframe ogni pochi secondi. La velocità di consegna non si usa: misurata durante
    /// uno stallo è vicina a zero e taglierebbe troppo.
    pub fn on_send_stall(&mut self, now_us: u64) -> Verdict {
        self.last_verdict = Verdict::Congested;
        self.phase = Phase::Steady;
        let since_decrease = self.last_decrease_us.map(|t| now_us.saturating_sub(t));
        if since_decrease.is_none_or(|d| d >= DECREASE_GAP_US) {
            let next =
                ((self.bitrate_bps as f64 * STALL_DECREASE_FACTOR) as u64).max(self.cfg.min_bps).min(self.bitrate_bps);
            if next < self.bitrate_bps {
                self.decreases += 1;
                self.cuts.drain += 1;
            }
            let ceiling = ((self.bitrate_bps as f64 * STALL_CEILING_FACTOR) as u64).max(next).min(self.cfg.max_bps);
            let probe_every_us =
                self.ceiling.map_or(CEILING_PROBE_EVERY_US, |c| (c.probe_every_us * 2).min(CEILING_PROBE_MAX_US));
            self.ceiling =
                Some(Ceiling { bps: ceiling, last_move_us: now_us, last_congestion_us: now_us, probe_every_us });
            self.bitrate_bps = next;
            self.last_decrease_us = Some(now_us);
        }
        Verdict::Congested
    }

    /// Come [`RateController::on_stats`], ma senza cambiare il bitrate: aggiorna solo i contatori di riferimento e la
    /// velocità di consegna. Serve quando il giudizio sarebbe falsato: video in pausa (passano solo audio e
    /// riempimento) o primi secondi dopo il ritorno (il trasporto sta riscoprendo la banda).
    pub fn observe_stats(&mut self, now_us: u64, s: &Stats) -> Verdict {
        let cur = Prev { ok: s.frames_ok, lost: s.frames_lost, bytes: s.rx_bytes, at_us: now_us };
        let Some(prev) = self.prev.replace(cur) else { return Verdict::Hold };
        let dt = now_us.saturating_sub(prev.at_us);
        self.last_rx_rate_bps =
            (dt >= MIN_RATE_WINDOW_US).then(|| u64::from(cur.bytes.wrapping_sub(prev.bytes)) * 8 * 1_000_000 / dt);
        self.update_pace(now_us, cur.bytes.wrapping_sub(prev.bytes), s.rtt_us);
        Verdict::Hold
    }

    /// Elabora una statistica del client (contatori cumulativi). `now_us` è l'orologio dell'host.
    pub fn on_stats(&mut self, now_us: u64, s: &Stats) -> Verdict {
        let cur = Prev { ok: s.frames_ok, lost: s.frames_lost, bytes: s.rx_bytes, at_us: now_us };
        let Some(prev) = self.prev.replace(cur) else { return Verdict::Hold };
        let ok = cur.ok.wrapping_sub(prev.ok);
        let lost = cur.lost.wrapping_sub(prev.lost);
        let dt = now_us.saturating_sub(prev.at_us);
        self.last_rx_rate_bps =
            (dt >= MIN_RATE_WINDOW_US).then(|| u64::from(cur.bytes.wrapping_sub(prev.bytes)) * 8 * 1_000_000 / dt);
        self.update_pace(now_us, cur.bytes.wrapping_sub(prev.bytes), s.rtt_us);
        let queue = (s.queue_delay_us != QUEUE_DELAY_UNKNOWN).then_some(s.queue_delay_us);
        let total = ok.saturating_add(lost);
        let loss = if total == 0 { 0.0 } else { f64::from(lost) / f64::from(total) };
        let high = queue.is_some_and(|q| q >= QUEUE_ALONE_US || (q >= QUEUE_HIGH_US && loss >= LOSS_WITH_QUEUE));
        self.high_queue_streak = if high { self.high_queue_streak.saturating_add(1) } else { 0 };
        let persistent = self.high_queue_streak >= PERSISTENT_QUEUE_WINDOWS;
        let over = queue.is_some_and(|q| q >= P2P_OVERLOAD_US);
        self.overload_streak = if over { self.overload_streak.saturating_add(1) } else { 0 };
        if self.jitter_tolerant {
            // solo la finestra lunga: su 1,5 s il consegnato del 5G oscilla troppo per giudicare (nei primi secondi
            // della sessione, quindi, scende solo una coda enorme che dura)
            let pace = self.long_pace;
            let wire_target = self.bitrate_bps as f64 * self.overhead();
            let load = pace.map_or(1.0, |p| p.sent_bps as f64 / wire_target.max(1.0));
            let overload = self.overload_streak >= P2P_OVERLOAD_WINDOWS;
            // con pochi frame le perdite non dicono nulla: si giudica come senza perdite
            let loss = if total < MIN_FRAMES { 0.0 } else { loss };
            let held = self.held_recently(now_us);
            let v = judge_p2p(loss, queue, pace, load, held, overload);
            let alarm = high || over || held;
            if let (true, Some(sp)) = (over, &mut self.spike) {
                sp.last_high_us = now_us;
            }
            let at_pace = pace.is_some_and(|p| p.ratio() >= SPIKE_AT_PACE_RATIO);
            if v == Verdict::Congested && at_pace && !held && loss < LOSS_WITH_QUEUE {
                return self.on_delay_spike(now_us, queue.unwrap_or(0));
            }
            if alarm && v != Verdict::Congested {
                self.cuts.spared += 1;
            }
            return self.apply(now_us, v);
        }
        let v = if total < MIN_FRAMES {
            // finestra troppo povera di frame (schermo fermo o quasi): una coda altissima conta lo stesso, ma con il
            // confronto solo se il collegamento non consegna quanto si spedisce
            match (queue, self.last_pace) {
                (Some(q), Some(p)) if q >= QUEUE_ALONE_US => {
                    judge_paced(0.0, Some(q), Some(p), self.bitrate_bps, persistent).congestion_or_hold()
                }
                (Some(q), None) if q >= QUEUE_ALONE_US => Verdict::Congested,
                _ => Verdict::Hold,
            }
        } else {
            judge_paced(loss, queue, self.last_pace, self.bitrate_bps, persistent)
        };
        // con l'encoder trattenuto da poco non si sale: la coda nostra resta sull'host e il ritardo dei ping non la vede
        let v = if v == Verdict::Fine && self.held_recently(now_us) { Verdict::Hold } else { v };
        if high && v != Verdict::Congested {
            self.cuts.spared += 1;
        }
        self.apply(now_us, v)
    }

    /// Ritardo alto e duraturo con la consegna al passo: riduzione di prova, senza tetto (vedi [`DelaySpike`]).
    fn on_delay_spike(&mut self, now_us: u64, queue_us: u32) -> Verdict {
        let too_soon = self.last_decrease_us.is_some_and(|t| now_us.saturating_sub(t) < P2P_DECREASE_GAP_US);
        let spare = match self.spike {
            // stesso episodio
            Some(sp) if now_us.saturating_sub(sp.last_high_us) <= SPIKE_END_US => {
                let helped = f64::from(queue_us) <= f64::from(sp.cut_queue_us) * SPIKE_HELPED_RATIO;
                if helped && !too_soon {
                    // la prova ha funzionato: la coda è nostra, è una congestione come le altre (con il tetto)
                    self.spike = Some(DelaySpike { cut_queue_us: queue_us, cut_at_us: now_us, last_high_us: now_us });
                    return self.apply(now_us, Verdict::Congested);
                }
                true
            }
            Some(sp) => now_us.saturating_sub(sp.cut_at_us) < SPIKE_GAP_US,
            None => false,
        };
        if spare || too_soon {
            self.cuts.spared += 1;
            self.last_verdict = Verdict::Hold;
            return Verdict::Hold;
        }
        self.phase = Phase::Steady;
        self.spike = Some(DelaySpike { cut_queue_us: queue_us, cut_at_us: now_us, last_high_us: now_us });
        let next = ((self.bitrate_bps as f64 * SPIKE_CUT_FACTOR) as u64).max(self.cfg.min_bps);
        if next < self.bitrate_bps {
            self.decreases += 1;
            self.cuts.congestion += 1;
        }
        self.bitrate_bps = next;
        self.last_decrease_us = Some(now_us);
        self.last_verdict = Verdict::Congested;
        Verdict::Congested
    }

    fn apply(&mut self, now_us: u64, v: Verdict) -> Verdict {
        if self.jitter_tolerant {
            return self.apply_p2p(now_us, v);
        }
        self.last_verdict = v;
        let since_decrease = self.last_decrease_us.map(|t| now_us.saturating_sub(t));
        match v {
            Verdict::Congested | Verdict::HeavyLoss => {
                self.phase = Phase::Steady;
                if since_decrease.is_none_or(|d| d >= DECREASE_GAP_US) {
                    // con la coda a dimostrare che il collegamento è saturo, la velocità di consegna è la sua capacità:
                    // si scende a poco meno di quella (ma al massimo della metà in un colpo, se la misura fosse
                    // sporca); senza, o per perdite pesanti, di un passo fisso.
                    // La consegna è la più alta fra quella degli ultimi 200 ms e quella di tutta la finestra del
                    // confronto (dalla 1.7.1): con l'encoder trattenuto, o in un singhiozzo del Wi-Fi, negli ultimi
                    // 200 ms passa poco o nulla e il taglio arrivava alla metà (test del 10/12 in LAN: da 8,8 a 4,4
                    // Mbit/s con il collegamento che consegnava 9,4, e la qualità scesa a 720p). Con una congestione
                    // vera le due misure coincidono, e se dura il taglio successivo arriva dopo `DECREASE_GAP_US`.
                    let rx = if v == Verdict::Congested {
                        let window = self.last_pace.map(|p| p.rx_bps);
                        match (self.last_rx_rate_bps, window) {
                            (Some(a), Some(b)) => Some(a.max(b)),
                            (a, b) => a.or(b),
                        }
                    } else {
                        None
                    };
                    let target = match rx {
                        Some(r) => {
                            ((r as f64 * RX_RATE_FACTOR) as u64).max((self.bitrate_bps as f64 * MAX_CUT_FACTOR) as u64)
                        }
                        None => (self.bitrate_bps as f64 * DECREASE_FACTOR) as u64,
                    };
                    let next = target.min(self.bitrate_bps).max(self.cfg.min_bps);
                    if next < self.bitrate_bps {
                        self.decreases += 1;
                        if v == Verdict::Congested {
                            self.cuts.congestion += 1;
                        } else {
                            self.cuts.heavy_loss += 1;
                        }
                    }
                    if v == Verdict::Congested {
                        let bps = rx.map_or((self.bitrate_bps as f64 * CEILING_FACTOR) as u64, |r| {
                            (r as f64 * CEILING_RX_FACTOR) as u64
                        });
                        let bps = bps.max(next).min(self.cfg.max_bps);
                        // un tetto ancora in vigore e una nuova congestione: la sonda è fallita, la prossima più in là
                        let probe_every_us = self
                            .ceiling
                            .map_or(CEILING_PROBE_EVERY_US, |c| (c.probe_every_us * 2).min(CEILING_PROBE_MAX_US));
                        self.ceiling =
                            Some(Ceiling { bps, last_move_us: now_us, last_congestion_us: now_us, probe_every_us });
                    }
                    self.bitrate_bps = next;
                    self.last_decrease_us = Some(now_us);
                }
            }
            Verdict::Fine => {
                if since_decrease.is_none_or(|d| d >= INCREASE_AFTER_US) {
                    let next = match self.phase {
                        Phase::Startup => (self.bitrate_bps as f64 * STARTUP_GROWTH) as u64,
                        Phase::Steady => (self.bitrate_bps as f64 * STEADY_GROWTH) as u64 + STEADY_STEP_BPS,
                    };
                    let mut limit = self.cfg.max_bps;
                    if let Some(c) = &mut self.ceiling {
                        if now_us.saturating_sub(c.last_congestion_us) >= CEILING_FORGET_US.max(2 * c.probe_every_us) {
                            self.ceiling = None;
                        } else {
                            if now_us.saturating_sub(c.last_move_us) >= c.probe_every_us && self.bitrate_bps >= c.bps {
                                c.bps = (c.bps as f64 * CEILING_PROBE_FACTOR) as u64;
                                c.last_move_us = now_us;
                            }
                            limit = limit.min(c.bps);
                        }
                    }
                    self.bitrate_bps = next.min(limit);
                    if self.bitrate_bps >= self.cfg.max_bps {
                        self.phase = Phase::Steady;
                    }
                }
            }
            Verdict::Hold => {}
        }
        v
    }

    /// Come [`RateController::apply`], in P2P diretto (dalla 1.7.0, vedi la documentazione del modulo).
    fn apply_p2p(&mut self, now_us: u64, v: Verdict) -> Verdict {
        self.last_verdict = v;
        let since_decrease = self.last_decrease_us.map(|t| now_us.saturating_sub(t));
        let overhead = self.overhead();
        match v {
            Verdict::Congested | Verdict::HeavyLoss => {
                self.phase = Phase::Steady;
                if since_decrease.is_some_and(|d| d < P2P_DECREASE_GAP_US) {
                    return v;
                }
                // capacità misurata in bit dell'encoder: la consegna della finestra lunga senza parità e intestazioni
                let capacity = if v == Verdict::Congested {
                    self.long_pace.or(self.last_pace).map(|p| p.rx_bps as f64 / overhead)
                } else {
                    None
                };
                let floor = self.bitrate_bps as f64 * P2P_MAX_CUT_FACTOR;
                let target = match capacity {
                    Some(c) => (c * P2P_CAPACITY_FACTOR).max(floor),
                    None => self.bitrate_bps as f64 * DECREASE_FACTOR,
                };
                let next = (target as u64).min(self.bitrate_bps).max(self.cfg.min_bps);
                if next < self.bitrate_bps {
                    self.decreases += 1;
                    if v == Verdict::Congested {
                        self.cuts.congestion += 1;
                    } else {
                        self.cuts.heavy_loss += 1;
                    }
                }
                if let Some(c) = capacity {
                    // la capacità misurata diventa il tetto; una congestione con un tetto ancora in vigore vuol dire
                    // che la sonda è fallita, e la prossima si fa più in là
                    let bps = (c as u64).max(next).min(self.cfg.max_bps);
                    let probe_every_us = self
                        .ceiling
                        .map_or(P2P_CEILING_PROBE_EVERY_US, |c| (c.probe_every_us * 2).min(P2P_CEILING_PROBE_MAX_US));
                    self.ceiling =
                        Some(Ceiling { bps, last_move_us: now_us, last_congestion_us: now_us, probe_every_us });
                }
                self.bitrate_bps = next;
                self.last_decrease_us = Some(now_us);
            }
            Verdict::Fine => {
                if since_decrease.is_some_and(|d| d < P2P_INCREASE_AFTER_US) {
                    return v;
                }
                let next = match self.phase {
                    Phase::Startup => (self.bitrate_bps as f64 * STARTUP_GROWTH) as u64,
                    Phase::Steady => (self.bitrate_bps as f64 * P2P_GROWTH) as u64 + STEADY_STEP_BPS,
                };
                let mut limit = self.cfg.max_bps;
                if let Some(c) = &mut self.ceiling {
                    if now_us.saturating_sub(c.last_congestion_us) >= P2P_CEILING_FORGET_US.max(2 * c.probe_every_us) {
                        self.ceiling = None;
                    } else {
                        if now_us.saturating_sub(c.last_move_us) >= c.probe_every_us && self.bitrate_bps >= c.bps {
                            c.bps = (c.bps as f64 * CEILING_PROBE_FACTOR) as u64;
                            c.last_move_us = now_us;
                        }
                        limit = limit.min(c.bps);
                    }
                }
                // a schermo quasi fermo non si sale oltre quello che il collegamento ha dimostrato di consegnare (e,
                // finché non ha dimostrato nulla, oltre il bitrate di partenza)
                let shown = self.proven_bps().map_or(0, |p| (p as f64 / overhead * APP_LIMITED_HEADROOM) as u64);
                limit = limit.min(shown.max(self.cfg.start_bps).max(self.bitrate_bps));
                self.bitrate_bps = next.min(limit).max(self.bitrate_bps.min(limit));
                if self.bitrate_bps >= self.cfg.max_bps {
                    self.phase = Phase::Steady;
                }
            }
            Verdict::Hold => {}
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Una finestra di statistiche da 200 ms: frame ok/persi, coda, velocità con cui il collegamento ha consegnato.
    struct Feeder {
        t: u64,
        ok: u32,
        lost: u32,
        bytes: u32,
    }
    impl Feeder {
        fn new() -> Self {
            Feeder { t: 0, ok: 0, lost: 0, bytes: 0 }
        }
        fn feed(&mut self, c: &mut RateController, d_ok: u32, d_lost: u32, queue_us: u32, rx_bps: u64) -> Verdict {
            self.t += 200_000;
            self.ok += d_ok;
            self.lost += d_lost;
            self.bytes = self.bytes.wrapping_add((rx_bps / 8 / 5) as u32);
            let s = Stats {
                rx_bytes: self.bytes,
                frames_ok: self.ok,
                frames_lost: self.lost,
                frames_fec: 0,
                queue_delay_us: queue_us,
                rtt_us: 20_000,
            };
            c.on_stats(self.t, &s)
        }
    }

    #[test]
    fn judge_ignores_loss_without_queue() {
        // Wi-Fi disturbato ma scarico: nemmeno perdite catastrofiche con coda bassa sono congestione
        for loss in [0.0, 0.05, 0.15, 0.25, 0.6, 0.95] {
            assert_eq!(judge(loss, Some(2_000)), Verdict::Fine, "perdita {loss}: con coda bassa si può anche salire");
        }
    }

    #[test]
    fn judge_flags_queue_with_loss_or_huge_queue() {
        assert_eq!(judge(0.05, Some(20_000)), Verdict::Congested);
        assert_eq!(judge(0.0, Some(20_000)), Verdict::Hold, "coda media senza perdite: si resta");
        assert_eq!(judge(0.0, Some(70_000)), Verdict::Congested, "coda altissima anche senza perdite");
        assert_eq!(judge(0.5, None), Verdict::HeavyLoss, "perdite catastrofiche senza misura della coda");
        assert_eq!(judge(0.5, Some(10_000)), Verdict::HeavyLoss, "perdite catastrofiche con coda a metà: buffer corto");
        assert_eq!(judge(0.5, Some(20_000)), Verdict::Congested, "con la coda alta è congestione vera");
        assert_eq!(judge(0.05, None), Verdict::Hold, "senza misura della coda e con perdite moderate non si sa");
        assert_eq!(judge(0.1, Some(10_000)), Verdict::Hold, "coda a metà e perdite moderate: si resta");
    }

    #[test]
    fn startup_climbs_then_congestion_drops_to_the_delivery_rate() {
        let mut c = RateController::new(RateConfig { start_bps: 4_000_000, min_bps: 1_000_000, max_bps: 30_000_000 });
        let mut f = Feeder::new();
        f.feed(&mut c, 24, 0, 1_000, 4_000_000); // la prima è solo di riferimento
        assert_eq!(c.phase(), Phase::Startup);
        for _ in 0..5 {
            let now_rate = c.bitrate_bps();
            f.feed(&mut c, 24, 0, 1_000, now_rate);
        }
        assert!(c.bitrate_bps() > 9_000_000, "in startup sale in fretta: {}", c.bitrate_bps());
        // il collegamento regge 8 Mbps: coda e perdite → scende in un colpo solo a poco meno di quella velocità
        let before = c.bitrate_bps();
        f.feed(&mut c, 12, 12, 30_000, 8_000_000);
        assert_eq!(c.last_verdict(), Verdict::Congested);
        assert_eq!(c.phase(), Phase::Steady);
        assert_eq!(c.decreases(), 1);
        let expected = (8_000_000.0 * RX_RATE_FACTOR) as u64;
        assert!(
            c.bitrate_bps() <= expected + 1 && c.bitrate_bps() > expected - 1_000,
            "{} → {}",
            before,
            c.bitrate_bps()
        );
        let tetto = c.ceiling_bps().expect("una congestione con la coda a dimostrarlo fissa un tetto");
        assert!(tetto >= c.bitrate_bps() && tetto < 8_000_000, "tetto {tetto}");
        // subito dopo (200 ms) non scende ancora
        let low = c.bitrate_bps();
        f.feed(&mut c, 12, 12, 30_000, 8_000_000);
        assert_eq!(c.decreases(), 1, "distanza minima tra due riduzioni");
        assert_eq!(c.bitrate_bps(), low);
        // coda svuotata: per 1 s dalla riduzione non sale, poi sì ma piano
        for _ in 0..3 {
            f.feed(&mut c, 24, 0, 500, low);
        }
        assert_eq!(c.bitrate_bps(), low, "per 1 s dopo la riduzione non sale");
        for _ in 0..5 {
            let now_rate = c.bitrate_bps();
            f.feed(&mut c, 24, 0, 500, now_rate);
        }
        assert!(
            c.bitrate_bps() >= low && c.bitrate_bps() <= tetto,
            "a regime non supera il tetto: {} → {} (tetto {})",
            low,
            c.bitrate_bps(),
            tetto
        );
    }

    #[test]
    fn a_second_congested_window_does_not_cut_below_the_delivery_rate() {
        // la coda si vede con ritardo: la finestra dopo la riduzione dice ancora «congestione», ma il collegamento
        // consegna ancora a 10 Mbps e il bitrate è già sotto: non si scende oltre
        let mut c = RateController::new(RateConfig { start_bps: 20_000_000, min_bps: 1_000_000, max_bps: 30_000_000 });
        let mut f = Feeder::new();
        f.feed(&mut c, 24, 0, 1_000, 20_000_000);
        f.feed(&mut c, 12, 12, 40_000, 10_000_000);
        let after_first = c.bitrate_bps();
        for _ in 0..6 {
            f.feed(&mut c, 12, 12, 40_000, 10_000_000);
        }
        assert!(
            c.bitrate_bps() >= (10_000_000.0 * RX_RATE_FACTOR) as u64 - 1,
            "non oltre la velocità di consegna: {} (prima {})",
            c.bitrate_bps(),
            after_first
        );
        assert!(c.decreases() <= 2);
    }

    #[test]
    fn bursty_loss_on_an_idle_link_does_not_lower_the_rate() {
        let mut c = RateController::new(RateConfig { start_bps: 20_000_000, min_bps: 2_000_000, max_bps: 20_000_000 });
        let mut f = Feeder::new();
        for i in 0..100 {
            // una finestra su due ha una raffica che costa 5 frame su 24, la coda resta bassa
            let d_lost = if i % 2 == 0 { 5 } else { 0 };
            f.feed(&mut c, 24 - d_lost, d_lost, 1_500, 18_000_000);
        }
        assert_eq!(c.bitrate_bps(), 20_000_000);
        assert_eq!(c.decreases(), 0);
    }

    #[test]
    fn unknown_queue_never_lets_the_rate_climb() {
        let mut c = RateController::new(RateConfig { start_bps: 4_000_000, min_bps: 1_000_000, max_bps: 20_000_000 });
        let mut f = Feeder::new();
        for _ in 0..20 {
            f.feed(&mut c, 24, 0, QUEUE_DELAY_UNKNOWN, 4_000_000);
        }
        assert_eq!(c.bitrate_bps(), 4_000_000, "senza misura della coda si resta fermi");
    }

    #[test]
    fn rate_stays_within_limits() {
        let mut c = RateController::new(RateConfig { start_bps: 3_000_000, min_bps: 2_000_000, max_bps: 5_000_000 });
        let mut f = Feeder::new();
        for _ in 0..50 {
            let now_rate = c.bitrate_bps();
            f.feed(&mut c, 24, 0, 500, now_rate);
        }
        assert_eq!(c.bitrate_bps(), 5_000_000);
        for _ in 0..50 {
            f.feed(&mut c, 5, 19, 80_000, 500_000);
        }
        assert_eq!(c.bitrate_bps(), 2_000_000);
    }

    #[test]
    fn heavy_loss_without_queue_evidence_lowers_the_rate_but_sets_no_ceiling() {
        let mut c = RateController::new(RateConfig { start_bps: 10_000_000, min_bps: 1_000_000, max_bps: 20_000_000 });
        let mut f = Feeder::new();
        f.feed(&mut c, 24, 0, QUEUE_DELAY_UNKNOWN, 10_000_000);
        f.feed(&mut c, 10, 14, QUEUE_DELAY_UNKNOWN, 3_000_000);
        assert_eq!(c.last_verdict(), Verdict::HeavyLoss);
        assert_eq!(
            c.bitrate_bps(),
            7_500_000,
            "un passo fisso, senza fidarsi della velocità di consegna (potrebbe essere una raffica)"
        );
        assert_eq!(c.ceiling_bps(), None, "e una raffica non diventa un tetto");
    }

    #[test]
    fn byte_counter_wraparound_is_harmless() {
        let mut c = RateController::new(RateConfig { start_bps: 10_000_000, min_bps: 1_000_000, max_bps: 20_000_000 });
        let mut f = Feeder::new();
        f.bytes = u32::MAX - 100_000;
        f.feed(&mut c, 24, 0, 1_000, 10_000_000);
        f.feed(&mut c, 24, 0, 1_000, 10_000_000); // qui il contatore dei byte avvolge
        let rate = c.last_rx_rate_bps().expect("misurata");
        assert!((9_500_000..=10_500_000).contains(&rate), "{rate}");
    }

    /// Modello a fluido: il collegamento regge fino a `capacity_bps` (parità compresa, +10%); il giudizio arriva con
    /// `lag` finestre di ritardo (la coda si accorge dell'eccesso dopo un po'). Restituisce (congestioni, bitrate medio
    /// nell'ultima metà).
    fn simulate(use_ceiling: bool, capacity_bps: u64, windows: usize, lag: usize) -> (u32, f64) {
        let mut c = RateController::new(RateConfig { start_bps: 4_000_000, min_bps: 1_000_000, max_bps: 30_000_000 });
        let mut f = Feeder::new();
        let mut history: Vec<u64> = vec![c.bitrate_bps(); lag + 1];
        let mut events = 0;
        let mut tail = Vec::new();
        for w in 0..windows {
            let seen = history[history.len() - 1 - lag];
            let offered = (seen as f64 * 1.1) as u64;
            let over = offered > capacity_bps;
            let (d_ok, d_lost, q, rx) = if over { (14, 10, 40_000, capacity_bps) } else { (24, 0, 1_000, offered) };
            let before = c.decreases();
            f.feed(&mut c, d_ok, d_lost, q, rx);
            if !use_ceiling {
                c.ceiling = None;
            }
            if c.decreases() > before {
                events += 1;
            }
            history.push(c.bitrate_bps());
            if w >= windows / 2 {
                tail.push(c.bitrate_bps() as f64);
            }
        }
        (events, tail.iter().sum::<f64>() / tail.len() as f64)
    }

    #[test]
    fn ceiling_cuts_the_number_of_overshoots_and_keeps_the_rate_near_capacity() {
        let capacity = 10_000_000;
        // 5 minuti di finestre da 200 ms, giudizio con 3 finestre di ritardo
        let (with, avg_with) = simulate(true, capacity, 1_500, 3);
        let (without, avg_without) = simulate(false, capacity, 1_500, 3);
        let usable = capacity as f64 / 1.1; // il bitrate video che entra nel collegamento con la parità
        eprintln!(
            "FLUID con tetto: {with} congestioni, {:.2} Mbps medi · senza: {without}, {:.2} Mbps (utile {:.2})",
            avg_with / 1e6,
            avg_without / 1e6,
            usable / 1e6
        );
        assert!(with * 2 < without, "con il tetto le congestioni calano a meno della metà: {with} contro {without}");
        assert!(with <= 40, "meno di una ogni 7 s in media: {with}");
        assert!(
            avg_with > 0.8 * usable && avg_with <= usable * 1.02,
            "bitrate medio vicino alla capacità utile: {:.2} Mbps su {:.2}",
            avg_with / 1e6,
            usable / 1e6
        );
        assert!(
            avg_without > 0.7 * usable,
            "controllo: anche senza tetto resta nei paraggi ({:.2} Mbps)",
            avg_without / 1e6
        );
    }

    #[test]
    fn ceiling_rises_when_capacity_grows() {
        // la capacità passa da 6 a 18 Mbps dopo un minuto: il tetto si rialza (a gradini, poi si dimentica) e il bitrate segue
        let mut c = RateController::new(RateConfig { start_bps: 4_000_000, min_bps: 1_000_000, max_bps: 30_000_000 });
        let mut f = Feeder::new();
        let mut history: Vec<u64> = vec![c.bitrate_bps(); 4];
        let (mut at_40s, mut before_change) = (0, Vec::new());
        let mut last_100s = Vec::new();
        for w in 0..1_500 {
            let capacity: u64 = if w < 300 { 6_000_000 } else { 18_000_000 };
            let offered = (history[history.len() - 4] as f64 * 1.1) as u64;
            let over = offered > capacity;
            let (d_ok, d_lost, q, rx) = if over { (14, 10, 40_000, capacity) } else { (24, 0, 1_000, offered) };
            f.feed(&mut c, d_ok, d_lost, q, rx);
            history.push(c.bitrate_bps());
            if (150..300).contains(&w) {
                before_change.push(c.bitrate_bps() as f64);
            }
            if w == 300 + 200 {
                at_40s = c.bitrate_bps();
            }
            if w >= 1_000 {
                last_100s.push(c.bitrate_bps() as f64);
            }
        }
        let avg_before = before_change.iter().sum::<f64>() / before_change.len() as f64;
        let avg_after = last_100s.iter().sum::<f64>() / last_100s.len() as f64;
        assert!(
            avg_before > 4_300_000.0 && avg_before < 5_600_000.0,
            "prima del cambio sta vicino ai 6/1,1 Mbps: {:.2}",
            avg_before / 1e6
        );
        assert!(at_40s as f64 > avg_before * 1.1, "dopo 40 s dal cambio è già salito: {:.1} Mbps", at_40s as f64 / 1e6);
        assert!(
            avg_after > 0.75 * 18_000_000.0 / 1.1,
            "a regime segue la nuova capacità: {:.1} Mbps di media",
            avg_after / 1e6
        );
    }

    #[test]
    fn send_stall_cuts_and_sets_a_ceiling() {
        let mut c = RateController::new(RateConfig { start_bps: 14_000_000, min_bps: 3_000_000, max_bps: 32_000_000 });
        assert_eq!(c.on_send_stall(1_000_000), Verdict::Congested);
        assert_eq!(c.bitrate_bps(), 11_900_000, "passo fisso e dolce, non la velocità di consegna");
        assert_eq!(c.ceiling_bps(), Some(13_300_000));
        assert_eq!(c.phase(), Phase::Steady);
        // un secondo stallo subito dopo non taglia di nuovo (la coda ha bisogno di tempo per svuotarsi)
        c.on_send_stall(1_100_000);
        assert_eq!(c.bitrate_bps(), 11_900_000);
        // uno stallo più tardi taglia ancora e allontana la sonda
        c.on_send_stall(1_500_000);
        assert_eq!(c.bitrate_bps(), 10_115_000);
        assert_eq!(c.decreases(), 2);
    }

    #[test]
    fn send_stall_ignores_a_delivery_rate_measured_during_the_stall() {
        let mut c = RateController::new(RateConfig { start_bps: 12_000_000, min_bps: 3_000_000, max_bps: 32_000_000 });
        let mut f = Feeder::new();
        f.feed(&mut c, 12, 0, 2_000, 12_000_000);
        f.feed(&mut c, 12, 0, 2_000, 200_000); // finestra di stallo: quasi niente consegnato
        let before = c.bitrate_bps();
        c.on_send_stall(f.t + 1);
        assert_eq!(c.bitrate_bps(), (before as f64 * STALL_DECREASE_FACTOR) as u64);
        assert_eq!(c.last_rx_rate_bps(), Some(200_000), "la misura resta per le statistiche");
    }

    #[test]
    fn max_can_be_lowered_and_raised_within_the_initial_limit() {
        let mut c = RateController::new(RateConfig { start_bps: 30_000_000, min_bps: 3_000_000, max_bps: 32_000_000 });
        c.set_max_bps(15_000_000);
        assert_eq!(c.max_bps(), 15_000_000);
        assert_eq!(c.bitrate_bps(), 15_000_000);
        let mut f = Feeder::new();
        for _ in 0..50 {
            f.feed(&mut c, 12, 0, 1_000, 40_000_000);
        }
        assert_eq!(c.bitrate_bps(), 15_000_000, "non supera il nuovo massimo");
        c.set_max_bps(100_000_000);
        assert_eq!(c.max_bps(), 32_000_000, "mai oltre il massimo iniziale");
        c.set_max_bps(1);
        assert_eq!(c.max_bps(), 3_000_000, "mai sotto il minimo");
    }

    /// Come `Feeder`, ma l'host dice anche quanto ha spedito (dalla 1.6.2): ogni 200 ms `sent_bps` spediti e `rx_bps`
    /// consegnati, 6 frame.
    struct PacedFeeder {
        t: u64,
        ok: u32,
        rx: u32,
        sent: u64,
    }
    impl PacedFeeder {
        fn new() -> Self {
            PacedFeeder { t: 0, ok: 0, rx: 0, sent: 0 }
        }
        fn feed(&mut self, c: &mut RateController, queue_us: u32, sent_bps: u64, rx_bps: u64) -> Verdict {
            for k in 1..=4 {
                // invii distribuiti nella finestra
                c.note_sent(self.t + k * 50_000, self.sent + sent_bps / 8 / 20 * k);
            }
            self.t += 200_000;
            self.sent += sent_bps / 8 / 5;
            self.ok += 6;
            self.rx = self.rx.wrapping_add((rx_bps / 8 / 5) as u32);
            let s = Stats {
                rx_bytes: self.rx,
                frames_ok: self.ok,
                frames_lost: 0,
                frames_fec: 0,
                queue_delay_us: queue_us,
                rtt_us: 20_000,
            };
            c.on_stats(self.t, &s)
        }
    }

    fn paced(start: u64) -> RateController {
        let mut c = RateController::new(RateConfig { start_bps: start, min_bps: 1_000_000, max_bps: 20_000_000 });
        c.phase = Phase::Steady;
        c.set_jitter_tolerant(true);
        c
    }

    /// Come `PacedFeeder::feed`, ma con le perdite di frame della finestra.
    fn feed_lossy(
        f: &mut PacedFeeder,
        c: &mut RateController,
        queue_us: u32,
        sent_bps: u64,
        rx_bps: u64,
        lost: u32,
    ) -> Verdict {
        for k in 1..=4 {
            c.note_sent(f.t + k * 50_000, f.sent + sent_bps / 8 / 20 * k);
        }
        f.t += 200_000;
        f.sent += sent_bps / 8 / 5;
        f.ok += 6;
        f.rx = f.rx.wrapping_add((rx_bps / 8 / 5) as u32);
        let s = Stats {
            rx_bytes: f.rx,
            frames_ok: f.ok,
            frames_lost: lost,
            frames_fec: 0,
            queue_delay_us: queue_us,
            rtt_us: 60_000,
        };
        c.on_stats(f.t, &s)
    }

    /// LAN, 10/12: consegna al passo a ~9,4 Mbit/s, poi una statistica con la coda alta proprio mentre l'encoder era
    /// trattenuto (negli ultimi 200 ms non è partito quasi nulla). Prima il taglio usava solo quei 200 ms e dimezzava
    /// il bitrate (8,8 → 4,4, e la qualità scendeva a 720p); ora usa anche la consegna di tutta la finestra.
    #[test]
    fn a_lan_cut_during_a_hold_does_not_halve_the_rate() {
        let mut c = RateController::new(RateConfig { start_bps: 8_800_000, min_bps: 3_000_000, max_bps: 32_000_000 });
        c.phase = Phase::Steady;
        let mut f = PacedFeeder::new();
        for _ in 0..10 {
            f.feed(&mut c, 20_000, 9_400_000, 9_400_000);
        }
        let before = c.bitrate_bps();
        c.note_hold(f.t);
        let v = f.feed(&mut c, 70_000, 600_000, 500_000);
        assert_eq!(v, Verdict::Congested, "coda alta in LAN: congestione come prima");
        assert_eq!(c.decreases(), 1);
        assert!(
            c.bitrate_bps() as f64 >= before as f64 * 0.75,
            "taglio alla consegna della finestra, non alla metà: {} → {}",
            before,
            c.bitrate_bps()
        );
    }

    /// LAN con una congestione vera che dura: si scende lo stesso fino alla capacità, un passo dopo l'altro.
    #[test]
    fn a_lasting_lan_congestion_still_reaches_the_capacity() {
        let mut c = RateController::new(RateConfig { start_bps: 14_000_000, min_bps: 3_000_000, max_bps: 32_000_000 });
        c.phase = Phase::Steady;
        let mut f = PacedFeeder::new();
        for _ in 0..30 {
            let sent = c.bitrate_bps() * 115 / 100;
            f.feed(&mut c, 90_000, sent, sent.min(6_000_000));
        }
        assert!(c.bitrate_bps() <= 6_000_000, "scende sotto la capacità di 6 Mbit/s: {}", c.bitrate_bps());
        assert!(c.bitrate_bps() >= 3_500_000, "ma non al minimo: {}", c.bitrate_bps());
    }

    #[test]
    fn jitter_alarms_with_delivery_at_pace_do_not_cut() {
        // 5G: la coda salta oltre 60 ms una statistica ogni tanto, ma il collegamento consegna tutto
        let mut c = paced(8_000_000);
        let mut f = PacedFeeder::new();
        for i in 0..80 {
            let q = if i % 4 == 0 { 90_000 } else { 20_000 };
            f.feed(&mut c, q, 9_200_000, 9_200_000);
        }
        assert_eq!(c.decreases(), 0);
        assert!(c.cut_counters().spared >= 10, "allarmi ignorati: {:?}", c.cut_counters());
        assert!(c.bitrate_bps() > 8_000_000, "con la consegna al passo si sale: {}", c.bitrate_bps());
    }

    #[test]
    fn a_still_screen_does_not_drag_the_rate_to_the_minimum() {
        // schermo fermo: l'encoder non produce nulla, la coda (jitter) a tratti è alta. Prima: bitrate al minimo
        let mut c = paced(10_000_000);
        let mut f = PacedFeeder::new();
        for _ in 0..10 {
            f.feed(&mut c, 5_000, 11_500_000, 11_500_000);
        }
        for i in 0..50 {
            let q = if i % 2 == 0 { 80_000 } else { 30_000 };
            f.feed(&mut c, q, 50_000, 40_000);
        }
        assert!(c.bitrate_bps() >= 10_000_000, "bitrate {}", c.bitrate_bps());
        assert_eq!(c.decreases(), 0);
    }

    #[test]
    fn with_a_light_load_the_rate_still_climbs_but_not_beyond_what_was_shown() {
        // 1.6.3 su 5G: per salire con la coda del jitter bisognava spedire almeno metà dell'obiettivo, e lo schermo di un
        // telefono quasi mai lo fa. Ora si sale, ma fino a una volta e mezza la consegna dimostrata
        let mut c = paced(3_000_000);
        let mut f = PacedFeeder::new();
        for _ in 0..150 {
            f.feed(&mut c, 22_000, 1_500_000, 1_500_000);
        }
        let shown = 1_500_000.0 / DEFAULT_OVERHEAD * APP_LIMITED_HEADROOM;
        assert!(c.bitrate_bps() >= 3_000_000, "non scende: {}", c.bitrate_bps());
        assert!(
            (c.bitrate_bps() as f64) <= shown.max(3_000_000.0) * 1.05,
            "non oltre quanto il collegamento ha dimostrato: {} (dimostrato {:.0})",
            c.bitrate_bps(),
            shown
        );
        // lo schermo si muove: la consegna cresce e il bitrate la segue
        for _ in 0..100 {
            let wire = (c.bitrate_bps() as f64 * DEFAULT_OVERHEAD) as u64;
            f.feed(&mut c, 22_000, wire, wire);
        }
        assert!(c.bitrate_bps() > 8_000_000, "sale con il traffico vero: {}", c.bitrate_bps());
        assert_eq!(c.decreases(), 0);
    }

    #[test]
    fn a_link_that_delivers_half_of_what_is_sent_is_congestion() {
        let mut c = paced(10_000_000);
        let mut f = PacedFeeder::new();
        for _ in 0..20 {
            f.feed(&mut c, 5_000, 11_500_000, 11_500_000);
        }
        let mut v = Verdict::Hold;
        for _ in 0..30 {
            v = f.feed(&mut c, 80_000, 11_500_000, 5_750_000);
            if v == Verdict::Congested {
                break;
            }
        }
        assert_eq!(v, Verdict::Congested);
        assert_eq!(c.cut_counters().congestion, 1);
        // si scende verso la capacità misurata sulla finestra lunga (al massimo al 60% in un colpo)
        assert!((6_000_000..=9_000_000).contains(&c.bitrate_bps()), "bitrate {}", c.bitrate_bps());
        // e continuando così si arriva vicino alla capacità vera (5 Mbit/s di encoder), non sotto
        for _ in 0..60 {
            let sent = (c.bitrate_bps() as f64 * DEFAULT_OVERHEAD) as u64;
            f.feed(&mut c, 80_000, sent, sent.min(5_750_000));
        }
        assert!((4_000_000..=5_500_000).contains(&c.bitrate_bps()), "bitrate {}", c.bitrate_bps());
    }

    #[test]
    fn a_radio_stall_is_not_congestion() {
        let mut c = paced(10_000_000);
        let mut f = PacedFeeder::new();
        for _ in 0..20 {
            f.feed(&mut c, 5_000, 11_500_000, 11_500_000);
        }
        // 600 ms senza consegne, coda alle stelle, poi l'arretrato arriva tutto insieme
        for _ in 0..3 {
            f.feed(&mut c, 400_000, 11_500_000, 0);
        }
        f.feed(&mut c, 300_000, 11_500_000, 46_000_000);
        for _ in 0..10 {
            f.feed(&mut c, 20_000, 11_500_000, 11_500_000);
        }
        assert_eq!(c.decreases(), 0, "bitrate {}", c.bitrate_bps());
    }

    /// 5G in auto: il ritardo sale da solo e resta alto, la consegna è al passo. Una riduzione di prova, che non fa
    /// scendere la coda, e basta: niente discesa a raffica (fino alla 1.7.1 si arrivava a 1 Mbit/s).
    #[test]
    fn a_delay_that_a_cut_does_not_lower_is_cut_only_once() {
        let mut c = paced(10_000_000);
        let mut f = PacedFeeder::new();
        for _ in 0..20 {
            f.feed(&mut c, 5_000, 11_500_000, 11_500_000);
        }
        let before = c.bitrate_bps();
        for _ in 0..100 {
            f.feed(&mut c, 250_000, 11_500_000, 11_400_000);
        }
        assert_eq!(c.decreases(), 1, "20 s di ritardo alto, una riduzione");
        assert!(c.bitrate_bps() as f64 >= before as f64 * 0.89, "{before} → {}", c.bitrate_bps());
        // passato l'episodio si risale subito, senza un tetto
        for _ in 0..40 {
            f.feed(&mut c, 5_000, 11_500_000, 11_500_000);
        }
        assert!(c.bitrate_bps() >= before, "{before} → {}", c.bitrate_bps());
    }

    /// Coda nostra in una rete con tanto buffer (prove del 13 e 14/12: oltre un secondo): la riduzione la fa calare, quindi
    /// si continua a scendere.
    #[test]
    fn a_queue_that_a_cut_lowers_is_ours_and_is_cut_again() {
        let mut c = paced(10_000_000);
        let mut f = PacedFeeder::new();
        for _ in 0..20 {
            f.feed(&mut c, 5_000, 11_500_000, 11_500_000);
        }
        for i in 0..40u32 {
            f.feed(&mut c, 600_000 - i * 12_000, 11_500_000, 11_400_000);
        }
        assert!(c.decreases() >= 2, "riduzioni {}", c.decreases());
    }

    #[test]
    fn a_queue_that_stays_huge_is_congestion_even_at_pace() {
        // poco oltre la capacità: si consegna quasi tutto, ma la coda cresce e resta enorme
        let mut c = paced(10_000_000);
        let mut f = PacedFeeder::new();
        for _ in 0..20 {
            f.feed(&mut c, 5_000, 11_500_000, 11_500_000);
        }
        let mut cut_after = None;
        let before = c.bitrate_bps();
        for i in 0..20 {
            if f.feed(&mut c, 150_000, 11_500_000, 11_200_000) == Verdict::Congested {
                cut_after = Some(i + 1);
                break;
            }
        }
        let n = cut_after.expect("taglio");
        assert!((P2P_OVERLOAD_WINDOWS as usize..=P2P_OVERLOAD_WINDOWS as usize + 1).contains(&n), "dopo {n}");
        assert!(c.bitrate_bps() < before);
        // una coda alta ma sotto la soglia del sovraccarico, con la consegna al passo, non taglia
        let mut c = paced(10_000_000);
        let mut f = PacedFeeder::new();
        for _ in 0..60 {
            f.feed(&mut c, 90_000, 11_500_000, 11_400_000);
        }
        assert_eq!(c.decreases(), 0);
    }

    #[test]
    fn short_delivery_dips_on_5g_are_not_congestion() {
        // il 5G consegna a strappi: su 1,5 s il consegnato oscilla fra 65% e 160%, ma su 4 s è al passo
        let mut c = paced(8_000_000);
        let mut f = PacedFeeder::new();
        for i in 0..150 {
            let rx = match i % 10 {
                0..=4 => 6_000_000,
                _ => 12_400_000,
            };
            f.feed(&mut c, 40_000, 9_200_000, rx);
        }
        assert_eq!(c.decreases(), 0, "tagli {:?}", c.cut_counters());
    }

    #[test]
    fn loss_with_delivery_behind_is_congestion_but_scattered_loss_is_not() {
        let mut c = paced(8_000_000);
        let mut f = PacedFeeder::new();
        let mut lost = 0;
        for _ in 0..40 {
            lost += 1;
            feed_lossy(&mut f, &mut c, 20_000, 9_200_000, 9_100_000, lost);
        }
        assert_eq!(c.decreases(), 0, "perdite sparse con la consegna al passo: {:?}", c.cut_counters());
        for _ in 0..30 {
            lost += 1;
            feed_lossy(&mut f, &mut c, 20_000, 9_200_000, 6_000_000, lost);
        }
        assert!(c.decreases() >= 1, "consegna indietro e perdite: congestione");
    }

    #[test]
    fn without_sent_bytes_the_old_rules_apply() {
        // un host che non chiama `note_sent` (o una versione vecchia del banco) si comporta come prima
        assert_eq!(judge_paced(0.0, Some(70_000), None, 5_000_000, false), Verdict::Congested);
        assert_eq!(judge_paced(0.0, Some(20_000), None, 5_000_000, false), Verdict::Hold);
        let p = Pace { sent_bps: 5_000_000, rx_bps: 5_000_000, silence: false };
        // LAN e relay: la coda alta resta congestione (salvo schermo fermo e blocchi), niente salita con il jitter
        assert_eq!(judge_paced(0.0, Some(70_000), Some(p), 5_000_000, false), Verdict::Congested);
        assert_eq!(judge_paced(0.0, Some(20_000), Some(p), 5_000_000, false), Verdict::Hold);
        assert_eq!(judge_paced(0.0, Some(5_000), Some(p), 5_000_000, false), Verdict::Fine);
        let still = Pace { sent_bps: 100_000, rx_bps: 0, silence: false };
        assert_eq!(judge_paced(0.0, Some(70_000), Some(still), 5_000_000, false), Verdict::Hold);
        let stall = Pace { silence: true, ..p };
        assert_eq!(judge_paced(0.0, Some(70_000), Some(stall), 5_000_000, false), Verdict::Hold);
    }

    #[test]
    fn judge_p2p_rules() {
        let at_pace = Pace { sent_bps: 5_000_000, rx_bps: 5_000_000, silence: false };
        let behind = Pace { rx_bps: 3_500_000, ..at_pace };
        // senza misura della coda ci si fida solo di perdite catastrofiche
        assert_eq!(judge_p2p(0.5, None, Some(at_pace), 1.0, false, false), Verdict::HeavyLoss);
        assert_eq!(judge_p2p(0.05, None, Some(at_pace), 1.0, false, false), Verdict::Hold);
        // al passo: si sale anche con 30 ms di jitter, non con una coda oltre la soglia di salita
        assert_eq!(judge_p2p(0.0, Some(30_000), Some(at_pace), 1.0, false, false), Verdict::Fine);
        assert_eq!(judge_p2p(0.0, Some(90_000), Some(at_pace), 1.0, false, false), Verdict::Hold);
        // indietro: serve anche un segno di coda (ritardo, encoder trattenuto o perdite)
        assert_eq!(judge_p2p(0.0, Some(20_000), Some(behind), 1.0, false, false), Verdict::Hold);
        assert_eq!(judge_p2p(0.0, Some(50_000), Some(behind), 1.0, false, false), Verdict::Congested);
        assert_eq!(judge_p2p(0.0, Some(20_000), Some(behind), 1.0, true, false), Verdict::Congested);
        assert_eq!(judge_p2p(0.05, Some(20_000), Some(behind), 1.0, false, false), Verdict::Congested);
        // con poco traffico o un blocco non si giudica
        assert_eq!(judge_p2p(0.0, Some(50_000), Some(behind), 0.2, false, false), Verdict::Hold);
        let stall = Pace { silence: true, ..behind };
        assert_eq!(judge_p2p(0.0, Some(300_000), Some(stall), 1.0, false, true), Verdict::Hold);
        // coda enorme che dura: si scende anche al passo
        assert_eq!(judge_p2p(0.0, Some(150_000), Some(at_pace), 1.0, false, true), Verdict::Congested);
    }

    #[test]
    fn in_p2p_a_drain_with_delivery_at_pace_is_not_a_reason_to_cut() {
        let mut c = paced(4_000_000);
        let mut f = PacedFeeder::new();
        for _ in 0..10 {
            f.feed(&mut c, 20_000, 4_000_000, 4_000_000);
        }
        assert!(!c.drain_justified(), "consegna al passo: blocco della radio");
        assert_eq!(c.cut_counters().drain_spared, 1);
        for _ in 0..10 {
            f.feed(&mut c, 20_000, 4_000_000, 2_000_000);
        }
        assert!(c.drain_justified(), "consegna a metà: banda che manca");
        c.set_jitter_tolerant(false);
        assert!(c.drain_justified(), "in LAN e relay come prima");
    }

    #[test]
    fn transport_rate_follows_the_target_and_what_was_shown() {
        let mut c = paced(4_000_000);
        assert_eq!(
            c.transport_rate_bps(),
            (4_000_000.0 * DEFAULT_OVERHEAD * TRANSPORT_RATE_FACTOR) as u64,
            "prima di ogni misura: 2,5 volte l'obiettivo con parità e intestazioni"
        );
        let mut f = PacedFeeder::new();
        for _ in 0..20 {
            f.feed(&mut c, 20_000, 20_000_000, 20_000_000);
        }
        assert!(
            c.transport_rate_bps() >= 25_000_000,
            "almeno un quarto in più della consegna vista: {}",
            c.transport_rate_bps()
        );
        let tiny = paced(1_000_000);
        assert_eq!(
            tiny.transport_rate_bps(),
            TRANSPORT_MIN_RATE_BPS.max((1_000_000.0 * DEFAULT_OVERHEAD * 2.5) as u64)
        );
    }

    #[test]
    fn overhead_is_measured_from_encoded_and_sent_bytes() {
        let mut c = paced(4_000_000);
        assert_eq!(c.overhead(), DEFAULT_OVERHEAD);
        c.note_encoded(1_000_000);
        c.note_sent(1, 1_300_000);
        assert!((c.overhead() - 1.3).abs() < 1e-9);
        c.note_sent(2, 5_000_000);
        assert_eq!(c.overhead(), 2.0, "mai oltre 2");
    }

    #[test]
    fn a_keyframe_bigger_than_the_queue_lowers_the_rate_at_once() {
        let mut c = paced(19_500_000);
        // keyframe da 487 KB con una coda da 410 KB: si scende finché un keyframe ne occupa al massimo il 60%
        assert!(c.on_oversized_keyframe(1_000_000, 487_000, 410_000));
        let expected = (19_500_000.0 * 410_000.0 * KEY_QUEUE_SHARE / 487_000.0) as u64;
        assert_eq!(c.bitrate_bps(), expected);
        assert_eq!(c.ceiling_bps(), Some(expected));
        // un keyframe che ci sta non cambia nulla
        assert!(!c.on_oversized_keyframe(2_000_000, 200_000, 410_000));
    }
}
