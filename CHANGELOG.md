# Changelog

Le note di ogni release vengono prese da qui dalla CI (sezione `## [x.y.z]` che corrisponde al tag `vx.y.z`).

## [1.7.2] - 2026-12-24

Correzioni dopo due settimane di uso misto della 1.7.1 (casa, 5G, auto con e senza CarPlay; sette diagnosi dall'11 al
23/12). I frame persi stavano quasi sempre sotto l'1%, ma in auto il bitrate mediano scendeva anche a 2,5 Mbit/s e la
latenza era alta.

### Keyframe
- **Una richiesta, un keyframe**: l'app chiedeva il keyframe all'encoder a ogni pacchetto in arrivo finché non usciva,
  e l'ultima ripetizione ne produceva un secondo subito dopo. Nei log ogni richiesta ne costava due. Ora si chiede una
  volta sola, e di nuovo solo se dopo 0,7 s non è uscito. Un encoder nuovo comincia già da un keyframe e non glielo si
  chiede più.
- Una richiesta partita dall'iPhone prima che l'ultimo keyframe potesse arrivargli non ne fa produrre un altro.

### Bitrate in P2P
- **Un ritardo che sale da solo non strangola più il bitrate**: in auto il ritardo del 5G cresce per i cambi di cella
  anche quando la rete consegna tutto. Il controllo lo prendeva per una coda causata da Phantom e scendeva del 10% alla
  volta, con un tetto che frenava la risalita: più di metà delle riduzioni avveniva con il consegnato al 97% e oltre.
  Ora prova a scendere una volta; continua solo se così il ritardo cala. Sul banco, su un collegamento da 20 Mbit/s con
  ritardi così, il bitrate medio passa da 3,0 a 10,7 Mbit/s.

### Fluidità
- **Priorità alta sulla GPU** per la copia dello schermo verso l'encoder, e più risorse chieste all'encoder
  (`KEY_OPERATING_RATE`). Nei log l'encoder passava lunghi tratti a circa 35 fps con 88 ms di codifica, a 864p come a
  720p.
- **Quante immagini tenere in lavorazione nell'encoder lo si decide provando** (da 2 a 5, prima sempre 3): si tiene il
  valore che dà più frame e, a parità, quello con meno ritardo.

### Audio
- **Fuori casa il buffer parte da 200 ms** invece di 80 e può arrivare a 600: l'audio si interrompe meno, un po' più in
  ritardo sull'immagine. In LAN resta com'era.
- **Il ritardo cresce anche quando l'audio resta a secco**: con blocchi della rete più lunghi del buffer si ripartiva
  ogni volta con lo stesso ritardo, e quindi si interrompeva di nuovo al blocco dopo. Con la rete tranquilla cala piano.

### Ritorno in LAN
- **Il telefono comunica il suo indirizzo di casa**: se il router lo cambia, l'iPhone aggiorna quello salvato e prova
  subito a tornare in LAN. L'11/12 aveva provato per 26 minuti l'indirizzo vecchio. La prima volta serve un collegamento
  in P2P o in LAN con entrambe le app alla 1.7.2.

### Diagnosi
- Nel log del Redmi: priorità ottenuta sulla GPU, risorse chieste all'encoder, attesa media prima dell'encoder e
  immagini ammesse in lavorazione.

## [1.7.1] - 2026-12-10

Correzioni dopo i test della 1.7.0 del 10/12 a casa. Sul 5G (P2P diretto) il bitrate stava fra 13 e 15 Mbit/s, il
massimo utile per 864×1920, senza svuotamenti della coda, e i keyframe erano scesi da circa 55 a 20 al minuto. Restavano
tre problemi: una latenza alta in LAN, un calo a 720p e i keyframe periodici. La diagnosi in più serve a verificare i
criteri anche nel test in auto.

### Latenza
- **L'encoder non riceve più immagini di quante ne riesce a codificare**: con l'encoder alimentato dalla GPU il disegno
  non aspettava l'encoder, e quando questo non teneva i 60 fps (a 864×1920 ne faceva 39) le immagini si accodavano
  davanti a lui. Nella diagnosi del 10/12 in LAN la «codifica» era di 463 ms e la latenza di 495 ms. Era lo stesso
  difetto corretto nella 1.5.1 sul percorso senza GPU. Ora un'immagine nuova parte solo se l'encoder ne ha meno di 3 in
  lavorazione, e nell'attesa si tiene solo la più recente.

### Bitrate in LAN
- **Un taglio mentre l'encoder è trattenuto non dimezza più il bitrate**: il taglio usava la consegna degli ultimi
  200 ms, che con l'encoder fermo o in un singhiozzo del Wi-Fi è quasi zero. Il 10/12 il bitrate è sceso da 8,8 a
  4,4 Mbit/s mentre il collegamento ne consegnava 9,4, e la qualità è passata a 720p per 90 s. Ora conta la consegna
  più alta fra gli ultimi 200 ms e l'ultimo secondo e mezzo.

### Keyframe
- **I-frame periodici ogni 60 s invece che ogni 10 s** quando l'intra-refresh è attivo, cioè quasi sempre: l'immagine
  si ripulisce da sola in un secondo e le perdite si recuperano con le ritrasmissioni o con un keyframe chiesto. I
  periodici erano 6 dei circa 20 keyframe al minuto, e ognuno è un picco di bitrate.
