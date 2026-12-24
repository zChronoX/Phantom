# Handoff

Scritto: 2026-11-20; aggiornato il 2026-11-24 con la **v1.5.0** (frammenti che seguono la MTU, stalli assorbiti dalla coda, qualità stabile con backoff delle risalite, parità adattiva, ritorno in LAN, diagnosi in un tocco, HUD compatta, silenzio e video in pausa in background, avvio automatico dell'host, limiti di QP, README). Roadmap completa nel documento di progetto «claude/PHANTOM-HANDOFF-ROADMAP.md».
Branch: main - base `0861370` (v1.7.1, commit e tag dell'utente) + v1.7.2 consegnata come diff (vedi «Uncommitted changes»). I commit li fa l'utente: si consegna un `.diff` e un messaggio di commit, niente `format-patch`.
Cartella sul PC: `C:\Users\Giovanni\Documents\Progetti personali\Phantom\Phantom` (spostata dall'utente).
Archivio locale: `archive/f0-avsamplebuffer` - commit 04361a0

## Esito dei test 1.7.1 (11–23/12) e risposta della 1.7.2 (24/12)

Sette diagnosi, tutte in P2P diretto (casa, 5G fermo, auto con e senza CarPlay). Tabella e dettagli nella roadmap del
progetto. Cause trovate e risposta:
- **Keyframe doppi**: nel log al minuto «periodici» ≈ 1 + numero delle richieste (171 minuti). L'app interrogava
  `wants_keyframe` a ogni datagramma e ripeteva la richiesta all'encoder; l'ultima restava in sospeso e produceva un
  secondo IDR. → `Host::take_keyframe_request` (una volta sola, di nuovo dopo `KEY_REASK_US`), `note_encoder_restart(now)`
  (l'encoder nuovo comincia da solo da un IDR, `KEY_RESTART_WAIT_US`), `key_already_on_its_way` (richiesta incrociata con
  il keyframe). `wants_keyframe` resta come stato, senza effetti.
- **Riduzioni con la consegna al passo**: la regola `P2P_OVERLOAD_US` (120 ms per 1 s) scattava per il RTT del 5G in auto.
  → `DelaySpike`/`on_delay_spike` in `rate.rs`: con consegnato ≥ 95%, senza perdite né encoder trattenuto, una riduzione di
  prova del 10% senza tetto; si continua (come congestione normale) solo se la coda scende al 70%; un episodio ogni 10 s
  almeno. Le prove di rete del 13 e 14/12 mostrano code vere di oltre 1 s nella rete mobile: per questo la prova serve.
- **Encoder a 35 fps / 88 ms** (22 finestre su 25 il 23/12), uguale a 864p e 720p: un tetto a 720p non serve, e infatti
  non c'è. Ipotesi: contesa della GPU con il gioco, o clock basso. → contesto EGL a priorità alta, `KEY_OPERATING_RATE` =
  2 × fps (primo tentativo, con ripiego), `core/EncoderDepth.kt` (2–5 immagini in lavorazione, decise a prove). **Non
  verificabile nel container**: lo dicono le righe «Encoder (ultimi 30 s)» con «attesa media prima dell'encoder».
- **Audio**: 1397 risincronizzazioni il 16/12 (in due ore, compreso il background) con il ritardo fermo a 80–110 ms:
  `AudioJitter` cresceva solo per i ritardatari, mai restando a secco. → `note_starved`, `settle_us`, `relax_after_us`,
  profilo `JitterConfig::mobile` (`AudioJitterBuffer::new_mobile`) in P2P.
- **Indirizzo LAN**: due campi in coda a `HostReport` (`lan_ipv4`, `lan_port`), `HostFormatHelpers.lanIpv4ForClient`;
  sull'iPhone `noteHostLanAddress` aggiorna candidati, ritorno in LAN e dispositivo salvato (notifica
  `phantomHostLanAddress`).
- **Banco**: scenario `cellular_drive` («5g-auto»), tracce sature senza perdite casuali e con la coda misurata
  (`SATURATED_MS`), `PHANTOM_ONLY=1` per un report breve. 5G in auto 3,0 → 10,7 Mbit/s; traccia 5G del 13/12 8,1 → 9,4
  (latenza p95 273 → 365 ms); traccia in auto del 14/12 1,8 → 2,0; altri scenari invariati.

## Esito dei test 1.7.0 (10/12, a casa) e risposta della 1.7.1 (10/12)

Due diagnosi del 10/12, entrambe a casa e con la prova di rete: LAN la mattina, P2P diretto con l'iPhone su 5G la
sera. Niente auto, niente CarPlay. Impressione dell'utente: LAN istantanea e molto fluida, 5G «molto più fluido di
prima», nessun tocco perso.
- **GPU**: partita in entrambe («Encoder alimentato dalla GPU…»), nessun ripiego, nessun errore EGL.
- **5G (6,5 min di video)**: bitrate mediano 14,8 Mbit/s (il tetto utile di 864×1920@60), minimo 8,1; 0 svuotamenti;
  10 tagli lievi; encoder trattenuto 221 volte, 961 immagini non codificate (4,1%: sono tutti i «saltati» dell'HUD,
  nessun frame buttato). Keyframe ~20/min (1.6.3: ~55). Prova: 21,7 Mbit/s, 0,56% persi, nessun blocco.
- **LAN (11 min)**: bitrate mediano 14,6, ma un taglio da 8,8 a 4,4 Mbit/s (720p per 90 s) mentre il collegamento
  consegnava 9,4: il taglio di `apply` usava `last_rx_rate_bps`, la consegna degli ultimi 200 ms, quasi zero con
  l'encoder trattenuto. **HUD dopo la prova: codifica 463 ms, latenza 495 ms, encoder 39 fps**: con la GPU
  `KEY_MAX_FPS_TO_ENCODER` è tolto e `GlFramePump` non aspettava l'encoder, quindi le immagini si accodavano davanti a
  lui (stesso sintomo della 1.5.0).
- Keyframe ~17–20/min anche in LAN: 6/min sono gli I-frame periodici (ogni 10 s), il resto la diagnosi non lo separava.
- La fotografia dell'HUD nella diagnosi è presa dopo la prova di rete, con l'encoder appena ripartito: inutile per i
  criteri.
- Banco sulla traccia del 5G del 10/12: obiettivo medio 14,6 Mbit/s, come il telefono (14,8). È la prima volta che
  banco e realtà coincidono sul bitrate; sui keyframe no (banco 2/min, telefono ~20/min: il banco non ha gli I-frame
  periodici né le perdite del decoder dell'iPhone).

Risposta (**v1.7.1**):
- `GlFramePump`: un'immagine nuova parte solo con meno di `MAX_IN_FLIGHT` = 3 immagini in lavorazione nell'encoder
  (`onEncoded` chiamato dal ciclo di uscita dell'encoder; scadenza di sicurezza 250 ms); contatori
  `framesEncoderBusy`/`encoderResyncs`; riga «Encoder (ultimi 30 s): … fps, codifica media … ms (massima …), immagini in
  attesa dell'encoder …, al massimo N in lavorazione».
- `rate.rs` (LAN e relay): il taglio per congestione usa la consegna più alta fra gli ultimi 200 ms e la finestra del
  confronto (1,5 s). Test `a_lan_cut_during_a_hold_does_not_halve_the_rate` (senza la correzione: 8,8 → 4,4) e
  `a_lasting_lan_congestion_still_reaches_the_capacity`. Banco invariato (Wi-Fi 15,0, LAN stretta 9,4, relay 1,8).
- `VideoEncoder`: I-frame periodici ogni 60 s con l'intra-refresh (`KEYFRAME_INTERVAL_WITH_REFRESH_SEC`), 10 s senza.
- Keyframe per causa: `Host` tiene `key_cause` (avvio, client, host) accanto a `keyframe_wanted`; un keyframe senza
  richiesta in sospeso è «periodico». `Host::note_encoder_restart` (FFI `note_encoder_restart`, chiamata da Kotlin per
  ogni encoder nuovo). Contatori in `HostStats`/`HostCounters`; riga al minuto «Keyframe (ultimo minuto): …». Il client
  conta le proprie richieste per motivo (`key_after_loss`, `key_decoder`).
- `HostReport` (proto): sei campi in coda (`keyframes_periodic/client/host/restart`, `frames_encoder_busy`,
  `frames_held`), compatibile nei due sensi (test aggiornato).
- iPhone: `SessionSummary.swift` (solo Foundation, test in `ios/Tests/SessionSummaryTests.swift` dentro
  `run-tests.sh`) alimentato da `refreshSessionAndMetrics`; nella diagnosi la sezione «== Riepilogo della sessione
  (iPhone) ==» per collegamento e minuto per minuto, con la verifica dei criteri sui collegamenti P2P. Il criterio dei
  keyframe conta quelli dovuti alla rete (chiesti dall'iPhone o dall'host), non i periodici né quelli di avvio.

## Esito dei test 1.6.3 (09/12, a casa) e risposta della 1.7.0 (09/12)

Due diagnosi del 09/12, entrambe a casa: LAN (Wi-Fi) e P2P diretto con l'iPhone su 5G. Niente auto, niente CarPlay.
- **LAN**: prova di rete perfetta (24,0 Mbit/s consegnati, 0 persi, ritardo in più p95 4 ms). Video a 16 Mbit/s con
  latenza 89 ms, di cui **codifica 70 ms** (864×1920@60), e uno svuotamento ogni 1,5–3 minuti.
- **5G a casa**: la prova ha consegnato **22,6 Mbit/s** per 37 s (ritardo in più p50 27 / p95 100 ms, un blocco di
  1 s con circa 2670 pacchetti persi, buchi da 60 ms o più circa 13 volte al minuto). A 37 s gli arrivi si fermano per
  un **difetto della prova**: iroh cambia percorso, il percorso nuovo accetta datagrammi più piccoli e
  `run_net_probe` ignorava `DatagramTooLarge`. Il video nella stessa sessione restava a 1–3 Mbit/s con 3479 frame
  saltati e **1860 keyframe in circa 35 minuti**.
- **Banco sulla traccia** (con le perdite della traccia e il jitter dell'uplink, aggiunti nella 1.7.0) con la 1.6.3:
  35 keyframe e 32 richieste di keyframe in 2 minuti, l'84% dei frame consegnati. La catena principale era: frammento
  perso → il client dà il frame per perso dopo 60 ms senza frammenti nuovi (meno di un RTT del 5G, quindi nessuna
  ritrasmissione arriva in tempo) → keyframe. Il bitrate sul banco resta più alto che sul telefono (9–13 contro
  1–3 Mbit/s): il banco non modella il BBR vero di `noq` né i cambi di percorso.

Risposta della 1.7.0 (decisa con l'utente l'08/12 e misurata sul banco con la traccia vera):
- **Ricevitore** (`phantom-video`): dopo una richiesta di ritrasmissione si aspetta la risposta (`recovery_us` = max(8
  ms, 1,5 RTT) + `RECOVERY_MARGIN_US`; età massima almeno `max_nacks` giri, al massimo `MAX_FRAME_WAIT_US` 900 ms).
  Sulla traccia: richieste di keyframe da 32 a 3–6, frame consegnati dall'84% al 94%.
- **Encoder alimentato dalla GPU** (Android, `GlFramePump`): display virtuale → `SurfaceTexture` → OpenGL ES 2 (shader
  OES) → superficie EGL dell'encoder (`EGL_RECORDABLE_ANDROID`, `eglPresentationTimeANDROID` con l'istante di cattura).
  Si disegna solo se `PhantomHost.encodeAllowed(conn, now, fresh)` lo consente (core: `Host::encode_allowed`, coda di
  invio oltre `HOLD_WINDOW_MS` = 150 ms di obiettivo, almeno 48 KB, ripresa sotto la metà) e non più spesso
  dell'fps dell'encoder; al via libera si disegna l'immagine più recente. Il primo via libera apre `RAMP_GRACE_US` di
  tolleranza (prima, in LAN, il primo secondo portava l'obiettivo da 12 a 6,6 Mbit/s). Con l'encoder trattenuto
  `plan_frame` non salta più frame per la coda lunga (solo dopo un trabocco del trasporto). Ripiego: se OpenGL non
  parte o si rompe → `stop_encoder_gate` e percorso di prima; l'encoder senza GPU si crea con `KEY_MAX_FPS_TO_ENCODER`,
  con la GPU no (`limitInputFps`). Interruttore «Encoder alimentato dalla GPU» (`gpuFeed`, `-Dphantom.gpuFeed`).
- **Controllo unico in P2P diretto** (`rate.rs`, `judge_p2p`, `apply_p2p`): finestra lunga di 4 s
  (`LONG_PACE_WINDOW_US`) per il confronto spedito/consegnato; si scende solo con consegnato < 85% (93% con perdite),
  carico ≥ 30% e un segno di coda (coda ≥ 35 ms, encoder trattenuto da meno di 2 s o perdite ≥ 4%), oppure con la
  coda ≥ 120 ms per 5 statistiche di fila; la discesa va a 0,9 × la capacità misurata (consegna / `overhead`, cioè
  spedito/codificato), al massimo al 60% in un colpo; tetto con sonde ogni 5–20 s, dimenticato dopo 45 s. Si sale
  (+2,5% a statistica) con coda < 35 ms e nessun segno contrario, fino a 1,5 × la consegna dimostrata
  (`proven_bps`: min(consegnato, spedito) su 2 s, massimo su 20 s) o al bitrate di partenza. LAN e relay come prima
  (`judge_paced` senza il ramo P2P), più: niente salite con l'encoder trattenuto da poco.
- **Encoder trattenuto come segno di banda che manca**: con l'encoder trattenuto lo spedito non supera mai il
  consegnato. Se nell'ultima finestra di 2 s l'encoder è stato trattenuto per ≥ 20% del tempo, fuori dalla
  tolleranza iniziale e senza un blocco della coda (`queue_stalled`), `RateController::on_encoder_overload` scende
  come per una congestione (al massimo una volta per finestra; contatore `CutCounters::held`).
- **Trasporto**: `RateController::transport_rate_bps` = max(2,5 × obiettivo × overhead, 1,25 × consegna dimostrata,
  2 Mbit/s) come minimo di ritmo e finestra (`set_ramp_floor`) in P2P sempre e in LAN quando l'encoder è trattenuto
  (rinnovato a ogni frame e a ogni via libera).
- **Prova di rete**: padding ricalcolato a ogni giro sul massimo del momento, numerati solo gli invii riusciti, contatore
  `net_probe_failed` (log), riga «Arrivi finiti a X s su 90 s» nel riassunto.
- **Banco**: `DeliveryOpportunities::loss_ppm` (perdite della traccia, quelle dei blocchi ridistribuite sugli
  intervalli vuoti), ritorno con il jitter dell'uplink ricavato dai ping (`DeliveryTrace::uplink_extra_ms`: p50 19 ms,
  p90 33 ms sulla traccia del 09/12), `Scenario::gated`, scenari `wifi`, `wifi-vecchio`, `lan-stretta` per
  `transport_timeline`, nuovi campi del report (persi, richieste di keyframe, quota di saltati). Traccia del 09/12 nel
  progetto: `claude/tracce/traccia-5g-casa-20261209.txt`.
- **LTR rimandato**: il banco mostra che le perdite costavano keyframe per il timeout del ricevitore, ora corretto; LTR
  richiede di verificare sul decoder di VideoToolbox frame che saltano riferimenti, cosa che qui non si può fare. Si
  rivaluta se i keyframe per perdite restano sopra il criterio nei test della 1.7.0.

Numeri del banco (1.7.0, media di 3 corse): traccia 5G del 09/12 12,5 Mbit/s, 8 keyframe e 6 richieste in 2 minuti
(1.6.3: 9,6, 35 e 32), 1,5% di saltati; Wi-Fi con powerline 15,0 Mbit/s, latenza p50 10 ms; con schermo da telefono
14,5 Mbit/s; LAN stretta (12 Mbit/s) 9,3 Mbit/s. La latenza p95 sul banco è più alta (traccia 234 ms contro 126):
prima i frame lenti si buttavano e non entravano nella statistica (84% consegnati), ora arrivano (94%).

Da fare nei test della 1.7.0: **in auto su 5G** (anche una prova di rete in movimento) e in LAN; righe «Encoder
alimentato dalla GPU…» e «Coda di invio piena…» nel log del Redmi; keyframe al minuto, saltati, bitrate e latenza
dell'HUD; se il video è strano (nero, capovolto, a scatti), spegnere l'interruttore GPU e riprovare per confronto.
Audio con CarPlay ancora da provare (1.6.3).

## Esito dei test 1.6.2 (07/12, in auto) e risposta della 1.6.3 (08/12)

Una diagnosi (07/12 sera): P2P su 5G in movimento (auto), ritorno a casa e uscita di nuovo.
- Latenza 72 ms (p95 100) contro 292/339 della 1.6.1. Ritorno in LAN funzionante: «LAN di nuovo raggiungibile
  (192.168.1.118:47800): passo dal P2P alla LAN», poi P2P uscendo e di nuovo LAN.
- Bitrate ancora 1,0–1,2 Mbit/s; svuotamenti 9,8–10,8/min, frame saltati 142–348/min, 1946 keyframe; righe con
  100–134 frame saltati in 5 s (blocchi di 3–4 s in auto). La riga «Bitrate ridotto dalle statistiche» (nuova nella
  1.6.2) ha dato il motivo: in tutto 86 tagli per svuotamento, 38 per coda, 6 per perdite; in 25 righe di taglio su 27
  il consegnato era l'85–125% dello spedito.
- Audio con CarPlay: 2–3 s udibili, poi ~30 s di silenzio.

Valutazione condivisa con l'utente: dalla 1.5.0 ogni versione ha tolto un meccanismo che teneva giù il bitrate e ne è
emerso un altro; il banco prometteva 16, 13, 11,5 Mbit/s e il 5G vero dava 1. Due cause strutturali: (1) a un blocco
della radio si reagisce buttando frame già codificati, quindi keyframe a ogni blocco, e cinque meccanismi (trasporto,
svuotamento, controllo del bitrate, qualità adattiva, parità) reagiscono allo stesso evento; (2) il banco usa reti
immaginate. Piano deciso: **1.6.3 «di misura»** (prova di rete, audio CarPlay, due correzioni ai tagli) e poi
**1.7.0 come punto di svolta**: encoder alimentato via GPU (SurfaceTexture → EGL → superficie dell'encoder) per non
codificare quando la rete è ferma invece di buttare frame codificati; LTR per le perdite vere; un solo controllo del
bitrate; tutto collaudato sulle tracce reali. Criteri «ci siamo» sul 5G in auto: frame saltati < 2%, meno di un
keyframe al minuto, bitrate mediano > 4 Mbit/s, latenza p95 < 150 ms, LAN invariata. PiP e altre funzioni slittano
alla 1.8.0.

Risposta della 1.6.3:
- **Prova di rete**: `ControlCommand::NetProbe` (16), `Message::Probe` (17, intestazione 26 B + riempimento),
  `caps::NET_PROBE`. L'host (core) mette il video in pausa per `NET_PROBE_DURATION_US` (90 s) e alla fine riparte da
  un keyframe; `PhantomHost::start_net_probe` (Kotlin lo chiama al comando) avvia un thread nativo che spedisce a
  `NET_PROBE_RATE_BPS` (24 Mbit/s) con `set_ramp_floor` al ritmo della prova, numerando solo i pacchetti spediti e
  aspettando se la coda di invio supera 96 KB (così i buchi sono perdite della rete). Il client (`probe::ProbeRecorder`)
  registra arrivi, perdite e ritardo relativo (arrivo − partenza rispetto al minimo, niente sincronia) e i RTT dei
  ping; `net_probe_report` dà riassunto + traccia «traccia v1» a intervalli di 10 ms («arrivati:ritardo[:persi]», «-»
  vuoto) + «rtt v1». iPhone: riga «Prova di rete (90 s, video in pausa)» sotto la griglia dell'HUD (la griglia a 3
  colonne resta piena), avanzamento nel testo del pulsante, diario all'avvio e alla fine, sezione «== Prova di rete
  ==» in fondo alla diagnosi. Log Android: «Prova di rete chiesta…», «Prova di rete in corso: video in pausa», «Prova di
  rete finita (N pacchetti spediti): video ripreso».
- **Banco**: `phantom-netsim::DeliveryOpportunities` (capacità per intervallo, coda FIFO, capacità non usata persa,
  traccia ripetuta); `probe::DeliveryTrace::parse` legge la diagnosi; `from_trace` nel banco (andata = traccia + metà
  del RTT minimo, ritorno = metà RTT + jitter 0–20 ms, contenuto da telefono). Uso:
  `PHANTOM_TRACE=diagnosi.txt PHANTOM_TIMELINE=1 PHANTOM_SCENARIO=traccia cargo test --release -p phantom-core --test
  e2e_transport transport_timeline -- --ignored --nocapture`, e il report la include. Test con traccia sintetica
  (12 Mbit/s, blocco di 1 s ogni 8 s): 8,9 Mbit/s, 535/588 frame.
- **Tagli**: `RateController::drain_justified` (P2P diretto: svuotamento taglia solo con consegnato < 85%, carico
  vero e niente silenzio; altrimenti `CutCounters::drain_spared`), `PERSISTENT_RATIO` 0,97 per la coda persistente in
  P2P diretto.
- **Audio CarPlay** (`AudioPlayer.swift`): con CarPlay/AirPlay niente correzione della velocità (cambiarla fa svuotare
  il renderer, documentazione Apple); osservatore di `AVSampleBufferAudioRendererWasFlushedAutomatically` → orologio
  fermo e risincronizzazione; ritardo dell'uscita (`AVAudioSession.outputLatency`) sommato alla posizione data al
  buffer e sottratto all'orologio alla risincronizzazione; osservatore dei cambi di uscita; diario «Uscita audio: …
  · ritardo N ms», «Audio svuotato dal sistema…».

Da fare nei test della 1.6.3: **2–3 prove di rete in auto** (anche una a casa via P2P e una ferma su 5G), poi la
diagnosi; audio in auto con CarPlay (righe «Uscita audio: … (CarPlay)» nel diario); bitrate su 5G e righe dei tagli
con «svuotamenti senza taglio».

## Esito dei test 1.6.1 (05–07/12) e risposta della 1.6.2 (07/12)

Tre diagnosi: 05/12 LAN (31 min), 06/12 con sessioni 5G del 05/12 sera e del 06/12 pomeriggio, 07/12 con 5G del 06/12
sera e del 07/12 mattina. Nessuna sessione a casa via P2P.
- LAN: come la 1.6.0 (864×1920, 11–15 Mbit/s, 0,8 svuotamenti/min, 10 frame saltati/min). Un blocco del Wi-Fi da 2,6 s
  alle 13:30 porta a 720p per 2 minuti. «encoder 0 fps · ricevuti 0 fps» nell'HUD a schermo fermo: normale (con
  l'input da Surface l'encoder non produce frame se nulla cambia).
- 5G (RTT 45–150 ms): bitrate 1,0–1,7 Mbit/s, 9–12 svuotamenti/min (solo ~25% «per blocco della rete»), 111–164
  frame saltati/min, latenza 292 ms (p95 339), 279 keyframe in ~10 min di primo piano. Come la 1.6.0 (1,0 Mbit/s,
  11 svuotamenti/min, 159 saltati/min). La 1.6.1 ha tolto le perdite (quasi tutte le righe «persi 0») e la finestra è
  67–121 KB (prima 5–35), ma il bitrate non sale. Ogni sessione parte a 10–14,6 Mbit/s per 5–30 s senza perdite e
  crolla a 1,0 in pochi secondi: la banda c'è.
- Diario dell'iPhone: «Ritorno in LAN non possibile: per questo dispositivo non c'è un indirizzo LAN salvato» a ogni
  sessione partita in 5G.
- Log Android: «congestioni 18446744073709551605» (contatore P2P che scende, sottrazione senza segno).

Cause trovate:
- **Controllo del bitrate** (`rate.rs`): coda ≥ 60 ms = congestione, con discesa alla velocità di consegna degli
  ultimi 200 ms (fino a metà per colpo, ogni 300 ms). Sul 5G il RTT oscilla di decine di ms da solo (HUD: «coda» 12–29
  ms a 1 Mbit/s); lo schermo del telefono è spesso fermo, l'encoder non produce frame e la velocità di consegna è
  quasi zero: un falso allarme → bitrate al minimo. Per risalire serve una coda < 8 ms, rara sul 5G; il tetto
  (velocità × 0,82) resta al minimo. Il banco non lo vedeva perché il suo encoder riempiva sempre il bitrate.
- **Ritorno in LAN** (`PairingModels.swift`): con l'iPhone solo su rete cellulare `EndpointCandidateSelector` toglieva
  del tutto la LAN, quindi la sessione non aveva un indirizzo da sondare.

Risposta della 1.6.2:
- `rate.rs`: `RateController::note_sent` (byte di payload consegnati al trasporto, `VideoSender::payload_sent`, stessa
  unità di `rx_bytes`), `Pace` (spedito sfasato di un RTT recente, consegnato, «silenzio» = intervallo fra due
  statistiche con < 10% consegnato), `judge_paced`. In P2P diretto (`set_jitter_tolerant`, impostato da
  `Host::plan_frame`): coda alta = congestione solo con consegna < 85% (93% con perdite) o coda alta per 3 statistiche
  di fila (600 ms), mai a schermo fermo (< 10% dell'obiettivo spedito) o con un silenzio; discesa alla consegna della
  finestra da 1,5 s; salita anche con coda < 35 ms se consegna ≥ 93% e spedito ≥ 50% dell'obiettivo. In LAN e relay
  la coda alta resta congestione (salvo schermo fermo e silenzio), discesa come prima, salita solo sotto 8 ms. Senza
  `note_sent` tutto come prima.
- `Host::on_drain_started` + `RateController::on_oversized_keyframe`: uno svuotamento entro 1,5 s da un keyframe più
  grande del 60% della soglia della coda (80% della capacità) abbassa subito il bitrate in proporzione e fissa un tetto
  (anche nel periodo di avvio). Sul banco evitava 10 svuotamenti in 3 s al ritorno dal background a 19,5 Mbit/s.
- Log: `PhantomHost::rate_cuts` (FFI) → riga «Bitrate ridotto dalle statistiche (ultimi 5 s): …» con tagli per coda,
  perdite e svuotamenti, allarmi ignorati e percentuale consegnata; `counterDelta` per i contatori P2P che scendono.
- iPhone: in 5G le LAN restano in fondo ai candidati (la sessione non le prova finché è solo su rete cellulare); al
  ritorno in LAN la riconnessione prova la LAN per prima.
- Banco: `cellular_dec` («5G reale (05–07/12)»: episodi di ritardo su andata e ritorno, jitter 0–50 ms sull'uplink e
  sulle conferme, `back_events`), `phone_content` (schermo fermo 40%, leggero 25%, in movimento 35%). Numeri (media
  di 3 seed, prima → dopo): 5G reale 1,6 → 11,5 Mbit/s, sopra 720p 5% → 67%; Wi-Fi con contenuto da telefono 7,3 →
  13,1; 5G (25/11) svuotamenti 18 → 4, keyframe 23 → 7, latenza p50 74 → 58 ms (bitrate 17,0 → 9,8: il tetto dei
  keyframe); relay lento p50 208 → 181 ms; LAN stretta invariata.
- Provato e scartato: sfasamento con il RTT di base (gli episodi di ritardo della radio sembravano banda mancante:
  5G reale 10,6); congestione anche con coda moderata e consegna in ritardo (5G reale 10,1, relay invariato); minimo
  di finestra P2P di almeno 250 ms di ritmo (5G reale 19,6 ma latenza p50 su 5G 67 → 96 ms, relay 221 → 306).
- Rimandato: LTR (P1.3). Con il bitrate che sale svuotamenti e keyframe dovrebbero calare molto; misurare prima
  l'effetto della 1.6.2, poi decidere se serve ancora.

Da verificare nei test della 1.6.2: su 5G bitrate sopra 5 Mbit/s per buona parte del tempo e 720p; righe «Bitrate
ridotto dalle statistiche» rare, con «allarmi della coda ignorati» > 0; meno keyframe; latenza su 5G (1.6.1: 292/339);
rientrando a casa in P2P la riga «LAN di nuovo raggiungibile … passo dal P2P alla LAN»; in LAN nessun peggioramento.

## Esito dei test 1.6.0 (30/11–02/12) e risposta della 1.6.1 (04/12)

Quattro diagnosi (30/11 LAN, 02/12 pomeriggio 5G, 02/12 sera 5G e poi casa via P2P, più una del 25/11 con la 1.5.0).
Le diagnosi non sono cumulative: diario dell'iPhone della sessione + coda del log del Redmi (buffer circolare).
- OK: ritorno dal background sempre con encoder nuovo, niente 0 fps; LAN 864×1920 per 4 h 23 min senza cambi,
  12–15 Mbit/s, latenza 79 ms (p95 99), codifica 56 ms (era 232; `vendor.qti-ext-enc-low-latency.enable` era già
  attivo, quindi è probabilmente il limite dell'encoder a quella risoluzione).
- LTR supportato da `c2.qti.hevc.encoder` (`vendor.qti-ext-enc-ltr-count.num-ltr-frames`, `ltr.mark-frame`,
  `ltr.use-frame`, `caps-ltr.max-count`): P1.3 è fattibile.
- 5G (02/12 pomeriggio): bitrate fermo a 1,0 Mbit/s per 35 minuti, latenza 322 ms, 304 keyframe; a casa via P2P
  (02/12 sera, RTT 11–17 ms): 1,7 Mbit/s medi contro 13,4 in LAN sulla stessa rete, finestra 5–35 KB contro ~750 KB.
- Causa principale trovata nel sorgente di `noq-proto` (`congestion/bbr3/mod.rs`, `LOSS_THRESH = 0.02`): BBR v3 mette
  un tetto alla finestra quando le perdite di un giro superano il 2% del traffico in volo; a bitrate basso un solo
  pacchetto perso basta, e il Wi-Fi del powerline (Redmi, sempre sul percorso) perde 4–6 pacchetti al secondo. Il BBR
  di quinn (LAN) non reagisce così. Il banco della 1.6.0 non lo modellava e prevedeva ~16 Mbit/s su 5G.
- Il ritorno in LAN la sera non è scattato; i tentativi non lasciavano traccia, motivo ignoto.

Risposta della 1.6.1:
- `send_frame_via` (FFI): in P2P minimo permanente del trasporto (`set_ramp_floor` a ogni frame, ritmo 2 × obiettivo,
  durata 2 s); `RampFloor::set` ha una finestra minima di 32 KB (`MIN_FLOOR_WINDOW`). In LAN resta il minimo temporaneo
  al ritorno dal background.
- `Host::queue_stalled` / `Host::on_queue_drain_cause`: campioni della coda a ogni frame (`plan_frame`), coda ferma per
  ≥ 250 ms negli ultimi 2 s = blocco del collegamento → in P2P lo svuotamento non taglia il bitrate;
  `Host::stall_drains` e nel log Android «(N per blocco della rete)». Sul banco non cambia i numeri (con il minimo gli
  svuotamenti sono pochi), ma evita i tagli quando i blocchi sono fitti.
- `fec.rs`: `MIN_HOLD_US` = 8 s prima di un cambio nella direzione opposta.
- `RemoteSession.swift`: diario del ritorno in LAN (indirizzo provato, errori, indirizzo mancante).
- Banco: `ModelSender` con `SenderConfig::loss_thresh` (Some(0.02) in P2P), scenari `cellular_lossy` e `home_p2p`,
  test `lossy_p2p_is_not_strangled_by_the_transport`. Senza minimo il banco riproduce i log (1,1 e 1,4 Mbit/s); con
  il minimo 13,3 e 19,8 Mbit/s, latenza p50 su 5G con perdite da 960 a 72 ms.
- Provato e scartato sul banco: coda P2P più lunga (800–1200 ms) e buffer P2P da 2 MiB: su 5G con perdite peggiora
  (fermo 31 s su 90 invece di 22, latenza p50 216 ms). Scartata anche la pausa dell'encoder al posto dello
  svuotamento: con l'input da Surface non è chiaro se alla ripresa l'encoder ha l'ultima immagine (rischio di schermo
  vecchio finché non cambia qualcosa), senza un guadagno misurabile sul banco.
- Tocchi: viaggiano come stato completo a 240 Hz e l'host li applica uno per uno nell'ordine di arrivo, senza scartare
  quelli vecchi: una perdita isolata non perde un tocco. Su 5G «tocchi persi» = tocchi arrivati in ritardo durante i
  blocchi e con il video in ritardo di 300 ms; nessuna modifica.

## v1.6.0: banco con il trasporto modellato e correzioni del 5G (25/11 sera)

- `phantom-netsim::transport::ModelSender`: coda dei datagrammi, finestra 2 × banda × RTT minimo, ritmo con guadagno
  (2,89 all'avvio, poi 1,25/0,9/1), stima della banda = massimo dei campioni in 5 s, campioni app-limited accettati
  solo se alzano la stima (come BBR): con solo audio la stima scade e la finestra torna a 4,8 KB, esattamente come
  nei log del 25/11. `set_floor` modella `RampFloor`.
- `phantom-core/tests/e2e_transport.rs`: scenari 5G (RTT ~65 ms, jitter 12 ms, 0,3% di perdite, blocchi da 400 ms
  ogni 6 s, 30 fps), 5G con due background da 20 s, relay lento (2,5 Mbit/s), Wi-Fi con powerline, LAN stretta.
  Report con `cargo test --release -p phantom-core --test e2e_transport -- --ignored --nocapture`; sequenza
  secondo per secondo con `PHANTOM_TIMELINE=1` e `PHANTOM_SCENARIO=relay|5g` su `transport_timeline`.
- Trovati col banco (non visibili nel vecchio `e2e_netsim`, che spedisce tutto subito):
  1. **Ritorno dal background**: stima del trasporto a 0,1–0,2 Mbit/s, coda da 480 KB, primo frame dopo ~5,5 s.
     Riempimento in background provato e scartato (raffiche app-limited: non tengono la stima e falsavano il
     controllo del bitrate). Soluzione: `RampFloor` (in `phantom-quic/src/floor.rs` per quinn e
     `phantom-p2p/src/floor.rs` per noq) = involucro attorno a BBR con minimo di finestra e ritmo (noq: anche
     `metrics().pacing_rate`), impostato da `send_frame_via` una volta per ritorno (`Host::resume_ramp`, rate = 1,25 ×
     obiettivo, fino alla fine di `RAMP_GRACE_US`). In pausa e nella tolleranza le statistiche del client vanno a
     `RateController::observe_stats` (niente tagli).
  2. **Ritrasmissioni inutili** (42% su 5G, 65% su relay lento): NACK dei frammenti in coda dopo 3 ms di silenzio.
     Ora `VideoReceiver::poll` chiede la coda solo se `overtaken` (arrivato un frammento originale di un frame più
     nuovo dopo l'ultimo di questo, o un pacchetto non video: `note_other`, chiamato da `Client::on_datagram`) dopo
     `nack_delay_us`, altrimenti dopo `MAX_TAIL_IDLE_US` = 60 ms.
  3. **Blocchi della radio**: `LINK_SILENCE_US` = 50 ms senza alcun pacchetto → niente NACK né scadenze; `idle_of` e
     `age_of` non contano l'ultimo silenzio.
  4. **Tolleranza all'apertura**: con la 1.5.1 su un relay lento il video restava fermo ~5 s; ora `ramp_until_us` si
     imposta solo alla ripresa dal background.
- Numeri del banco (media di 3 seed), prima → dopo: 5G con background, primo frame dopo il ritorno 5,5 → 0,3 s,
  saltati ~350 → ~145, obiettivo medio ~7–10 → ~13 Mbit/s; 5G a regime, ritrasmissioni 42% → 0–1%, obiettivo ~10 →
  ~16 Mbit/s; relay lento, ritrasmissioni 65% → 0%, svuotamenti 26 → 5, keyframe 27 → 7, video fermo 5,7 → 0,3 s.
- Vecchio banco `e2e_netsim`: `congested_link_converges_by_lowering_bitrate` ora usa la media di 8 seed (con il seed
  5 passava per caso: con altri crollava a 0 anche prima; media 0,53 → 0,62); `burst_loss_triggers_keyframe_recovery`
  soglia per seed 0,65 → 0,6 (seed 8: 0,78 → 0,63, media 0,84 → 0,81) perché senza ritmo d'invio né audio la nuova
  regola dei NACK aspetta il frame successivo. Scelta consapevole: il banco con il trasporto modellato è quello che
  somiglia all'app.
- `Host::plan_frame`/`frame_sent` (scarto alla sorgente spostato da `phantom-ffi` al core), `pacing::LinkKind`.
- Il controllo del bitrate basato sul ritardo (roadmap P1.1) non è stato toccato: sul banco il bitrate a regime è
  già alto, i problemi erano altrove. Da rivalutare con i log della 1.6.0.
- Android: `VideoEncoder.logRecoveryCapabilities` scrive una volta i parametri vendor con «ltr», «refresh», «qp»,
  «low-latency», «intra», «slice» (API 31+): servono per la roadmap P1.3.
- Da verificare nei test: ritorni dal background con video subito vivo anche su 5G; nell'HUD meno «keyframe» e più
  Mbit/s su 5G; nel log la riga «Parametri dell'encoder … per il recupero».

## Esito dei test 1.5.0 (25/11, Root, giro su 5G e poi LAN) e risposta della 1.5.1

- Funzionano: silenzio in background e audio al ritorno anche dopo pause lunghe; avvio automatico dopo il riavvio
  (Root); «QP 12–45» nel log; HUD «P2P · diretto»; backoff delle risalite («prossima salita dopo 120 s»), 4 cambi di
  risoluzione in 70 minuti di P2P; riepilogo orario dei pacchetti P2P illeggibili.
- **0 fps al ritorno** (screenshot: P2P diretto, encoder 0 fps, ricevuti 0): encoder sospeso senza frame in ingresso
  (telefono addormentato durante la pausa, o schermo fermo dopo `PARAMETER_KEY_SUSPEND`). → `onVideoResumed` (Root e
  Shizuku: `KEYCODE_WAKEUP`, poi `setPhysicalDisplayPower(false)` dopo 600 ms se «Schermo Off» era attivo,
  `RootDisplayPower.isTurnedOff()`) e `reconfigureRequested` (encoder e display virtuale nuovi) alla ripresa.
- **Codifica 232 ms in LAN** (864×1920, encoder 70 fps con 60 configurati): il display a 120 Hz riempiva l'encoder.
  → `KEY_MAX_FPS_TO_ENCODER` = fps dell'encoder (API 29+). Da verificare che «codifica» torni a ~40 ms; se no,
  sospettare i limiti di QP.
- **5G con bitrate fermo a 0,6 Mbit/s**: dopo ogni ritorno la finestra QUIC è di 5–40 KB (BBR ha visto solo l'audio)
  e il keyframe riempie la coda → svuotamento, 100–290 frame saltati, `on_send_stall` taglia; in regime 1–5
  svuotamenti ogni 5 s con coda spesso a 0 KB al campionamento (blocchi brevi della radio). → `Host::in_ramp` (3 s
  dopo apertura o ripresa: finestra 1200 ms e nessun taglio), `Host::on_queue_drain(now, forgiving)` (in P2P uno
  svuotamento isolato non taglia, due entro 20 s sì), finestra P2P diretto 500 ms (relay 250, via `link_stats`),
  minimo P2P 1 Mbit/s. La parità cambiava ogni pochi secondi → torna alla base solo con due `Loaded` di fila.
- Il simulatore `e2e_netsim` non modella la coda di invio dell'host né il controllo di congestione del trasporto:
  per questo non riproduce la trappola del 5G (provato con blocchi da 400 ms a 30 fps: il core da solo resta alto).
  È il primo lavoro della 1.6.0 (sezione 5 della roadmap). `run_fps` permette già prove a 30/60 fps.
- iPhone: timer di sessione adattivo (`adaptTickRate`: 4 ms con le dita, 10 ms senza, 50 ms in background; senza
  `.strict`), prima sempre 4 ms.

## Esito dei test 1.4.0 del 24/11 (giro con 5G e Wi-Fi) e aggiunte alla 1.5.0

- 5G/P2P: quasi sempre 540p 30 fps a 1,3–2,3 Mbit/s; le salite a 720p durano 5–60 s. Nessun «invio fallito» in tutta
  la giornata. LAN di sera (un'ora, Root): 21 cambi di risoluzione (10 salite a 1080p con ~14,9 Mbit/s stimati, il
  collegamento cede dopo 15–60 s); HUD iPhone con keyframe 1357, scartati 12665, saltati 2611, resync audio 404.
- 52 righe «Connessione P2P in arrivo fallita … authentication failed»: è `noq-proto` (`endpoint.rs`, accept) che
  non riesce a decifrare il pacchetto Initial (rovinato o non di Phantom). Innocuo → `logAcceptFailure`: una riga di
  spiegazione e poi un riepilogo all'ora.
- Audio udibile in background: voluto dalla 1.4.0 (l'audio tiene viva l'app), ma il video continuava ad arrivare e
  veniva scartato (fino a ~1 GB/h su 5G). Aggiunti: `ControlCommand::PauseVideo` (14) / `ResumeVideo` (15) con
  `caps::VIDEO_PAUSE`, gestiti dal core (`Host::video_paused(now)`, pausa valida `VIDEO_PAUSE_LEASE_US` = 3 s e
  rinnovata dall'iPhone ogni secondo in `onTick`; alla ripresa keyframe senza distanziamento); `send_frame_via` con
  `paused` non tocca coda né dropper; Kotlin sospende l'encoder (`PARAMETER_KEY_SUSPEND`) e non aggiorna la qualità
  in pausa. iPhone: opzione «Audio in background» (`UserDefaults` `backgroundAudio`, spenta di default) che muta il
  renderer in background (resta attivo per tenere viva la sessione) e lo riporta allo stato del tasto «Audio».
- `AdaptiveQuality`: backoff delle risalite fallite (discesa entro 2 min da una salita → attesa 2, 4, 8, max 10 min;
  5 min stabili azzerano), `nextClimbHoldMs()` nel log. Test `failedClimbsWaitLongerEachTime`,
  `stableClimbResetsTheBackoff`.
- Parità adattiva (`phantom_core::fec::AdaptiveFec`, `SessionConfig::adaptive_fec`): gruppo 10 → 5 (≥3% di frame
  danneggiati) → 3 (≥10%) solo con verdetto `Fine` del controllo (coda bassa); torna alla base subito con
  `Congested`/`HeavyLoss` e dopo 10 s pulita. Test e2e `adaptive_parity_helps_on_lossy_cellular` (4 seed, 4% di
  perdita: 82,7% contro 63,2% di frame consegnati, keyframe 41 contro 61). Kotlin logga i cambi (`fecGroup()`).
- Roadmap 1.5.1 anticipata: QP 12–45 (`KEY_VIDEO_QP_MIN/MAX`, API 31+, solo con gli hint a bassa latenza); avvio
  automatico (`BootReceiver` su `BOOT_COMPLETED`/`MY_PACKAGE_REPLACED`, `HostLauncher` condiviso con il riquadro
  rapido, opzione `autostart`): Root subito, Shizuku se pronto entro 45 s, altrimenti notifica.
- Da guardare nei test: in background silenzio e nel log del Redmi «iPhone in background: video in pausa»; ritorno
  con video subito vivo; a casa meno cambi di risoluzione e le righe «prossima salita dopo N s»; su 5G le righe
  «parità aumentata»; avvio automatico dopo il riavvio del Redmi.

## Esito dei test 1.4.0 (23/11) e risposta della 1.5.0

- Modalità Root su PixelOS Android 17: Wi-Fi a bassa latenza forzato e Doze escluso, ma stalli ancora presenti →
  non è il risparmio energetico. Statistiche QUIC: finestra 500–1100 KB (non limita), RTT 8–18 ms con picchi a
  40–186 ms, 30–200 pacchetti persi ogni 5 s. Il Redmi è collegato al Wi-Fi di un powerline TP-Link TL-WPA7817
  (5 GHz); l'iPhone era prima sul 2,4 GHz, poi sul 5 GHz vicino al powerline. AirDrop sempre spento. Un powerline
  aggiunge perdite a raffica e latenza variabile sulla rete elettrica: da provare con entrambi i telefoni sullo stesso
  access point.
- Bug MTU: ~600 invii falliti/s per 60 s esatti (`black_hole_cooldown` di quinn) → `Host::limit_frag_size` chiamata
  da `send_frame_via` con `video_payload_for_datagram(max_datagram_size())` a ogni frame; il ricevitore legge
  `frag_size` da ogni pacchetto. Test `fragment_size_follows_the_current_transport_limit` (1400 → 1162 → 600 → 1400).
- Coda: `phantom_quic::DATAGRAM_SEND_BUFFER` 2 MiB; `SourceDropper::limit_bytes(target, window_ms, max)` con 600 ms in
  LAN e 250 ms in P2P (`QuicConnection::is_p2p`). `RateController::on_send_stall` con `STALL_DECREASE_FACTOR` 0,85 e
  tetto 0,95. `AdaptiveQuality`: discesa dopo 6 s, risalita dopo 20 s e mai prima di 30 s dall'ultimo cambio.
- P2P: riga «Rete in affanno … svuotamenti, frame saltati …» anche senza overflow; `p2pViaRelay` nell'HUD (dalla
  `linkStats` del client); `RemoteSession.maybeProbeLan`: in P2P prova l'indirizzo LAN (1,5 s) ogni 20 s (raddoppia a
  ogni ritorno fallito, max 5 min) e, se risponde, `handleDisconnect(immediate:)` per ricollegarsi con la LAN prima.
- Diagnosi: `caps::HOST_LOG`, `ControlCommand::SendLog` (13), `Message::HostLog` (kind 16, pezzi da 1000 byte, max
  128, ognuno due volte); `PhantomHostSession` tiene le ultime 400 righe di log e risponde da sé a `SEND_LOG`; l'iPhone
  aspetta 4 s e poi prende il log parziale. File di testo condiviso con `UIActivityViewController`.
- Da guardare nei test della 1.5.0: niente più minuti di «invii falliti»; meno «Rete in affanno» e meno keyframe in
  LAN; cambi di risoluzione rari; in P2P «diretto» o «relay» nell'HUD e ritorno in LAN a casa; la diagnosi deve
  contenere il log del Redmi. Prova da 5G fuori casa. Pulizia della CI: lanciare `tools/archive-legacy.ps1` (vedi
  sotto) dopo il commit della 1.5.0.

## Esito dei test 1.3.3 (23/11) e risposta della 1.4.0

- HUD: «LAN (trovato) · 60 fps · 19 ms», latenza 56/67 ms (prima 78/96), keyframe 75 (prima 138), ma ancora
  scartati 439 e saltati 1243; righe «Rete in affanno» con il bitrate che ora scende (6–14 Mbit/s). Gli stalli restano:
  cause candidate il risparmio energetico del Wi-Fi del Redmi (da Android 14 `WIFI_MODE_FULL_HIGH_PERF` non fa nulla e
  `LOW_LATENCY` vale solo con Phantom in primo piano e schermo acceso) o le scansioni Wi-Fi. La 1.4.0 prova
  `cmd wifi force-low-latency-mode enabled` dal worker e mette le statistiche QUIC nel log per distinguere.
- Da fuori casa il Redmi non era raggiungibile e dopo un blackout nemmeno a casa. Trovati due difetti: (1) i cicli di
  `accept` LAN e P2P uscivano con `break` al primo handshake fallito (nel log: «Errore accept P2P: … authentication
  failed») e l'host restava sordo fino al riavvio; (2) `accept(400 ms)` usava gli stessi 400 ms anche per
  l'handshake, che via relay/5G spesso non bastano (la connessione veniva abbandonata e l'host non la vedeva mai).
  Test `short_accept_timeout_does_not_abort_a_slow_handshake` con un proxy UDP che ritarda di 40 ms: fallisce col
  codice vecchio, passa col nuovo.
- iPhone: HUD difficile da spostare e da chiudere → HUD laterale. Background → sessione chiusa e riaperta → ora
  `UIBackgroundModes: audio`, video in pausa e keyframe al rientro. «Chiusura inaspettata» dopo la chiusura dalle
  recenti: `CrashLog.makeReport` controllava `hasSuffix("background")` ma la riga finisce con « · memoria N MB».
- Il log dell'iPhone non era allegato: va chiesto se servono dettagli lato client.
- Da guardare nei test della 1.4.0: righe «Wi-Fi a bassa latenza forzata: …» ed «Esclusione dal risparmio batteria:
  …» (se la prima è «non consentita» serve un'altra strada); le nuove righe «Rete in affanno … QUIC RTT … finestra …
  persi … congestioni …» durante gli stalli; «P2P non raggiungibile da fuori casa» / «P2P di nuovo raggiungibile»;
  prova da 5G con il Redmi a casa; background con audio acceso e spento (con audio spento iOS può sospendere l'app:
  al ritorno deve riconnettersi da sola).

## Esito dei test 1.3.2 (PixelOS Android 17, Shizuku, LAN) e risposta della 1.3.3

- OK: Shizuku parte, «Cattura display via DisplayManager.createVirtualDisplay», audio AAC, HUD «LAN», tasti nella
  pillola. 864×1920 HEVC 60 fps (encoder `c2.qti.hevc.encoder`, intra-refresh).
- Problemi: «Rete in affanno» ogni 5–20 s (fino a 494 pacchetti scartati per coda piena in 5 s, con la coda poi a
  0 KB), HUD con scartati 1902, saltati 143, keyframe 138, persi 16, latenza 78/96 ms, codifica 42 ms, RTT 19 ms,
  audio buchi 36/resync 11; schermo spento «ok=false»; panic `ndk-context` di `phantom-p2p` nel log.
- Diagnosi: stalli periodici del collegamento (la coda di invio passa da 0 a 512 KiB, cioè ~300 ms senza invio a
  14 Mbit/s) → svuotamento + keyframe. Causa più probabile: AWDL acceso dal browser Bonjour (sezione 4.2 della roadmap)
  per tutta la sessione. In più il controllo del bitrate non sapeva nulla degli svuotamenti lato host.
- 1.3.3: Bonjour senza peer-to-peer e fermo durante lo streaming; `RateController::on_send_stall` (taglio 0,75 + tetto,
  chiamato da `send_frame_via` a ogni nuovo svuotamento); `set_max_bps` dall'host = bitrate utile del gradino più
  alto; `BitratePlan` (qualità adattiva con il bitrate della rete, encoder con il tetto utile); `RootDisplayPower`
  con `DisplayControl` caricata come scrcpy (`ClassLoaderFactory` + `loadLibrary0(android_servers)`) e motivo
  dell'errore nel log; hook dei panic che zittisce solo «android context was not initialized».
- Da guardare nei test della 1.3.3: «Rete in affanno» deve sparire o quasi; keyframe e saltati vicini a 0; in caso
  di stalli residui il bitrate scende (log «bitrate N Mbps»); schermo spento con `ok=true` (altrimenti il motivo è
  nella stessa riga); codifica ancora ~40 ms? (candidato per la 1.4.0 insieme ai limiti di QP).

## Goal

Continuare Phantom dal vero stato del repository. Fase 0 iOS avanzata sul
remoto, fase 1 (core Rust) in corso. Sintesi in `README.md`, stato in
`PROGRESS.md`, lavoro fatto e criteri in `PLAN.md`.

## Done and verified

Otto task della sessione precedente più T9 e T10 chiusi e verificati in Docker
`rust:1` (toolchain 1.100.0) e, per i binding e l'app, anche con `swiftc` di
`swift:5.10`:

- T1: `cargo test --workspace --release` → exit 0, 17 blocchi
  `test result: ok`, 0 `FAILED`.
- T2: `fmt --check` → 0; `clippy -D warnings` → 0 senza warning (ciclo FEC di
  `phantom-video` con `iter().flatten()`, `[lints]` in `uniffi-bindgen` e
  `phantom-ffi`).
- T3: `README.md` non dice più «Mancano i binding UniFFI».
- T4: negoziazione `Hello`/`HelloAck` + `caps`/`close_reason` (5 test).
- T5: tastiera — `Client::key`, `Host::take_key`, coda limitata a 32 (4 test).
- T6: chiusura ordinata — `Host::close`/`Client::close`, stato terminale
  (`is_closed`, `close_reason`), nessun invio dopo la chiusura (4 test).
- T7: binding UniFFI — `SessionSettings.nonce`, `NegotiatedInfo` +
  `negotiated()`, `Capability` + `caps_contains`, `KeyInput` +
  `send_key`/`take_key`, `is_closed`/`close_reason`/`close`,
  `HostCounters.key_events` (4 test nuovi, 8 in `phantom-ffi`; 9 dopo T10).
- T8: app iPhone — la prova «tutto sul telefono» annuncia un nonce vero,
  registra e stampa l'accordo (`SessionAgreement.swift`), si ferma se l'HEVC non
  è concordato o se la sessione si chiude, e chiude con `Close` verificando che
  l'host lo registri e che il client taccia (14 controlli in `ios/Tests`).
- Test e2e `burst_loss_triggers_keyframe_recovery` su nove seed con soglie
  sulle medie (su 30 seed con/senza `Hello`: 0,809/0,823 consegne, 0,802/0,794
  nell'ultimo terzo).
- Binding Swift e Kotlin generati da `libphantom_ffi.so`; il programma
  `swift-smoke/main.swift` compila ed esegue su Linux: «OK: 362 frame, 600 stati
  del tocco, 30 tasti, offset orologi 5000000 µs, bitrate 20 Mbps».
- `ios/Tests/run-tests.sh` (Docker `swift:5.10`) → cinque blocchi, tutti i test
  superati; il nuovo blocco «sessione (apertura e chiusura)» ha 14 controlli.
- `swiftc -parse` su `CoreLoopback.swift`, `CoreLoopbackView.swift` e
  `SessionAgreement.swift` → exit 0 (solo sintassi: UIKit su Linux non c'è).
- T9: nuovo crate `phantom-quic` (fase 2, prima parte). `quinn 0.11.8` +
  `rustls 0.23`/`ring` + runtime Tokio privato, certificato autofirmato
  effimero generato dall'host e fissato dal client, datagrammi RFC 9221, ALPN
  `phantom/0`, API bloccante (`HostEndpoint`, `ClientEndpoint`, `QuicLink`).
  `cargo test -p phantom-quic --release` → 3 test `ok`: sessione completa su
  UDP loopback (235 frame inviati/234 consegnati, 272 stati del tocco all'epoca,
  269 dopo il cancello di T10, 8 tasti, chiusura su entrambi i lati,
  `max_datagram_size` 1162) e certificato sbagliato rifiutato. Suite intera → 20 blocchi `test result: ok`, exit 0;
  `fmt`, `clippy -D warnings`, `cargo doc -D warnings` e `cargo +1.82 check`
  puliti. Versioni bloccate per l'MSRV (`quinn-proto 0.11.12`,
  `quinn-udp 0.5.13`, `tokio 1.47.1`, `rcgen 0.13.2`, `time 0.3.36`,
  `zeroize 1.8.1`). CI `cross` Android: `CC`/`AR`/`RANLIB` dell'NDK per il C di
  `ring`.
- T10: apertura obbligatoria nel core. Finché `negotiated()` è `None` l'host non
  manda video (`send_frame` vuoto, `wants_keyframe` falso) e ignora ping, NACK,
  statistiche, richieste di keyframe, tocco e tastiera; il client manda solo
  `Hello` e scarta video e pong, mentre `touch_tick`/`key`/`stats_message`
  restituiscono `None`. `Close` vale sempre. Nuovo modulo `gate` (4 test), test
  di ping/tastiera e due test FFI aggiornati, `swift-smoke` manda il primo tasto
  dopo l'ack. Suite completa → 20 blocchi `test result: ok` (core 30 test, FFI
  9), prova QUIC → 3 test `ok` (269 stati del tocco, 8 tasti), `swift-smoke` →
  «OK: 362 frame, 600 stati del tocco, 30 tasti...», `fmt`/`clippy`/`doc`/MSRV
  1.82 puliti.
- `fmt`, `clippy` e suite completa ripetuti dopo l'ultima modifica: verdi.

## In progress (exact state)

- Le rifiniture e ottimizzazioni iOS sono state committate e verificate in `a382c9c` (funzionanti su iPhone).
- Nuovo bersaglio Android: **Redmi Note 11 Pro 5G** (Snapdragon 695, `arm64-v8a`), sostituisce il POCO F4 GT dopo il guasto al display.
- Creata la nuova app host Android leggera come APK normale con root on-demand (`android/app/`, `ADR-010`), senza modulo Magisk/SukiSU e senza toccare `android/module/`/`android/probe/`:
  - Gradle snello (`minSdk = 26`, ABI `arm64-v8a` + `x86_64` per supportare sia Redmi Note 11 Pro 5G sia LDPlayer 9 su PC; zero Compose/AppCompat/Material, solo Android SDK + JNA + `uniffi.phantom_ffi`, `extractNativeLibs="true"`).
  - Moduli puri con 4 suite di test JUnit JVM (`ThermalGuard`, `CodecConfigCache`/`HostFormatHelpers` inclusa selezione IPv4 LAN per Wi-Fi ed Ethernet bridge, `HidToAndroidKeyMap`/`KeyModifierState`, `TouchEventSynthesizer`).
  - Motore `VideoEncoder` (default **1080p · 120 fps**, parametri neutri + fallback automatico 120 → 60 fps, HEVC → H.264 e H.264/30 compatibile emulatore) + `PhantomHostSession` su `QuicHostEndpoint` (con reset input su disconnessione client) + protezione termica attiva (`ThermalGuard`).
  - Modalità **Root on-demand** (`su` → `app_process64`/`app_process` temporaneo su `RootHostMain` con `RootDisplayCapture` + `RootInputInjector`) e modalità **MediaProjection** senza root.
  - `HostForegroundService` (notifica persistente stile FKM con tasto *Ferma*, monitor batteria + `PowerManager.currentThermalStatus`) e `MainActivity`.
  - Nuovo workflow CI `.github/workflows/android-app.yml` che genera binding Kotlin + `libphantom_ffi.so` (`arm64-v8a` e `x86_64`), esegue `testDebugUnitTest` e pubblica `PhantomHost-debug.apk` nella release `f0-latest`.
- **Verifiche locali non eseguite**: su questo PC Windows non ci sono Java/Android SDK/Gradle in locale; i test unitari JVM e la build dell'`.apk` gireranno su GitHub Actions al push.

## Next steps (in order)

1. Preflight, commit e push della v1.3.0; CI verde (`core`, `Android · Phantom APK`, `iOS · Phantom`). Punti mai
   compilati qui: Gradle (dipendenza Shizuku `dev.rikka.shizuku:api/provider:13.1.5`, risorse XML) e Swift.
2. (Una volta) `tools/release/create-keystore.ps1` e i 4 secret GitHub; poi disinstallare l'APK attuale.
3. Prove sul Redmi, nell'ordine: Standard senza Accessibilità (solo visione), Standard con Accessibilità (tap, swipe,
   pinch, Indietro/Home/Recenti/Notifiche, testo), Shizuku (tocco multi-dito, tastiera, schermo spento, audio),
   HUD espanso iOS (4 righe di telemetria), qualità adattiva (log «Qualità adattata alla rete»), intra-refresh.
4. Se tutto ok: tag `v1.3.0` (la CI controlla versioni e changelog), poi `tools/archive-legacy.ps1`.

## Decisions and constraints from the user

- **Redmi Note 11 Pro 5G** come nuovo telefono Android al posto del POCO F4 GT.
- **APK normale con root on-demand** (niente più modulo Magisk al boot, notifica persistente stile FKM, nessuna modifica di sistema, protezione termica attiva); stream predefinito a **1080p · 120 fps** con app leggera e snella.
- Solo Windows in locale: niente `cargo`/`rustc`, Xcode, `swiftc`, Java, Android
  SDK, `gh`. Docker funziona: `rust:1` per il core, `swift:5.10` per Swift.
- Non pushare e non cancellare branch o lavoro locale senza richiesta.
  `archive/f0-avsamplebuffer` è l'unica copia dei due commit locali.
- `origin/main` è la fonte di verità; preflight obbligatorio prima di ogni
  modifica.

## Do not retry

- Riprendere il vecchio piano iOS in 5 passi: basato su `9657040`, superato dal
  remoto.
- Rebasare o pushare i due commit archiviati: duplicano codice già presente e
  confliggono su `ContentView.swift` e `codemagic.yaml`.
- `docker run ... rust:1 bash -lc`: la shell di login perde
  `/usr/local/cargo/bin`. Usare `bash -c`.
- In PowerShell, `$?` dentro stringhe con doppi apici viene espanso da
  PowerShell (`EXIT=True`) e non arriva a bash: usare apici singoli.
- Generatore casuale separato per verso nel `NetSim`: fa sforare
  `phantom-clock::drift_is_estimated_and_corrected` (−378 µs contro 300).
  Provato e revertito.
- Tornare a soglie strette su un solo seed nei test e2e con raffiche: la
  dispersione va da 0,69 a 0,92 di frame consegnati.
- `ios/Tests/run-tests.sh` direttamente in Docker: il checkout Windows ha CRLF,
  serve `tr -d '\r' < run-tests.sh | bash -s`.
- Cercare il telefono su `192.168.1.118:47801` o `adb`: non è disponibile.
- Compilare `ios/PhantomF0/CoreLoopback.swift` su Linux o Windows: importa
  UIKit, AVFoundation e VideoToolbox. Al massimo `swiftc -parse` (sintassi);
  il typecheck dell'app lo fa la CI macOS.
- Installare Rust, Swift o l'SDK Android sul PC: usare Docker.
- Chiamare `Endpoint::server`, `Endpoint::client` o `Endpoint::connect_with`
  fuori dal contesto del runtime Tokio: `tokio::spawn` va in panico («there is
  no reactor running»). Usare `runtime.enter()` o `block_on`; i nostri `close`
  e `Drop` entrano nel runtime.
- Dare per scontati datagrammi da 1200 byte su QUIC alla prima connessione: con
  MTU iniziale 1200 il massimo è 1162. Leggere `max_datagram_size()` e scegliere
  `frag_size = max − 40`.
- Aggiornare `quinn`, `quinn-proto`, `quinn-udp`, `tokio`, `rcgen`, `time` o
  `zeroize` senza rifare `cargo +1.82 check`: le ultime versioni richiedono
  Rust 1.85 o l'edizione 2024.
- Togliere `CC`/`AR`/`RANLIB` dell'NDK dal job `cross` Android: `ring` compila C
  anche con `cargo check`.
- Passare `tokio::time::timeout(...)` direttamente a `runtime.block_on(...)` senza `async { ... }`: `timeout()` chiama `Handle::current()` prima che `block_on` entri nel runtime Tokio e va in panico (`SIGABRT` su iOS/Android). Avvolgere sempre in `runtime.block_on(async { tokio::time::timeout(...).await })`.
- Passare `-Djava.library.path=<libDir>` ad `app_process64`: sovrascrive `/system/lib64` e rompe le librerie JNI di sistema come `Conscrypt`/`NativeCrypto` (usato da `SecureRandom`). Caricare invece `libjnidispatch.so`/`libphantom_ffi.so` via `System.load(path)` + `-Djna.*` e preservare `/system/lib64:/vendor/lib64` in `LD_LIBRARY_PATH`.
- Usare un campo chiamato `message` nelle varianti di un enum `#[derive(uniffi::Error)]` in Rust: nel binding Kotlin generato da UniFFI collide con `Throwable.message` (`Conflicting declarations: val message: String`). Usare nomi come `detail`.
- Impostare `panic = "abort"` in `[profile.release]` di `core/Cargo.toml`: rompe sia il `catch_unwind` interno del `DnsResolver` di `iroh` su Android (fallback quando `ndk_context` non è inizializzato, causando `SIGABRT` immediato nel worker root `app_process64`) sia il boundary `catch_unwind` di UniFFI.
- Chiamare `AudioRecord.Builder().setAudioSource(REMOTE_SUBMIX).build()` dentro il worker root standalone `app_process64` senza `ActivityThread`/`Context` (soprattutto su Android < 11 come LDPlayer 9): `ActivityThread.currentOpPackageName()` è `null` e `android_media_AudioRecord_setup` in `libandroid_runtime` provoca un crash nativo immediato (`Worker root terminato (exit 0)` senza eccezione Java). Verificare sempre `Build.VERSION.SDK_INT >= Build.VERSION_CODES.R` e `currentOpPackageName()` non nullo prima di inizializzare `AudioRecord` in modalità Root.
- Mandare video, ping, tocco, tastiera o statistiche prima dell'apertura: il
  core ora le scarta (cancello T10). L'host deve aspettare `negotiated()` e il
  client l'ack; i test di ping e tastiera aprono prima la sessione. Non aggirare
  il cancello con un `SessionConfig` o un percorso separato: è voluto.

- Portare `DATAGRAM_SEND_BUFFER` sotto la dimensione di un keyframe (≈ 300–500 KB a 1080p ad alto bitrate): QUIC
  scarterebbe l'inizio del keyframe appena spedito e il client ne chiederebbe un altro all'infinito.
- Arrotondare per eccesso le dimensioni dell'encoder (`align16(1080) = 1088`): l'immagine si stira e si sfoca.

## How to verify

Core:

```
docker run --rm -v "C:\Users\Giovanni\Documents\Phantom\Phantom:/src" -w /src/core rust:1 bash -c 'cargo fmt --all -- --check; echo "fmt_exit=$?"; cargo clippy --workspace --all-targets -- -D warnings; echo "clippy_exit=$?"'
docker run --rm -v "C:\Users\Giovanni\Documents\Phantom\Phantom:/src" -w /src/core rust:1 bash -c 'cargo test --workspace --release; echo "test_exit=$?"'
docker run --rm -v "C:\Users\Giovanni\Documents\Phantom\Phantom:/src" -w /src/core rust:1 bash -c 'cargo test -p phantom-core negotiation --release; cargo test -p phantom-core keyboard --release; cargo test -p phantom-core close --release; cargo test -p phantom-core gate --release'
docker run --rm -v "C:\Users\Giovanni\Documents\Phantom\Phantom:/src" -w /src/core rust:1 bash -c 'cargo test -p phantom-quic --release'
docker run --rm -v "C:\Users\Giovanni\Documents\Phantom\Phantom:/src" -w /src/core rust:1 bash -c 'rustup toolchain install 1.82 --profile minimal >/dev/null 2>&1; CARGO_TARGET_DIR=/tmp/msrv cargo +1.82 check --workspace --lib --exclude phantom-ffi --exclude uniffi-bindgen; echo "msrv_exit=$?"'
```
Atteso: `fmt_exit=0`, `clippy_exit=0`, `test_exit=0` con 20 blocchi
`test result: ok` (30 test in `phantom-core`, 9 in `phantom-ffi`); 5 + 4 + 5 + 4
test nei quattro filtri; `phantom-quic` → 3 test `ok` (ultima riga `QUIC:
inviati ... consegnati ...`, 269 stati del tocco); `msrv_exit=0`.

Binding Swift (senza Mac), in due passi:

```
docker run --rm -v "C:\Users\Giovanni\Documents\Phantom\Phantom:/src" -w /src/core rust:1 bash -c 'cargo build -p phantom-ffi --release && mkdir -p ../dist/swift && cargo run -q -p uniffi-bindgen --release -- generate --library target/release/libphantom_ffi.so --language swift --out-dir ../dist/swift'
docker run --rm -v "C:\Users\Giovanni\Documents\Phantom\Phantom:/src" -w /src swift:5.10 bash -c 'swiftc -O -module-name PhantomSmoke -Xcc -fmodule-map-file=/src/dist/swift/phantom_ffiFFI.modulemap -I /src/dist/swift -L /src/core/target/release -lphantom_ffi /src/dist/swift/phantom_ffi.swift core/crates/phantom-ffi/swift-smoke/main.swift -o /tmp/smoke && LD_LIBRARY_PATH=/src/core/target/release /tmp/smoke'
```
Atteso: una riga `OK: ... frame, ... stati del tocco, ... tasti, ...`.

Test iOS dell'app (cinque blocchi, ora c'è anche la sessione):
```
docker run --rm -v "C:\Users\Giovanni\Documents\Phantom\Phantom:/src" -w /src/ios/Tests swift:5.10 bash -lc "tr -d '\r' < run-tests.sh | bash -s"
```
Atteso: cinque blocchi, ognuno con «Tutti i test superati» (l'ultimo è
«sessione (apertura e chiusura)»).

## Uncommitted changes

**v1.7.2** (base: commit `0861370` = v1.7.1). Consegnata come `phantom-v1.7.2.diff` + messaggio di commit. Verifiche nel
container: fmt, clippy `-D warnings`, doc, `cargo test --workspace` in release e in debug, binding rigenerati, `kotlinc` di
`main` + test e 39 test JVM, Swift senza errori di sintassi (tree-sitter; compilazione e test Swift solo in CI).

**v1.7.1** (base: commit `d339a7a` = v1.7.0 + correzione della CI in debug). Consegnata come `phantom-v1.7.1.diff` +
messaggio di commit. Verifiche nel container: fmt, clippy `-D warnings`, doc, `cargo test --workspace` **in release e
in debug** (la CI fa entrambi), binding Kotlin e Swift rigenerati, `kotlinc` di `main` + test e 34 test JVM, Swift senza
errori di sintassi (tree-sitter). Il test Swift nuovo (`SessionSummaryTests`) e la compilazione di `SessionSummary.swift`
li verifica solo la CI `ios.yml`: nel container non c'è `swiftc`.

**v1.7.0** (base: commit `03a0298` = v1.6.3). Consegnata come `phantom-v1.7.0.diff` + messaggio di commit, preparata nel
container. Verifiche: suite completa del core (test nuovi: `encoder_gate`, `rate::tests` per il P2P,
`a_retransmission_slower_than_60_ms_still_saves_the_frame`), clippy, fmt, doc; binding rigenerati; Kotlin compilato
con `kotlinc` contro `android.jar` e 34 test JVM; controllo sintattico di Swift. `GlFramePump` compila ma non è mai
stato eseguito su un telefono: la verifica vera è il primo test sul Redmi (c'è il ripiego automatico e l'interruttore).
Toglie dal repo i quattro file `phantom-*.diff`/messaggi committati per errore con la 1.6.3 e li ignora.

**v1.6.3** (base: commit `574d19f` = v1.6.2 + correzione CI). Consegnata come `phantom-v1.6.3.diff` + messaggio di
commit, preparata dal clone del container con il PC spento. Verifiche nel container come per la 1.6.2 (vedi sotto),
più i test nuovi: `probe` (core), `net_probe` (core), `delivery_opportunities_*` (netsim),
`recorded_trace_replays_in_the_bench` (banco). Swift e la chiamata Kotlin a `startNetProbe` non sono compilabili qui:
la verifica vera è la CI (`ios.yml`, `android-app.yml`).

**v1.6.2** (base: v1.6.1 = commit `4c74944`). Consegnata come `phantom-v1.6.2.diff` + messaggio di commit, preparata
dal clone del container (PC acceso, diff scritto anche nella cartella del repo). Verificato nel container: fmt, clippy
`-D warnings`, `cargo test --workspace --release` (core 73, e2e_netsim 10, e2e_transport 6, video 14, netsim 18, FFI
17), `cargo doc -D warnings`, binding Kotlin e Swift rigenerati, `kotlinc` di `main` + test, test JVM, Swift senza
errori di sintassi (tree-sitter). Banco: `cargo test --release -p phantom-core --test e2e_transport -- --ignored
--nocapture` (report) e `PHANTOM_TIMELINE=1 PHANTOM_SCENARIO=5g-reale` (sequenza del nuovo scenario).

**v1.6.1** (base: v1.6.0 = commit `8308b77`). Consegnata come `phantom-v1.6.1.diff` + messaggio di commit, preparata
dal clone del container con il PC spento. Verificato nel container: fmt, clippy `-D warnings`,
`cargo test --workspace --release` (core 66, e2e_netsim 10, e2e_transport 5, video 14, netsim 18, FFI 17), `cargo doc
-D warnings`, `kotlinc` di `main` + test, 34 test JVM, Swift senza errori di sintassi (tree-sitter).

**v1.6.0** (base: v1.5.0 = commit `f13f2a3`; comprende la 1.5.1 mai pubblicata). Consegnata come `phantom-v1.6.0.diff`
+ messaggio di commit. Verificato nel container: fmt, clippy `-D warnings`, `cargo test --workspace --release`
(core 65, e2e_netsim 10, e2e_transport 4, video 14, netsim 18, quic 2+5, p2p 4, FFI 17), `cargo doc -D warnings`,
`kotlinc` di `main` + test, 34 test JVM. Swift invariato rispetto alla 1.5.1 (controllato con tree-sitter).

**v1.5.0** (base: v1.4.0 = commit `172d01d`). Consegnata come `phantom-v1.5.0.diff` + messaggio di commit (seconda
versione del 24/11 sera, che comprende la prima più le aggiunte dopo i test del giorno); l'utente
applica con `git apply --3way` e fa il commit a suo nome. Dopo il commit, per la CI pulita:
`powershell -NoProfile -ExecutionPolicy Bypass -File tools/archive-legacy.ps1` (crea e pusha `archive/legacy-f0`,
poi toglie da `main` modulo, sonda, strumenti della Fase 0 e i workflow `android-f0.yml`/`inspect-scrcpy*.yml`).
Verificato nel container: fmt, clippy `-D warnings`, `cargo test --workspace --release` (core 63 + e2e 10, FFI 17,
QUIC 5), `cargo doc -D warnings`, binding Kotlin e Swift rigenerati (nomi usati in Swift controllati), `kotlinc` di
`main` + test, 34 test JVM, Swift senza errori di sintassi (tree-sitter). La compilazione Swift vera è la CI `ios.yml`.


**v1.4.0** (base: v1.3.3 = commit `76144e0`). Consegnata come patch. File toccati: `core/crates/phantom-quic`
(`HANDSHAKE_TIMEOUT`, `LinkStats`, nuovo test con proxy UDP), `core/crates/phantom-p2p` (`HANDSHAKE_TIMEOUT`,
`is_online` letto dai relay di casa in tempo reale, `relay_status`, `is_closed`, `LinkStats` con percorso via relay),
`core/crates/phantom-ffi` (`QuicConnection.link_stats/is_p2p`, `P2pHostEndpoint.relay_status/is_closed`, record
`LinkStats`), `android/.../stream/PhantomHostSession.kt` (cicli di accept resistenti, `runP2pAcceptLoop` con
controllo ogni 15 s e riapertura, `logThrottled`, statistiche QUIC nel log), `android/.../root/RootHostMain.kt`
(`tuneNetworkForStreaming`), `android/.../HostForegroundService.kt` (mDNS rifatto 3 s dopo un cambio di rete),
`ios/PhantomF0/RemoteControlSurface.swift` (HUD laterale, background), `ios/PhantomF0/RemoteSession.swift`
(`enterBackground/enterForeground`), `ios/PhantomF0/CrashLog.swift`, `ios/project.yml` (`UIBackgroundModes`),
versioni e `CHANGELOG.md`.
Verificato nel container: fmt, clippy `-D warnings`, `cargo test --workspace --release` (tutti `ok`, `phantom-quic` 5
test), `cargo doc -D warnings`, binding Kotlin rigenerati, `kotlinc` di `main` + test, 31 test JVM. Swift: solo
analisi sintattica con tree-sitter (0 problemi sui file toccati); la compilazione vera è la CI `ios.yml`.


**v1.3.3** (base: v1.3.2 = commit `86c1761`). Consegnata come patch da applicare con `git am`; file toccati:
`core/crates/phantom-core/src/{rate.rs,lib.rs}`, `core/crates/phantom-ffi/src/lib.rs`,
`core/crates/phantom-p2p/src/lib.rs`, `android/.../core/AdaptiveQuality.kt` (+ test),
`android/.../stream/PhantomHostSession.kt`, `android/.../root/{RootDisplayPower,RootHostMain}.kt`,
`ios/PhantomF0/{BonjourDiscovery,RemoteConnectView}.swift`, versioni e `CHANGELOG.md`.
Verificato nel container: `cargo fmt --check`, `clippy -D warnings`, `cargo test --workspace --release` (tutti `ok`,
`phantom-core` 54 test con i 3 nuovi di `rate`), `cargo doc -D warnings`, binding Kotlin rigenerati, `kotlinc` di
tutto `main` + test con stub, 31 test JVM superati. Swift non compilato (solo la CI `ios.yml`).


**v1.3.2** (base: v1.3.1 = commit `3b7a0c2` sul PC). Dai test sul Redmi con **PixelOS Android 17** (senza root):
- Shizuku: `NoSuchMethodException DisplayControl.createDisplay(String, boolean)`. `RootDisplayCapture` prova ora
  `DisplayManager.createVirtualDisplay(name, w, h, displayIdToMirror=0, surface)` (statico nascosto, come scrcpy) per
  primo su Android 14+, poi `SurfaceControl.createDisplay`; su 10–13 l'ordine è invertito. `DisplayControl` resta
  ultima spiaggia, anche con la firma a 3 argomenti. Il metodo usato va nel log («Cattura display via …»).
- `root/WorkerEnvironment.kt`: porting dei `Workarounds` di scrcpy (ActivityThread finto, ConfigurationController,
  AppBindData `com.android.shell`, applicazione iniziale) + `FakeContext` (base = contesto di sistema,
  `getDeviceId() = 0`, attribuzione uid 2000). Chiamato in `RootHostMain` dopo `prepareMainLooper`; gli errori
  finiscono nel log come «Ambiente worker: …» senza bloccare l'avvio.
- Audio Shizuku NPE: `AudioStreamer.createForRoot` usa `WorkerEnvironment.context()`; se il builder lancia, ripiego su
  `root/ReflectiveAudioRecord.kt` (`native_setup` via riflessione, firme Android 12–13 e 14+).
- MediaProjection: `stream/ProjectionDisplay.kt` crea il `VirtualDisplay` una sola volta e poi `resize` + `setSurface`
  (Android 14+ vieta un secondo `createVirtualDisplay` sulla stessa proiezione: SecurityException al cambio di qualità).
- `RootDisplayPower`: su Android 15+ prima `DisplayManagerGlobal.requestDisplayPower(0, on)`.
- `VideoEncoder`: `vendor.qti-ext-enc-low-latency.enable=1` sugli encoder `c2.qti.*`/`OMX.qcom.*` (solo nei tentativi
  con hint di bassa latenza), log del nome encoder.
- iOS: Indietro/Home/Recenti nella pillola compatta (`RemoteControlSurface.collapsedHandle`, `pillNavButton`), timeout
  LAN 2,5/2,0 s quando c'è il P2P, indirizzo LAN aggiornato da Bonjour all'avvio della sessione.
- Versione `1.3.2`, sezione in `CHANGELOG.md`.

Verifiche: app Kotlin compilata con `kotlinc` (stub API 34), 29 test JVM ok. Core Rust invariato. Non verificati:
Gradle, Swift, telefono (in particolare Shizuku/audio su Android 17 e la pillola sull'iPhone).

**v1.3.1** (commit `3b7a0c2`; la v1.3.0 è nel commit `ddf5c78`). Dalla telemetria del Redmi in Shizuku:
- video a **488×1088**: l'encoder dichiara limiti «orizzontali» (1920×1088) e il codice li applicava alla lettera a uno
  schermo verticale. Ora `VideoEncoder.fitSizeToCapabilities` ragiona per lato lungo/corto e accetta la misura
  ruotata (`isSizeSupported(w,h) || isSizeSupported(h,w)`, fps interrogati sulla misura ruotata); in fondo ai tentativi
  c'è un ripiego `strictOrientation` con i limiti presi alla lettera, se l'encoder rifiutasse le misure ruotate.
- **tempesta di keyframe** in P2P (481 keyframe, RTT 1355 ms, coda host 489 KB): ogni pacchetto buttato chiedeva un
  keyframe. Nuovo `phantom_core::pacing::SourceDropper` (4 test): oltre ~250 ms di coda il frame si salta, a coda
  svuotata (≤ ¼ della soglia) un solo keyframe; un pacchetto buttato avvia lo svuotamento invece del keyframe.
  `FrameSendReport.skipped/request_keyframe`, `PhantomHost.frames_skipped`, `HostReport.frames_skipped` (campo in coda,
  decodifica tollerante: assente = 0, campi futuri ignorati; 1 test).
- **bitrate** a 33 Mbit/s per 488×1088: tetto `HostFormatHelpers.maxUsefulBitrate` (0,15 bpp HEVC, 0,22 H.264).
  P2P: avvio 6 Mbit/s, minimo 0,6 (era 1,5).
- HUD iOS: «saltati». `check-version.sh` chiama `changelog-section.sh` con `bash` (su Windows i file perdono il bit
  di esecuzione e la CI dei tag sarebbe fallita). Versione `1.3.1`, sezione in `CHANGELOG.md`.

Verifiche: `cargo test --workspace --release` 22 blocchi ok, `fmt`/`clippy`/`doc` puliti, app Kotlin compilata con
`kotlinc`, 29 test JVM ok. Non verificati: Gradle, Swift, telefono.