- **I keyframe si contano per causa** (periodici, chiesti dall'iPhone, chiesti dal Redmi, di avvio), sia nel log del
  Redmi (una riga al minuto) sia nel riepilogo dell'iPhone.

### Diagnosi
- **Riepilogo dell'intera sessione** nella diagnosi dell'iPhone, separato per collegamento (LAN, P2P diretto, relay) e
  minuto per minuto. Contiene: obiettivo e bitrate ricevuto, latenza p50, p95 e p99, codifica media, frame persi o
  buttati, immagini non codificate, keyframe per causa e la verifica dei criteri «ci siamo». Esclude il background e le
  prove di rete. Prima c'era solo la fotografia dell'HUD nel momento della diagnosi, che dopo una prova di rete diceva
  «0 fps».
- Nel log del Redmi, ogni 30 s, una riga sull'encoder: fps, codifica media e massima, immagini che hanno aspettato
  l'encoder.
- Il rapporto dell'host porta sei campi in più: keyframe per causa, immagini trattenute e immagini in attesa
  dell'encoder. È compatibile nei due sensi con le versioni precedenti.

## [1.7.0] - 2026-12-09

Il punto di svolta deciso dopo i test della 1.6.2 e misurato con la prova di rete della 1.6.3. Il 09/12 a casa, via
5G, la prova ha consegnato **22,6 Mbit/s**, mentre il video nella stessa sessione stava a 1–3 Mbit/s con **circa 55
keyframe al minuto**. Le cause trovate sono tre: frame dati per persi prima che una ritrasmissione potesse arrivare;
frame già codificati buttati quando la coda era piena; un controllo del bitrate che in P2P trovava molte ragioni per
scendere e quasi nessuna per salire. La 1.7.0 interviene su tutte e tre.

### Meno keyframe
- **Un frammento perso non diventa più un keyframe se la ritrasmissione può ancora arrivare**: l'iPhone dava per perso
  un frame senza frammenti nuovi da 60 ms, meno di un RTT del 5G (50–150 ms), quindi nessuna ritrasmissione arrivava in
  tempo e ogni perdita non coperta dalla parità chiedeva un keyframe. Ora, dopo una richiesta di ritrasmissione, si
  aspetta la risposta (1,5 RTT più un margine, fino a tre volte). Sul banco con la traccia vera del 5G: richieste di
  keyframe da 32 a 3–6 ogni due minuti, frame consegnati dall'84% al 94%.
- **Encoder alimentato dalla GPU** (modalità Root, Shizuku e Standard): il display virtuale disegna in una texture e
  l'immagine passa all'encoder solo quando la coda di invio la può prendere. Con la rete ferma lo schermo non si
  codifica; al via libera si codifica l'immagine più recente come un frame normale. Nessun frame codificato si butta,
  quindi non serve un keyframe per ripartire dopo un blocco (prima ogni svuotamento della coda ne costava uno). Se
  OpenGL non parte o si rompe, la sessione torna da sola al percorso di prima. Nelle impostazioni del Redmi c'è
  l'interruttore «Encoder alimentato dalla GPU» (acceso).

### Bitrate in P2P: un solo controllo
- **Si scende solo se il collegamento non consegna quanto si spedisce su 4 s** mentre si spedisce davvero, con un
  segno di coda (ritardo, encoder trattenuto o perdite), oppure se la coda resta oltre 120 ms per più di un secondo.
  Prima bastava una finestra di 1,5 s, dove il 5G oscilla fra il 65% e il 160% di consegnato.
- **Si scende alla capacità misurata**, cioè la consegna divisa per il peso di parità e intestazioni, non all'82% della
  consegna degli ultimi 200 ms. Il tetto che ne resta si rialza ogni 5–20 s invece che ogni 4–32 s.
- **Si sale anche con lo schermo quasi fermo**, fino a una volta e mezza la consegna dimostrata di recente. Prima, con
  la coda del 5G sempre fra 20 e 30 ms, per salire bisognava spedire almeno metà dell'obiettivo, e lo schermo di un
  telefono quasi mai lo fa.
- **Il controllo del bitrate decide anche il ritmo del trasporto**: QUIC spedisce ad almeno 2,5 volte l'obiettivo e
  BBR resta sotto come rete di sicurezza, così non ci sono più due controlli che si inseguono. Con l'encoder alimentato
  dalla GPU vale anche in LAN: dopo uno schermo fermo il trasporto aveva dimenticato la banda.
- **L'encoder trattenuto per più del 20% del tempo, con il collegamento che si muove, abbassa il bitrate**: si produce
  più di quanto passa. Durante un blocco del collegamento no.

### Prova di rete
- **Corretto un difetto che troncava la prova**: la dimensione dei pacchetti si calcolava una volta sola, e se iroh
  cambiava percorso a metà prova ogni invio veniva rifiutato ma contato lo stesso (il 09/12, 53 s su 90 persi). Ora
  ogni pacchetto rispetta il massimo del momento e si contano solo gli invii riusciti. Il riassunto segnala gli arrivi
  finiti prima del tempo e il log del Redmi i pacchetti rifiutati.

### Log e HUD
- Nuova riga «Coda di invio piena (ultimi 5 s): encoder trattenuto N volte, M immagini non codificate (nessun
  keyframe)». La riga dei tagli conta anche quelli «per encoder trattenuto».
- «Saltati» nell'HUD comprende le immagini non codificate. «Codifica» comprende anche l'attesa con l'encoder
  trattenuto.

### Sviluppo
- Core: `Host::encode_allowed`, `encoder_holds`, `source_gated`, `stop_encoder_gate`; `RateController::judge_p2p`,
  `transport_rate_bps`, `proven_bps`, `overhead`, `note_encoded`, `note_hold`, `on_encoder_overload`;
  `CutCounters::held`. `judge_paced` vale ora solo per LAN e relay; `PERSISTENT_RATIO` tolto. Video:
  `RECOVERY_MARGIN_US`, `MAX_FRAME_WAIT_US`.
- FFI: `PhantomHost::encode_allowed`, `stop_encoder_gate`, `net_probe_failed`; `HostCounters::encoder_holds`,
  `frames_held`; `RateCuts::held`.
- Android: `GlFramePump` (EGL, `SurfaceTexture`, shader OES), `VideoEncoder.create(limitInputFps)`,
  `HostRunConfig.gpuFeed` (`-Dphantom.gpuFeed` per il worker).
- Banco: perdite della traccia (`DeliveryOpportunities::loss_ppm`, `DeliveryTrace::loss_ppm`) e jitter dell'uplink dai
  ping della prova (`uplink_extra_ms`); scenari con l'encoder trattenuto (`gated`); contatori di frame persi, richieste
  di keyframe e quota di saltati.
- I file `phantom-*.diff` e i messaggi di commit finiti per errore nel repo con la 1.6.3 sono tolti e ignorati.

## [1.6.3] - 2026-12-08

Versione «di misura» prima della 1.7.0. I test della 1.6.2 in auto (07/12) hanno mostrato latenza molto migliore
(72 ms, p95 100, contro 292/339) e il ritorno in LAN finalmente funzionante, ma bitrate ancora a 1,0–1,2 Mbit/s: la
nuova riga di log dei tagli ha mostrato che a tenerlo giù erano 86 tagli per svuotamento e 38 per coda persistente,
quasi sempre con il collegamento che consegnava l'85–125% di quanto spedito. E in auto, con CarPlay, l'audio si
sentiva per 2–3 secondi e poi spariva per mezzo minuto.

### Prova di rete
- **Nuovo pulsante «Prova di rete» nel pannello dell'HUD** (se il telefono Android ha la 1.6.3): per 90 s il video si
  ferma e l'host spedisce pacchetti pieni a 24 Mbit/s, con il minimo del trasporto a quel ritmo, così il collegamento
  lavora al limite; l'iPhone registra quando arriva ogni pacchetto. Alla fine il diario riassume il risultato e la
  diagnosi contiene la sezione «Prova di rete»: consegna media e per secondo, blocchi, perdite, ritardo e la traccia
  intervallo per intervallo (10 ms). Con i dati illimitati non costa nulla; sulla rete di casa satura per 90 s
  l'upload della linea.
- Il banco di prova riproduce la traccia (`PHANTOM_TRACE=<diagnosi> PHANTOM_SCENARIO=traccia`): la 1.7.0 si collauderà
  sul collegamento vero, blocchi in auto compresi, invece che su un modello immaginato.

### Bitrate in P2P
- **Uno svuotamento della coda non abbassa più il bitrate se il collegamento consegna quanto si spedisce**: in P2P
  diretto è un blocco della radio, non un bitrate troppo alto, e tagliare non lo evita (nei test della 1.6.2 gli
  svuotamenti continuavano allo stesso ritmo anche a 1 Mbit/s). In LAN e via relay come prima.
- **La coda alta che dura abbassa il bitrate solo se il consegnato resta sotto il 97%** di quanto spedito: nei test
  della 1.6.2 scattava anche con il 100–113%, perché sul 5G vero gli episodi di ritardo della radio durano più di
  600 ms.
- La riga «Bitrate ridotto dalle statistiche» conta anche gli svuotamenti che non hanno tagliato.

### Audio con CarPlay
- **L'audio non sparisce più per mezzo minuto in auto**: il renderer audio di iOS butta via l'audio già in coda quando
  cambia la velocità di riproduzione con CarPlay e AirPlay, e Phantom la ritoccava di continuo (±0,5%) per seguire
  la deriva tra gli orologi di Android e iPhone. Con queste uscite la correzione ora è spenta; dopo uno svuotamento
  automatico (anche al cambio di uscita) l'audio riparte subito invece di restare muto finché il buffer non se ne
  accorgeva; il ritardo dell'uscita (centinaia di ms con CarPlay e Bluetooth) entra nell'anticipo con cui si
  consegnano i pacchetti.
- Diario dell'iPhone: uscita audio e suo ritardo all'avvio e a ogni cambio, svuotamenti automatici.

### Sviluppo
- Protocollo: `ControlCommand::NetProbe` (16), `Message::Probe` (tipo 17), `caps::NET_PROBE`; host e client più
  vecchi si riconoscono e non la usano.
- Core: modulo `probe` (`ProbeRecorder`, `DeliveryTrace`), `Host::probe_datagram`/`net_probe_active`,
  `Client::request_net_probe`/`net_probe_progress`/`net_probe_report`, `RateController::drain_justified`,
  `PERSISTENT_RATIO`, `CutCounters::drain_spared`. FFI: `PhantomHost::start_net_probe` (thread nativo),
  `net_probe_active`, `net_probe_sent`; `PhantomClient::request_net_probe`, `net_probe_progress`, `net_probe_report`.
- `phantom-netsim`: `DeliveryOpportunities`, collegamento a opportunità di consegna (stile Mahimahi) con coda, blocchi
  e traccia che si ripete. Banco: `from_trace`, test `recorded_trace_replays_in_the_bench`.

## [1.6.2] - 2026-12-07

Correzioni guidate dai test della 1.6.1 (05–07/12). Sul 5G la 1.6.1 aveva tolto le perdite e allargato la finestra
del trasporto (mediana 67–121 KB contro 5–35), ma il bitrate restava a 1,0–1,7 Mbit/s con 9–12 svuotamenti al minuto,
come con la 1.6.0. La causa era nel controllo del bitrate, non nella rete: il banco di prova ora la riproduce.

### 5G e P2P
- **Il bitrate non resta più al minimo sul 5G**: il controllo scendeva ogni volta che la coda stimata dai ping superava
  60 ms, portando il bitrate a poco meno della velocità di consegna degli ultimi 200 ms. Sul 5G il RTT oscilla di
  decine di ms anche a collegamento scarico (l'HUD mostrava una «coda» di 12–29 ms a 1 Mbit/s) e la radio si blocca
  per qualche centinaio di ms; e con lo schermo fermo l'encoder non produce frame, quindi la velocità di consegna era
  quasi zero. Ogni falso allarme portava il bitrate al minimo, e per risalire serviva una coda sotto 8 ms, che sul 5G
  non c'è quasi mai. Ora l'host confronta quanto ha spedito con quanto il client ha ricevuto (su 1,5 s): in P2P diretto
  la coda alta abbassa il bitrate solo se il collegamento non consegna quanto si spedisce o se resta alta per 600 ms;
  a schermo fermo e durante un blocco della radio si aspetta senza tagliare; la discesa va alla velocità di consegna
  della finestra lunga; con la consegna al passo si sale anche con una coda moderata (fino a 35 ms). In LAN e via relay
  la coda alta resta congestione come prima, salvo schermo fermo e blocchi. Sul banco, 5G come nei test della 1.6.1:
  bitrate medio da 1,6 a 11,5 Mbit/s, sopra la soglia dei 720p dal 5% al 67% del tempo; Wi-Fi di casa con un contenuto
  da telefono da 7,3 a 13,1 Mbit/s.
- **Niente più tempeste di svuotamenti con i keyframe grandi**: ad alto bitrate un keyframe può superare la soglia della
  coda di invio P2P; ogni keyframe faceva ripartire uno svuotamento, che ne chiedeva un altro (sul banco, dopo un
  ritorno dal background a 19,5 Mbit/s, 10 svuotamenti in 3 s e nessun frame mostrato). Ora uno svuotamento subito dopo
  un keyframe troppo grande abbassa il bitrate quanto basta perché il keyframe occupi al massimo il 60% della coda.
  Sul banco (5G): svuotamenti da 18 a 4, keyframe da 23 a 7, latenza p50 da 74 a 58 ms.
- **Log dei tagli del bitrate**: una riga «Bitrate ridotto dalle statistiche» dice quante volte il bitrate è sceso per
  coda, perdite o svuotamenti, quanti allarmi della coda sono stati ignorati e quanto del traffico spedito è arrivato.

### Ritorno in LAN
- **Una sessione partita in 5G torna in LAN rientrando a casa**: il diario della 1.6.1 diceva «non c'è un indirizzo LAN
  salvato» anche con l'indirizzo salvato, perché in 5G la scelta dei candidati toglieva del tutto la LAN. Ora la LAN
  resta in fondo alla lista (non viene provata finché l'iPhone è solo su rete cellulare) e serve per il ritorno a casa;
  quando risponde, la riconnessione prova la LAN per prima (prima sarebbe ripartita dal P2P).

### Altro
- Il log «Rete in affanno» non mostra più valori come «congestioni 18446744073709551605»: in P2P i contatori sono la
  somma dei percorsi e possono scendere quando uno si chiude.

### Sviluppo
- Banco `e2e_transport`: scenario «5G reale (05–07/12)» con episodi di ritardo della radio su andata e ritorno e jitter
  dell'uplink sulle conferme; contenuto da telefono (schermo a tratti fermo, a tratti con piccoli cambiamenti, a tratti
  in movimento), anche per Wi-Fi, P2P a casa, relay e LAN stretta; la timeline mostra la coda vista dal client; test
  `jittery_cellular_with_a_phone_screen_is_not_stuck_at_the_minimum`. Con la 1.6.1 il nuovo scenario dà 1,6 Mbit/s medi,
  come i log.
- Controllo del bitrate: `rate::judge_paced`, `Pace`, `CutCounters`, `RateController::note_sent`,
  `set_jitter_tolerant`, `on_oversized_keyframe`; `VideoSender::payload_sent`; nell'FFI `PhantomHost::rate_cuts`.

## [1.6.1] - 2026-12-04

Correzioni per la rete mobile e per il P2P, guidate dai test del 30/11–02/12. Il banco di prova ora riproduce quei log
(stesso bitrate di 1,0–1,7 Mbit/s senza le correzioni).

### P2P e 5G
- **Il trasporto P2P non si strozza più con le perdite del Wi-Fi**: il controllo di congestione della libreria P2P
  (BBR v3 di iroh) riduce la finestra d'invio quando in un giro si perde più del 2% del traffico. A bitrate basso basta
  un solo pacchetto perso, e il Wi-Fi del powerline a cui è attaccato il telefono ne perde 4–6 al secondo a qualunque
  velocità: la finestra scendeva a 5–35 KB (in LAN ~750 KB) e il bitrate restava al minimo. Nei test del 02/12: 1,0
  Mbit/s fisso per 35 minuti su 5G, 1,7 Mbit/s medi a casa via P2P contro 13,4 in LAN sulla stessa rete. Ora in P2P il
  trasporto ha un minimo di ritmo e di finestra legato al bitrate che Phantom ha deciso (2 volte tanto, finestra di
  almeno 32 KB); la congestione vera la gestisce il controllo del bitrate, che abbassa l'obiettivo e con lui il minimo.
  Sul banco: 5G con perdite da 1,1 a 13,3 Mbit/s, latenza p50 da 960 a 72 ms, frame consegnati da 340 a 2400 su 2700;
  casa via P2P da 1,4 a 19,8 Mbit/s.
- **Un blocco della radio non abbassa il bitrate**: quando la coda di invio si riempie, l'host guarda se nei due
  secondi prima è rimasta ferma (piena e senza uscite per almeno 250 ms: un blocco della rete) o se usciva solo più
  piano del bitrate (poca banda). Nel primo caso salta i frame come prima ma non abbassa il bitrate. Nel log «Rete in
  affanno» indica quanti svuotamenti sono stati per un blocco della rete.

### Altro
- **Parità stabile**: il gruppo di parità passava da 10 a 3 o 5 e tornava a 10 dopo 1–2 s, di continuo. Ora dopo un
  cambio non si torna indietro prima di 8 s (nella stessa direzione sì: perdite in aumento stringono subito).
- **Ritorno in LAN tracciato**: in P2P l'iPhone prova ogni 20 s l'indirizzo LAN del telefono, ma i tentativi falliti
  non lasciavano traccia (il 02/12 a casa si è rimasti in P2P senza sapere perché). Ora il diario dice quale indirizzo
  prova, perché non risponde (primi tre tentativi, poi uno ogni dieci) o che per quel dispositivo non c'è un indirizzo
  LAN salvato.

### Sviluppo
- Banco `e2e_transport`: il mittente modellato reagisce alle perdite come BBR v3 (tetto alla finestra oltre il 2% per
  giro, risalita dopo 2,5 s), più gli scenari «5G con perdite (02/12)» e «casa via P2P» e il test
  `lossy_p2p_is_not_strangled_by_the_transport`.

## [1.6.0] - 2026-11-25

Comprende le correzioni preparate come 1.5.1 (mai pubblicata) e il lavoro sul 5G.

### 5G e ritorno dal background
- **Video subito al ritorno dal background**: in pausa il trasporto vede passare solo l'audio e il suo controllo di
  congestione (BBR) «dimentica» la banda; al ritorno la finestra d'invio era di pochi KB e il primo frame arrivava
  dopo ~5 s (una delle cause dei «0 fps»). Ora, per i 3 s della ripresa, il trasporto ha un minimo di ritmo e di
  finestra pari al bitrate di prima della pausa, poi decide di nuovo BBR da solo. Sul banco di prova 5G: primo frame
  dopo 0,3 s invece di 5,5 s, frame saltati dimezzati, bitrate medio da ~7–10 a ~13 Mbit/s. In background non costa
  nulla.
- **Fine delle ritrasmissioni inutili**: l'iPhone chiedeva di rimandare i pezzi di un frame dopo soli 3 ms di
  silenzio, ma con il ritmo d'invio del trasporto, a bassa banda o con il jitter del 5G i pezzi arrivano più distanziati
  e venivano chiesti pezzi solo in ritardo: sul banco le ritrasmissioni erano il 42% dei pacchetti su 5G e il 65% su
  un relay lento, con quasi nessuna perdita vera, e la coda in più causava altri problemi. Ora un pezzo mancante si
  chiede subito solo se è già arrivato qualcosa spedito dopo (i pacchetti viaggiano in ordine: allora è perso
  davvero), altrimenti dopo 60 ms. Ritrasmissioni all'1%; sul 5G simulato il bitrate medio sale da ~10 a ~16 Mbit/s.
- **Un blocco della radio non è una perdita**: se dalla rete non arriva nulla per 50 ms (nemmeno l'audio, che passa
  ogni ~21 ms) l'iPhone non chiede ritrasmissioni e non dà per persi i frame in arrivo; finito il blocco arriva tutto e
  il video riparte senza keyframe.
- **Apertura della sessione su collegamenti lenti**: la tolleranza dei primi secondi ora vale solo per i ritorni dal
  background; all'apertura, su un relay lento, il video poteva restare fermo ~5 s.

### Correzioni
- **Video fermo a 0 fps al ritorno dal background**: durante la pausa il telefono Android poteva addormentarsi (display
  spento, niente da catturare), oppure l'encoder ripreso non riceveva frame finché lo schermo restava fermo. Ora al
  ritorno dell'iPhone l'host risveglia il telefono (Root e Shizuku; se lo schermo fisico era spento con «Schermo Off»
  lo rispegne subito dopo) e riparte con encoder e display virtuale nuovi, che producono subito un keyframe.
- **Ritardo di 240 ms in LAN**: lo schermo del Redmi va a 120 Hz e mandava fino a 120 frame al secondo a un encoder
  configurato per 60, che ne regge ~70 a 864×1920; i frame in più si accodavano (232 ms di «codifica» nella
  diagnosi). Ora la sorgente scarta i frame oltre la frequenza dell'encoder (Android 10+).

### 5G e P2P
- **Niente più qualità al minimo dopo ogni ritorno**: dopo il background il trasporto riparte con una stima bassa
  della banda (ha visto passare solo l'audio) e il primo keyframe riempiva la coda: svuotamento, frame saltati e
  bitrate al minimo per minuti. Ora per 3 s dopo ogni ritorno la coda può arrivare a 1,2 s e né gli svuotamenti né le
  statistiche dell'iPhone abbassano il bitrate (in pausa il controllo osserva soltanto).
- **Blocchi della radio assorbiti**: in P2P diretto la coda tiene fino a ~500 ms di video (prima 250 ms) e uno
  svuotamento isolato non abbassa più il bitrate; due in meno di 20 s sì. Via relay resta tutto come prima.
- **Bitrate minimo in P2P da 0,6 a 1 Mbit/s**: a 0,6 anche 540p diventa un mosaico.
- **Parità più stabile**: torna a 1 pacchetto ogni 10 solo con due statistiche congestionate di fila (su 5G cambiava
  ogni pochi secondi e riempiva il log).

### iPhone
- **Meno consumi**: il timer della sessione girava sempre a 250 Hz, anche senza toccare lo schermo e con l'app in
  background. Ora va a 250 Hz solo con le dita sullo schermo, a 100 Hz senza tocco e a 20 Hz in background.

### Sviluppo
- Nuovo banco di prova `e2e_transport` con il mittente QUIC modellato (coda dei datagrammi, finestra e ritmo alla BBR
  con la stima della banda che scade quando passa poco traffico): riproduce il comportamento dei log reali del 5G e
  ha i suoi test (ritorno dal background, relay lento, 5G con blocchi, LAN). Il vecchio banco non lo vedeva.
- Lo scarto alla sorgente (coda d'invio troppo lunga) è passato dall'FFI al core (`Host::plan_frame`), così app e
  banco di prova usano la stessa logica.
- Il log del Redmi elenca, una volta, i parametri dell'encoder utili al recupero senza keyframe (LTR): serve per la
  prossima voce della roadmap.

## [1.5.0] - 2026-11-24

### Correzioni
- **Video fermo per un minuto con la rete perfetta**: dopo una raffica di perdite QUIC riporta la dimensione massima
  dei pacchetti a 1200 byte per 60 s, ma il video continuava a essere spezzato in pezzi da ~1400 byte decisi
  all'inizio della sessione, e ogni pezzo veniva rifiutato. Ora la dimensione dei pezzi segue il massimo attuale,
  frame per frame. Nel log gli invii rifiutati per questo motivo sono contati a parte («troppo grandi»).
- **Meno scatti per i blocchi brevi del Wi-Fi**: in LAN la coda di invio assorbe fino a ~600 ms di video invece di
  ~250 ms (coda QUIC da 2 MiB invece di 512 KiB). Un blocco della radio di qualche centinaio di ms non butta più via
  i frame e non costringe a un keyframe: finito il blocco, il Wi-Fi smaltisce l'arretrato in pochi millisecondi. In
  P2P la soglia resta di ~250 ms.
- **Qualità più stabile**: dopo uno stallo il bitrate scende del 15% invece del 25%; la risoluzione scende dopo 6 s
  di rete scarsa (prima 3 s) e risale dopo 20 s di rete buona (prima 8 s), e non cambia mai più di una volta ogni 30
  s. Prima si passava da 720p a 1080p e ritorno anche 11 volte in 45 minuti, con un piccolo fermo a ogni cambio.
- **Niente più risalite a vuoto**: se dopo una salita a 1080p bisogna riscendere entro 2 minuti, il tentativo
  successivo aspetta 2 minuti di rete buona, poi 4, 8, fino a 10; restare 5 minuti sul gradino raggiunto cancella la
  penalità. Nei test del 24/11 la risoluzione era cambiata 21 volte in un'ora, sempre a minuti di distanza. Il log
  dice quanto si aspetterà prima della prossima salita.
- **Parità adattiva**: il pacchetto di parità (che ricostruisce un pezzo perso senza aspettare la ritrasmissione)
  passa da 1 ogni 10 a 1 ogni 5 o 3 quando il client riporta perdite sparse con la coda bassa (5G, relay), e torna a
  1 ogni 10 dopo 10 s di rete pulita o subito alla prima congestione. Sul simulatore, con il 4% di pacchetti persi:
  83% di frame consegnati invece di 63%, un terzo di keyframe in meno.
- **Log più pulito**: le connessioni P2P in arrivo con il primo pacchetto illeggibile (rumore di rete, innocuo)
  finivano nel log una per una, 52 in un giorno; ora c'è un riepilogo all'ora.

### Background e avvio
- **Silenzio in background**: uscendo dall'app l'audio di Android tace (prima si sentiva finché non si toglieva con
  «Audio off»). La sessione resta collegata; al ritorno l'audio riprende come lo si era lasciato. Chi vuole
  continuare ad ascoltare attiva «Audio in background» nelle impostazioni dell'iPhone.
- **Video in pausa in background**: l'iPhone chiede al telefono Android di smettere di mandare il video e di
  sospendere l'encoder finché l'app non torna in primo piano; al ritorno il video riparte subito da un keyframe.
  Prima il video continuava ad arrivare e veniva buttato: su 5G anche ~1 GB all'ora. La pausa si rinnova ogni
  secondo e scade da sola dopo 3 s, quindi non resta mai appesa.
- **Avvio automatico dell'host** (opzione nell'app Android): all'accensione e dopo un aggiornamento dell'app l'host
  parte da solo in modalità Root, e in Shizuku se Shizuku è già attivo (lo aspetta fino a 45 s). Se non può partire
  da solo, una notifica apre l'app.
- **Limiti di qualità dell'encoder** (Android 12+): QP tra 12 e 45, per non sprecare bit su una schermata ferma e
  non scendere a blocchi grossi nelle scene complesse.

### P2P
- **Ritorno automatico in LAN**: in P2P l'iPhone riprova ogni tanto l'indirizzo di casa e, se risponde, si ricollega
  in LAN (prima ci si restava, con qualità peggiore). Se il ritorno fallisce, riprova più di rado (fino a 5 minuti).
- **Diretto o relay nell'HUD**: accanto a «P2P» compare se il percorso è diretto o passa dal relay.
- Il log dell'host registra ogni svuotamento della coda e i frame saltati, anche quando non ci sono pacchetti
  scartati: prima un crollo della qualità in P2P non lasciava traccia.

### iPhone
- **Diagnosi in un tocco**: dal pannello della HUD, «Diagnosi» prepara un file con iPhone e versione, telemetria, il
  diario della sessione (connessioni, errori, cambi di rete, background), l'ultima chiusura inattesa e il **log del
  telefono Android**, chiesto all'host durante la sessione. Si condivide con il foglio di sistema (Messaggi, Mail,
  File…).
- **Pannello della HUD compatto**: alto quanto il contenuto (prima occupava quasi tutto lo schermo), griglia senza
  tasti isolati, telemetria più fitta; il lato della HUD si cambia dalla griglia e «Termina la sessione» ha una riga
  sua.

### Protocollo
- Nuovo messaggio `HostLog` (log dell'host a pezzi) e comando `SendLog`, negoziati con la funzione `HOST_LOG`: con
  versioni precedenti la diagnosi funziona lo stesso, senza il log di Android.
- Nuovi comandi `PauseVideo`/`ResumeVideo`, negoziati con la funzione `VIDEO_PAUSE`; con un host più vecchio
  l'iPhone non li manda e il video in background viene scartato come prima.
- La dimensione del gruppo di parità può cambiare da un frame all'altro (il ricevitore la legge già da ogni pacchetto).

### Documentazione
- README riscritto: funzioni, architettura con schema, badge, requisiti, installazione, modalità, uso, prestazioni,
  sviluppo, CI e release, risoluzione dei problemi, privacy e crediti.

## [1.4.0] - 2026-11-23

### Raggiungibilità dell'host
- **Una connessione andata male non spegne più l'host**: se un handshake in arrivo falliva (es. «authentication
  failed» dopo un blackout o un cambio di rete) il P2P, e allo stesso modo la LAN, smettevano di accettare connessioni
  fino al riavvio dell'host. Ora l'errore riguarda solo quella connessione.
- **P2P da fuori casa più affidabile**: l'handshake di una connessione in arrivo aveva solo 400 ms per completarsi;
  via relay o con il 5G spesso non bastavano e la connessione veniva abbandonata. Ora ha 10 s.
- **P2P che si ripara da solo**: ogni 15 s l'host controlla di essere collegato al relay. Se non lo è, lo scrive nel
  log, chiede a iroh di ricontrollare la rete e dopo 3 minuti riapre l'endpoint (stesso ID, nessuna nuova
  associazione). Se il P2P non parte, riprova con attese crescenti invece di arrendersi.
- **Annuncio in LAN rifatto dopo un cambio di rete** (Wi-Fi che torna dopo un blackout, router riavviato), così
  l'iPhone ritrova il telefono a casa.
- Con Shizuku/Root: l'app viene esclusa dal risparmio batteria (Doze) e si prova a forzare il Wi-Fi a bassa latenza
  (risparmio energetico della radio spento). Su alcune ROM il secondo comando richiede root: l'esito è nel log.

### iPhone
- **Nuova HUD laterale**: una linguetta fissa a metà schermo sul bordo, con stato, FPS e Indietro/Home/Recenti sempre a
  portata. Toccandola o trascinandola verso il centro si apre un pannello con tutti i controlli e la telemetria; si
  chiude toccando fuori, trascinandolo verso il bordo o con la freccia. Il lato (destra o sinistra) si sceglie dal
  pannello e viene ricordato.
- **La sessione resta aperta in background**: aprendo un'altra app o bloccando lo schermo l'audio continua e la
  connessione resta attiva; il video si ferma e riparte da un keyframe al ritorno. Prima la sessione cadeva e si
  riconnetteva ogni volta.
- **Niente più falso «l'app si è chiusa all'improvviso»** dopo averla chiusa dalle app recenti.

### Diagnosi
- La riga «Rete in affanno» riporta anche le statistiche QUIC degli ultimi 5 s (RTT, finestra di congestione,
  pacchetti persi, eventi di congestione, percorso via relay): servono a capire se gli stalli vengono dal Wi-Fi o dal
  controllo di congestione.

## [1.3.3] - 2026-11-22

### Correzioni
- **Scatti periodici sull'iPhone**: la ricerca Bonjour accendeva AWDL (la radio peer-to-peer di AirDrop) e restava
  attiva per tutta la sessione, perché la schermata di streaming non chiude la Home. Con AWDL il Wi-Fi dell'iPhone
  salta di canale a intervalli regolari: picchi di latenza, coda di invio piena sull'host e un keyframe a ogni
  svuotamento (nei test della 1.3.2: 1902 pacchetti scartati e 138 keyframe in pochi minuti in LAN). Ora la ricerca
  usa solo la LAN e si ferma quando parte lo streaming.
- **La qualità torna a 1080p**: una volta scesa a 720p non risaliva più, perché la qualità adattiva vedeva il
  bitrate già limitato al tetto utile di 720p. Ora vede quello concesso dalla rete; l'encoder resta limitato.
- **Schermo spento da remoto con Shizuku/Root su Android 14–17** (prima «ok=false»): i display fisici si spengono
  come fa scrcpy, caricando `DisplayControl` con la sua libreria di sistema; `requestDisplayPower` resta solo come
  ultimo ripiego. Se non riesce, il log spiega perché.
- Il log dell'host non mostra più il falso errore «thread 'phantom-p2p' panicked … android context was not
  initialized»: era un tentativo di leggere i DNS di sistema, già gestito con un ripiego.

### Prestazioni
- Quando la coda di invio dell'host si deve svuotare, il bitrate scende subito e si fissa un tetto che si rialza piano:
  uno stallo ricorrente della rete porta il bitrate a un livello che regge, invece di un keyframe ogni pochi secondi.
- L'obiettivo del controllo di rete non sale più oltre il bitrate utile della risoluzione massima (prima arrivava a
  32 Mbit/s con l'encoder fermo a 15), così le riduzioni hanno effetto immediato.

## [1.3.2] - 2026-11-22

### Correzioni
- **Shizuku e Root su Android 14–17** (es. PixelOS Android 17): l'host non partiva per
  `NoSuchMethodException: DisplayControl.createDisplay`. La cattura dello schermo usa ora
  `DisplayManager.createVirtualDisplay` (la stessa tecnica di scrcpy), con ripiego sul metodo precedente per Android
  10–13. Il worker prepara un ambiente «da app» minimo (contesto `com.android.shell`) richiesto da Android recenti.
- **Audio con Shizuku su Android 17**: risolta la `NullPointerException` («Audio non disponibile… solo video»). Se il
  sistema rifiuta comunque la creazione standard, l'audio viene aperto per via diretta come fa scrcpy.
- **Modalità Standard/Accessibilità che si staccava** quando la qualità si adattava alla rete o il telefono ruotava
  (`SecurityException: Don't re-use the resultData`): da Android 14 la proiezione ammette un solo display virtuale,
  che ora viene creato una volta e poi solo ridimensionato.
- Schermo spento da remoto su Android 15+ con l'API di sistema `requestDisplayPower`.
- Il log «Qualità adattata alla rete» mostra il bitrate con un decimale (prima «0 Mbps» sotto 1 Mbit/s).

### Novità
- **iPhone: Indietro, Home e Recenti nella pillola compatta** (quella con solo gli FPS), con un leggero feedback
  aptico: non serve più tenere aperta tutta la HUD per navigare quando le gesture dell'iPhone chiuderebbero Phantom.

### Prestazioni
- Encoder Qualcomm (Snapdragon): attivata la modalità a bassa latenza del produttore; il log indica l'encoder usato.
- iPhone: più tempo alla connessione LAN prima di passare al P2P (2–2,5 s invece di 1,3–1,6 s) e indirizzo LAN
  salvato aggiornato quando Bonjour trova il telefono su un IP nuovo, così a casa non si finisce sul P2P (più lento).

## [1.3.1] - 2026-11-21

### Correzioni
- **Risoluzione**: su schermi verticali l'encoder applicava i suoi limiti «orizzontali» (es. 1920×1088) e il video
  usciva a 488×1088. Ora i limiti valgono per lato lungo/corto: sul Redmi Note 11 Pro 5G si passa a 864×1920 o più.
- **Niente più tempeste di keyframe**: quando la rete non regge, l'host salta i frame finché la coda di invio si
  svuota e riparte da un solo keyframe (prima ne chiedeva uno per ogni pacchetto perso: centinaia in pochi minuti in
  P2P, con RTT oltre il secondo).
- **Bitrate legato alla risoluzione**: al massimo ~0,15 bit per pixel in HEVC (≈15 Mbit/s a 864×1920 60 fps) invece
  di 32 Mbit/s fissi, che saturavano il Wi-Fi senza migliorare l'immagine.
- P2P: bitrate minimo 0,6 Mbit/s (era 1,5) per restare fluidi anche su relay lenti.
- HUD: nuovo contatore «saltati» (frame non spediti per svuotare la coda).

## [1.3.0] - 2026-11-20

### Novità
- **Modalità Shizuku**: controllo completo del telefono senza root (tocco multi-dito, tastiera, schermo spento,
  audio di sistema su Android 12+). Shizuku si avvia dal telefono con il Debug wireless.
- **Controllo con Accessibilità** in modalità Standard: tap, swipe, pinch, tasti di sistema e testo nei campi, senza
  root né Shizuku (i gesti partono quando si alza il dito).
- **Tasti di sistema** nell'HUD dell'iPhone: Indietro, Home, Recenti, Notifiche, Screenshot, Blocca, Volume, come
  comandi veri (non più scorciatoie da tastiera).
- **Telemetria nell'HUD**: fps dell'encoder e ricevuti, latenza dalla cattura (mediana e p95), tempo di codifica,
  RTT, coda, bitrate reale e obiettivo, coda di invio dell'host, perdite, keyframe, stato dell'audio e stato termico.
- **Qualità adattiva**: con poca banda si scende a 720p o 540p invece di sgranare il 1080p, e si risale da soli.
- **Intra-refresh** opzionale (sperimentale) per evitare i picchi dei keyframe.
- Esportazione dei log dall'app Android (Diagnostica → Esporta log).

### Miglioramenti
- Audio: la deriva tra gli orologi di Android e iPhone si corregge variando impercettibilmente la velocità invece di
  saltare.

## [1.2.1] - 2026-11-20

### Correzioni
- Audio continuo: buffer anti-jitter nel core, cattura Android a priorità audio con istanti dal conteggio dei
  campioni, `AudioSpecificConfig` ripetuto, ogni pacchetto audio spedito due volte.

## [1.2.0] - 2026-11-20

### Miglioramenti
- Trasporto QUIC con BBR e coda di invio 512 KiB, Wi-Fi a bassa latenza sul telefono, encoder adattato al SoC
  (risoluzione esatta, fps realistici), APK release non debuggable, invio dei frame in una sola chiamata FFI.

### Correzioni
- iPhone: un frame scartato dal decoder chiede subito un keyframe invece di lasciare l'immagine rovinata.
