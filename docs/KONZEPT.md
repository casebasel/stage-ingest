# Stage Ingest – Konzept

Stand 07.10.2026. Entschieden von Marlon im Grill-Me mit der Stage-Session. Begriffe wie in der Systemkarte (`casebasel/stage-system`, `BEGRIFFE.md`): Dreh (ein Ort an einem Tag, mehrere pro Tag), Drehort, Plate, Take, Clip, Karte, Reel, Freigabe, Entwerten, Bericht, HDRI, Ada.

**Öffentliches Repo:** Hier stehen keine Schlüssel, Token, Studio-IPs, Hostnamen oder internen Pfade. Alles Ortsabhängige (Ziele, NAS, Supabase, Stage-Server, Ada) kommt aus einer **lokalen Einstellung** pro Rechner, nie aus dem Code.

## 1. Zweck

Speicherkarten Byte für Byte mit Beweis kopieren und alles eines Drehs in eine VFX-taugliche Ordnerstruktur zusammenführen: Kamera-Originale, Plates mit Referenzen und HDRI, Ton, Berichte, Metadaten. Stage Ingest macht den **ganzen Import der Plate-Assistant-Daten**; der Plate Assistant baut keinen eigenen.

## 2. Aufbau

| Teil | Technik | Läuft auf |
| --- | --- | --- |
| **Stage Ingest** (App) | Tauri 2, Kern in Rust (Kopieren, Prüfen, MHL, Bericht), Oberfläche in React | Mac und Windows, eine Codebasis |
| **HDRI-Dienst** | eigener Dienst im selben Repo (Merge, Stitching, EXR; später KI-Stufen) | Ada (RTX 6000 Ada, 48 GB) |

Vorbilder zum Anschauen (nur lesen, nichts ungeprüft übernehmen): Sluice (MIT, Rust, Freigabe-Urteile, MHL), o/COPY (mehrere Ziele, ASC MHL), ASC-MHL-Referenz (`ascmitc/mhl`), Offloader, BitMatch, OffloadKit. Updates und Releases wie Syncomat.

## 3. Kopieren und Prüfen (immer voll, kein schneller Modus)

1. Die Karte wird **genau einmal gelesen**; beim Lesen wird **XXH3-128** gerechnet, optional zusätzlich **MD5**.
2. Die gelesenen Blöcke gehen **gleichzeitig an alle Ziele** (NAS, externe Platten).
3. Danach wird **jedes Ziel komplett zurückgelesen, am Zwischenspeicher des Betriebssystems vorbei** (unbuffered/direct I/O), und gegen die Quell-Prüfsumme verglichen.
4. Abweichung, Lesefehler, fehlende oder zusätzliche Datei → das Ziel ist nicht gültig, die Karte nicht freigegeben. Kein stilles Weitermachen.
5. Ein laufender Kopiervorgang wird **nie** unterbrochen, auch nicht durch ein Update.

**Simulation (`kern/tests/simulation_kopie.rs`, Marlon 17.10.2026: „da darf wirklich kein Fehler passieren“).** Zufällige Karten gehen durch den echten Ablauf (`ablauf::sichern`). Sie enthalten Clips, ARRIRAW-Bildordner, Begleitdateien, Dateien des Betriebssystems, leere Ordner und Grössen an den Blockgrenzen. Gestört wird so:
- Abbruch mitten im Kopieren,
- halb geschriebener Lauf mit `…ingest-teil`,
- weitergedrehte Karte (Ergänzen),
- frühere Kopie nachprüfen, auch verfälscht,
- Karte mit verändertem Clip,
- Bitfehler zwischen Schreiben und Zurücklesen,
- Karte liefert beim zweiten Lesen anderes,
- zwei Ziele auf derselben Platte,
- endgültiges Löschen eines Clips.

Geprüft wird:
- Freigabe genau dann, wenn genug unabhängige Kopien Byte für Byte der Karte gleichen.
- Eine gestörte Kopie zählt nie.
- Eine frühere Kopie wird nie überschrieben.
- Nach einem Abbruch sind nur neu begonnene Ziele weg.
- Jede gute Kopie besteht ihre ASC-MHL-Historie, eigene Prüfung und Referenz `ascmhl verify`.

Stand 17.10.2026: 2000 Karten ohne Fehler (`SIM_KOPIE_ANZAHL=2000 ASCMHL_DEBUG=<ascmhl-debug> cargo test -p ingest-kern --release --test simulation_kopie -- --nocapture`).

## 4. Freigabe und Entwerten

- **„Sicher zum Formatieren“** erst, wenn die Karte an mindestens **N unabhängige Kopien** geprüft geschrieben ist. N ist im Ingest einstellbar (nicht am Projekt), Standard **2**.
- **Unabhängig** heisst: verschiedene physische Platten. Zwei Ziele auf derselben Platte (gleiche Seriennummer) zählen als eine Kopie.
- **NAS** (SMB) zählt als eine unabhängige Kopie, mit Hinweis im Bericht: den Zwischenspeicher des NAS kann keine App umgehen (Marlon, 07.10.2026).
- **Entwerten** (zweiter, bewusster Klick nach der Freigabe): nur den Kopf des Dateisystems löschen, damit Amira/ALEXA Mini beim Einlegen das Formatieren anbieten. Die Kamera braucht ihr eigenes ARRI-UDF; Stage Ingest formatiert nie selbst.
- **Entwerten bleibt ausgeschaltet**, bis es an einer Ersatzkarte an der echten Amira getestet ist (Phase 0).

## 5. Ordnerstruktur

Kamera-Originale **1:1 wie auf der Karte**, mit ASC MHL. Plates verweisen auf Clips, Clips werden nie doppelt abgelegt.

```
<KURZNAME>/<Datum>_<Dreh>/
  01_KAMERA/<Reel>/          Karte 1:1 + ascmhl/
  02_PLATES/P003_Name/       plate.json (Verweise auf Clips), Referenzfotos, HDRI
  03_TON/
  04_BERICHTE/               PDF-Berichte, Verlauf
  05_METADATEN/              ALE pro Karte, Bewegungs-/Objektivdaten pro Clip (ART CMD)
  07_RENDER/                 Renders aus Unreal (gehört der Stage)
```

**`07_RENDER/` (Stage, von Marlon bestätigt am 17.10.2026):** Das Plugin der Stage (0.18.0) legt Renders aus Unreal unter `07_RENDER/<Clipname>_<Sequence>.mov` ab, ohne Clipnamen `<Slate>_T<NN>_<Sequence>.mov`, nie überschrieben. Es findet die Ablage über die Merkdatei des Ingest und den Drehordner über `karte.speicherort` (bevorzugt der des Aufnahmetags), sonst nach derselben Regel wie der Ingest. Stage Ingest schreibt nie in `07_RENDER/` und zählt es nicht zur Karte.

Die Struktur ist von Marlon bestätigt (07.10.2026) und gebaut (`kern/src/struktur.rs`); ohne Projekt und Dreh kommt die Karte direkt in den Zielordner. **NAS-Ziel:** ein eigenes Footage-Dataset auf den Festplatten, z. B. `Footage/<KURZNAME>/<Datum>_<Dreh>/` (ohne Kunde). Projekte kommen aus der gemeinsamen Supabase und sind in allen drei Apps verwaltbar (Systemkarte 58963fa). Der genaue Pool-Pfad steht in der lokalen Einstellung.

## 6. Zuordnung Clip ↔ Take

1. **Exakt über die Kamera:** Der Plate Assistant schreibt vor der Aufnahme Szene/Take per ARRI CAP in den Clip und speichert den Clipnamen per CAP am Take. Stage Ingest prüft beides gegeneinander.
2. **Nur, was sicher ist (Marlon, 17.10.2026: „Es handelt sich um eine Ingest-Software, da darf kein Fehler passieren“).** `soll::abgleichen` (`kern/src/soll.rs`) ordnet automatisch nur in dieser Reihenfolge zu, eindeutig in beide Richtungen (hat ein Take mehrere Kandidaten oder beanspruchen zwei Takes denselben Clip, kommen alle Beteiligten nach „Zu klären“):
   1. **QR der Klappe im Bild** (`PA:<take.id>`, `src-tauri/src/qr.rs`: erste und letzte 8 s über ART CMD). Zwei verschiedene QR im Clip → nie automatisch; widerspricht der QR dem Namen von der Kamera, kommen beide nach „Zu klären“.
   2. **Clipname von der Kamera:** `take.clip` mit `kamera.quelle = cap`, und der Clip beginnt mit dem Timecode beim REC (`start_tc`, ±2 s; bei CAP stets gleich). Ein `take.clip`, das der Ingest beim Zuordnen von Hand schreibt, ist keine Bestätigung, wenn der Clip woanders beginnt (Treppenhaus Take 8: REC 15:13:24:23, von Hand C012 mit 15:14:38:11); der Name eines Platzhalters auch nicht (`plate::name_bestaetigt`).
   3. **Take-ID in Info 1** (`PA:`/`ST:` + ULID, `kern/src/kennung.rs`): nur mit bestätigtem REC, nur der erste Clip mit dieser ID, und nur, wenn der Slate auf dieser Karte wechselt (der erste Clip einer Karte kann den Slate der vorigen tragen: die Kamera ohne Verbindung behält ihn über den Kartenwechsel). Nicht, wenn der Take schon einen Clip auf einer anderen Karte hat (`vergeben` aus der Datenbank) oder die Zeit dagegen spricht.
   4. **Timecode:** Überlappung mit Start und Ende des Takes (Stage-CSV), oder der Timecode beim REC (CAP) auf ±2 s am Start eines Clips, auch wenn der Name nicht ankam; nur Clips der Kamera mit CAP (eine zweite Kamera hat ihren eigenen Timecode) und nur, wenn die Klappe am Tag der Karte liegt.
   5. **Zeitfenster der Klappe:** Versatz o = Timecode minus iPhone-Uhr; jedes sichere Paar grenzt ihn ein (Aufnahme beginnt nach der Klappe, endet vor der nächsten, ±2 s). Ein Clip wird nur zwischen zwei sicheren Clips derselben Rolle zugeordnet, wenn er nach den Bezugspunkten beider Seiten sicher im Abschnitt genau eines Takes beginnt (springt die Kamerauhr einmal, stimmt eine Seite), dazu die Reihenfolge der Aufnahmen unabhängig von jeder Uhr; und nur, wenn kein anderer offener Clip derselben Kamera dort beginnen kann (auch keiner mit der ID eines gelöschten oder fremden Takes).

   **Geschätzte Namen ordnen nie zu** (der Vorschlag der App „voriger Name plus eins“ trifft mit gestellter Kamerauhr fremde Clips). **Keine Klappe** haben Takes aus einem Clip (`take_aus_clip`, Startzeit = Timecode des Clips; erkannt an `kamera.quelle = ale`, ältere an der Startzeit = Timecode und späterem `erstellt_am`) und Platzhalter des Plate Assistant (Startzeit = Zeitpunkt, an dem die App die Lücke bemerkte; erkannt als Serie innerhalb von 2 s oder am Clip mit Timecode ohne REC). Gelöschte Takes begrenzen die Abschnitte weiter (die Klappe hat stattgefunden).
3. Alles Unklare kommt in eine **Klärungsliste** in der App; nichts wird geraten.

**Simulation (`src-tauri/src/simulation.rs`):** Zufällige, realistische Drehtage mit bekannter Wahrheit durch denselben Code wie die App (Plan → Soll-Liste → Abgleich → Zusammenfassung → Projektseite): Verbindung reisst ab und kommt wieder, Klappen ohne REC, Aufnahmen nur an der Kamera, QR, Kamerauhr auf 2012, verschobener Timecode und Sprung mitten im Tag, B-Kamera, Platzhalter, Kartenwechsel, zweiter Drehort auf derselben Karte, gelöschte Takes. Danach übernimmt die Simulation alle Vorschläge wie Marlon und rechnet neu, bis keiner mehr kommt, und ordnet zur Gegenprobe einen Clip von Hand falsch zu. Geprüft: keine falsche Zuordnung, kein falscher Vorschlag, kein Clip verloren oder doppelt, kein Take mit Aufnahme als „ohne Aufnahme“, kein „Karte fehlt“ bei eingelesenen Karten, keine Unstimmigkeit ohne Grund. Seit 17.10.2026 auch der Plate Assistant ab Build 34 an der Hälfte der Tage: Takes ohne REC entfernt die App mit Verbindung selbst (die Kamera behält ihre Take-ID in Info 1), für Aufnahmen nur an der Kamera legt sie einen Take mit Nachfrage an, und der erwartete Name kommt von der Kamera mit ihrem Datum (oft genau der Name des nächsten echten Clips). Dazu ein Fehler im Plate Assistant: 2 % der Takes mit Aufnahme entfernt er trotzdem (die Meldung der Kamera kam nicht an); Marlon stellt sie oben in „Zu klären“ wieder her, wenn der Clip laut Wahrheit dazugehört, sonst „Gehört nicht dazu“. Geprüft zusätzlich: Jeder solche Hinweis hat einen Beleg im Clip, über den QR nie ein Fehlalarm, kein Clip steht oben und zugleich unter „Clips ohne Take“. Stand 17.10.2026: 100 000 Drehtage (1,2 Mio. Clips; 49 650 Tage mit Build 34, 47 089 entfernte Takes, 14 365 Takes mit Nachfrage; 9 840 fälschlich entfernte Takes, davon 8 258 oben gemeldet und wiederhergestellt, die übrigen ohne QR und Take-ID im Clip unter „Clips ohne Take“; 6 346× „Gehört nicht dazu“, weil die Kamera die Take-ID des entfernten Takes in Info 1 behielt) ohne Fehler, 98 % der falschen Zuordnungen von Hand gemeldet (`SIM_ANZAHL=100000 cargo test -p stage-ingest --release drehtage -- --nocapture`, einzeln `SIM_NR=<n>`). Mit echten Daten: Test `echtes_projekt_pruefen` (Plan und Zusammenfassungen nur gelesen).

**„Zu klären“ (Projektseite):**
- **Offene Clips** bekommen Vorschläge nach denselben Regeln (je Karte, schon zugeordnete Clips als sichere Bezugspunkte, alle Takes des Projekts ohne Clip auf einer anderen Karte); „Alle Vorschläge übernehmen“. Ein neuer Take wird nur vorgeschlagen, wenn der Clip sicher im Abschnitt eines Takes beginnt, der seinen Clip schon hat, und kein Take (auch kein gelöschter) diesen Clip nennt. Warum ein Clip offen bleibt, steht darunter (z. B. „Take-ID im ersten Clip der Karte“). Beim Zuordnen schreibt der Ingest `take.clip {name, startTc, bilder}` wie CAP nach dem Stopp, wenn die Kamera am Take keinen Namen bestätigt hat (`clipBestaetigt`); ein früher von Hand geschriebener Name wird dabei ersetzt. Ein von Hand geschriebenes `take.clip` (ohne `cap` und ohne Timecode beim REC) gilt nur als geplanter Name; für Abgleich und Anzeige zählt dann der Vorschlag der App (`plate::clipname_im_plan`), damit ein umgehängter oder gelöster Clip nicht am alten Take hängen bleibt. Löschen kann der Ingest `take.clip` nicht (nur Name, Timecode, Bilder erlaubt), der Plate Assistant zeigt den alten Namen also weiter.
- **Takes ohne Clip** (bis 0.1.55 „Takes ohne Aufnahme“): Takes, deren Klappe an eine eingelesene Karte grenzt, ohne Clip darauf. **Eindeutig** ohne Clip nur, wenn die Klappe zwischen zwei Takes mit Clip auf derselben Karte (oder auf zwei aufeinanderfolgenden Rollen) liegt, kein offener Clip für ihn in Frage kommt, die Kamera kein REC gemeldet hat, an dem Tag nur eine Kamera drehte, jeder offene Clip dort eine Zeit hat und er kein Platzhalter ist; sonst **unklar** mit Grund. Die Begründung nennt die Nachbarn („Zwischen Take 1 (A009C008) und Take 5 (A009C009) liegt kein Clip für diesen Take“). Grenzt die Klappe an keine eingelesene Karte oder liegt eine Rolle dazwischen nicht vor: „Karte fehlt“. **„Ohne Clip bestätigen“** (auch alle eindeutigen auf einmal; Marlon, 17.10.2026: „Ich möchte immer alles behalten, es werden mir nie Takes gelöscht“): Der Take bleibt im Plate Assistant, die Bestätigung steht mit Zeit und Rechner in jeder Zusammenfassung der Karte (`ohne_aufnahme`, gilt auf Mac und Windows, bleibt beim Ergänzen); in der Take-Liste heisst er danach „Ohne Clip“, ohne den vom iPhone vorhergesagten Namen. Bestätigen braucht die Karte auf einem verbundenen Ziel; steht die Liste nur aus der Datenbank, sagt die Seite das einmal oben und sperrt die Knöpfe. Löschen nur ausnahmsweise über das Papierkorb-Symbol mit deutlicher Warnung (`take.geloescht`, im Plate Assistant wiederherstellbar). Der Ingest löscht nie selbst. Der Plate Assistant entfernt ab Build 34 einen Take ohne Clip weich selbst (mit Rückgängig), aber nur, wenn die Kamera verbunden war und sicher nichts aufgenommen hat (Systemkarte 84f9061, von Marlon bestätigt); solche Takes kommen gelöscht an und erscheinen nicht unter „Takes ohne Clip“ (Simulation: 47 089 solche Takes, ohne Fehler); trägt ein Clip ihre ID, stehen sie unter „Widersprüche“ (unten). An bestehenden Takes schreibt der Ingest nur `take.clip` und `take.geloescht`, dazu beim Wiederherstellen `geloescht = false` nur als Paar mit `clip_name` desselben Takes (Sperre in `src-tauri/src/plate.rs`, mit Test).
- **Widersprüche** (bis 0.1.55 „Unstimmigkeiten“; Marlon, 17.10.2026: „Unstimmigkeiten müssen in Zu klären erscheinen“): Jede Zuordnung wird nur mit den Belegen der Clips gegengeprüft (QR, Take-ID, Name von der Kamera, Timecode, Zeit; ohne die Zuordnungen selbst). Gemeldet wird, wenn ein sicherer Beleg einen anderen Take nennt, der Clip nicht im Abschnitt seines Takes beginnt, der Take laut Beleg einen anderen Clip derselben Kamera hat, oder ein Take zwei Clips derselben Kamera hat. Je Fall: „Neu zuordnen“ (Take der Belege), „Zuordnung aufheben“ (der Clip steht wieder unter „Clips ohne Take“) oder „Beibehalten“ (`stimmt_so` in der Zusammenfassung; ändert sich die Lage, erscheint er wieder). Für Zusammenfassungen vor 0.1.50 ohne `info1` liest die App die Take-ID aus den ersten 64 KB der Clipdatei nach (ARRI legt sie nach etwa 7 KB ab), nur im Speicher. Echte Daten 17.10.2026: genau die drei falschen Zuordnungen im Treppenhaus (C010 bei Take 6, C011 bei Take 7, C012 bei Take 8; laut Take-ID und REC gehört C010 zu Take 8, C011 und C012 sind weitere Aufnahmen danach).
- **Clip zu einem automatisch entfernten Take** (Systemkarte 499a1fc, Marlon 17.10.2026: „Die App stellt nichts selbst wieder her“): Trägt ein Clip ohne Take die ID eines Takes, den der Plate Assistant automatisch entfernt hat (gelöscht, ohne Clipnamen, ohne Clip, ohne REC-Timecode; von Hand Gelöschte behalten ihren Namen), im QR der Klappe oder in Info 1, oder ist er ihm zugeordnet, steht er unter „Widersprüche“: „Plate 1 · Take 2 wurde automatisch entfernt (die Kamera meldete dem Plate Assistant keine Aufnahme). Dieser Clip trägt seine ID …“, bei Info 1 mit dem Hinweis, dass die Kamera sie bis zur nächsten Klappe behält. Er steht nicht zusätzlich unter „Clips ohne Take“. **„Take wiederherstellen“** (mit Rückfrage): Der Ingest prüft, dass der Clip die ID trägt und der Take noch automatisch entfernt ist, setzt `take.geloescht = false` und `take.clip_name` (Name des Clips) in einer Anfrage, ordnet den Clip von Hand zu (Zusammenfassungen und Datenbank) und trägt `take.clip` ein. Hat der Plate Assistant den Take inzwischen geändert, meldet er das, statt Erfolg zu melden. **„Gehört nicht dazu“**: `stimmt_so`; hing der Clip am entfernten Take, wird die Zuordnung vorher aufgehoben, damit er nicht an einem gelöschten Take verschwindet. Danach steht er unter „Clips ohne Take“, mit Vorschlag, wenn es einen gibt. Bewusst ohne Ausnahme für Info 1: Hätte die Zuordnung einen anderen Vorschlag (Simulation: 96 von 3298 Fällen, stets eine veraltete Info 1), bleibt der Hinweis trotzdem oben, weil der entfernte Take beim Zeitfenster fehlt und der Vorschlag gerade dann irren kann; Marlon entscheidet am Bild. Echte Daten (Take 2 im Predigerhof als entfernt nachgestellt): erscheint mit und ohne bestehende Zuordnung genau so, sonst ändert sich nichts.

**Eindeutige Zuordnungen nachtragen (Marlon, 17.10.2026: „automatisch nachtragen“):** Die Projektseite zeigt einen Take als „Sicher“, sobald der Clipname am Take von der Kamera bestätigt ist (CAP, gleicher Timecode) und der Clip auf einer eingelesenen Karte liegt, auch wenn das Einlesen die Zuordnung damals noch nicht kannte. In Zusammenfassung und Datenbank stand dann kein Take, der Plate Assistant zeigte den Take ohne Clip (4 stock P2 T2/T3, Treppenhaus T10). Beim Öffnen der Projektseite trägt die App solche Zuordnungen nach (`Uebersicht::nachzutragen`, Befehl `zuordnungen_nachtragen`): erst die Datenbank (`clip.take_id`, `dreh_id`, `zuordnung = clipname`), dann jede erreichbare Kopie der Zusammenfassung. Nur wenn der Clip nirgends einem Take, einem Drehort oder von Hand zugeordnet ist, nicht gelöscht, nicht ungeprüft, keinem zweiten Take zugeordnet, ohne Widerspruch, und die Karte in der Datenbank steht; nie an gelöschte Takes. Die Simulation trägt in jeder Runde nach und prüft, dass sich die Ansicht dabei nicht ändert und danach nichts mehr nachzutragen bleibt.

**Wortwahl (Marlon, 17.10.2026: „branchenübliche Bezeichnungen … wie in der Filmindustrie Ingest-App gesprochen wird“):** abgeglichen mit den Handbüchern von Silverstack, Offload Manager, ShotPut Pro, OffShoot, DaVinci Resolve (Clone), LockitScript und der deutschen Offload-App Offloadr. „sicher“ heisst nur noch freigegeben („Sicher zum Formatieren“, Take „Sicher“); die Gewissheit einer Zuordnung heisst „eindeutig“ oder „unklar“ (in einer Ingest-App las sich „Alle sicheren bestätigen“ wie „alle sichern“). Gegenstücke heissen spiegelbildlich: „Clips ohne Take“ (Pomfort/Lockit: unmatched clips) und „Takes ohne Clip“ (nicht „ohne Aufnahme“: Im Filmdeutsch heisst ein Take selbst Aufnahme). Widersprüche statt Unstimmigkeiten; Knöpfe nennen ihr Ergebnis: „Neu zuordnen“, „Zuordnung aufheben“, „Beibehalten“, „Ohne Clip bestätigen“. Ein Wort, eine Bedeutung: „Kopie ergänzen“ nur beim Einlesen (weitere Kopie von der Karte); eine Kopie aus einer Kopie heisst „Fehlende Kopie erstellen (Kaskade)“, englisch „Cascading Copy“. Je Teil von „Zu klären“ ein Satz, was er ist und was zu tun ist. Tilt/Roll statt Neigung/Rollen und Drehort statt Dreh wie in `BEGRIFFE.md`.

**Clips aus abgebrochenem Einlesen:** liegen im Kartenordner, stehen aber in keiner Zusammenfassung (Läufe, die vor 0.1.47 an Fehler 45 bzw. „Unzulässige Funktion“ scheiterten). Sie machen keinen Take „sicher“, erscheinen in „Zu klären“ mit Vermerk „nicht gegen die Karte geprüft“ und Vorschlag; beim Bestätigen kommen sie mit `ohne_pruefung` in die Zusammenfassung und als Zeile `clip` in die Datenbank. Das endgültige Löschen verweigert, solange eine Kopie Dateien enthält, die die ASC-MHL-Historie nicht kennt (sonst würde die neue Historie sie als geprüft führen).

**Geplanter Name und Karte nicht erreichbar (Marlon, 17.10.2026: „Der geplant relativiert sich ja, wenn er gedreht wurde“):** Der Plate Assistant schlägt bei jeder Klappe „voriger Name plus eins“ mit dem Datum des iPhones vor und lässt den Vorschlag stehen, wenn die Klappe ohne REC endet. Der nächste Take bekommt dann denselben Zähler, bestätigt von der Kamera mit ihrem Datum (Predigerhof P6: T2 geplant `A010C023_261016`, T3 hat `A010C023_120101`). Bekam ein anderer Take den Clip mit gleicher Rolle und gleichem Zähler, zeigt der Ingest den geplanten Namen nicht mehr. Ist die Karte gerade nicht erreichbar (z. B. Mac ohne NAS), rechnet die Projektseite mit den Clips der gemeinsamen Datenbank (Timecode, Zuordnung, `ordner_datum`/`speicherort`), damit ein Take ohne Clip nicht als „Karte fehlt“ erscheint. Bestätigen geht dann erst, wenn die Karte wieder erreichbar ist.

**Mehrere Takes exportieren (0.1.71; Marlon, 20.10.2026: „mehrere Takes selektieren und sie dann mit Rechtsklick exportieren, mit den Einstellungen an einen spezifischen Ordner … Batch Processing“):** In der Take-Tabelle einer Plate oder Einstellung markiert ein Klick einen Take, ⌘/Ctrl-Klick nimmt dazu oder weg, Shift-Klick den Bereich ab dem zuletzt geklickten; Rechtsklick auf einen nicht markierten Take markiert nur ihn. Das Menü bietet dann „N markierte Takes exportieren …“ neben „Nur diesen Take“. Der Export-Dialog zeigt die Takes, nimmt dieselben Einstellungen und denselben Zielordner (Vorschlag `06_EXPORT` des Drehordners) und rechnet sie nacheinander (ART CMD kann nur einen zugleich); er zeigt „3 von 7: Take 3 · rechnet …“, am Schluss „7 von 7 exportiert“ mit den Fehlern je Take; „Nach diesem Take abbrechen“ lässt den laufenden fertig werden. Ein bestehender Export wird nie überschrieben. Die Markierung gilt je Plate und verschwindet beim Wechsel.

**Studio: Fotos, Takes anlegen, Art, Löschen (0.1.70; Marlon, 19.10.2026: „Die Fotos finde ich wichtig … Takes anlegen und Art ändern fände ich auch super“; Systemkarte ENTSCHEIDUNGEN 19.10.2026, Migrationen 0032/0033 des Plate Assistant, live seit 19.10.2026):**
- **Fotos der Einstellung:** Das iPhone legt im Studio-Modus Fotos an Einstellung oder Studio-Take ab (`foto.einstellung_id`, `foto.studio_take_id`); die Projektseite holt sie mit dem Studio-Spiegel (`plate::studio`) und zeigt sie unter „Fotos“ wie bei Plates (`take_id` am Foto = Studio-Take). Das Standbild nach dem Cut legt die Stage als `foto` (quelle „kamera“) ab; das Mittelbild des Ingest (quelle „clip“) geht vor.
- **Mittelbild als Foto auch für Studio-Takes:** zusätzlich zum JPG auf dem NAS, mit `studio_take_id` und `dreh_id` des Drehorts STUDIO, Pfad `<dreh_id>/<foto_id>.jpg` (`mittelbild::Auftrag.studio`); beim Einlesen aus dem Spiegel der Stage, nachgeholt von der Projektseite.
- **Studio-Take aus einem Clip** („Zu klären“, Einstellung unter „Neuer Take aus diesem Clip“): `studio_take` `_anlegen` mit `herkunft` „ingest“, Nummer = höchste in der Einstellung + 1, Zeiten und Timecode aus dem Clip, `clip_name` mit Endung wie die Stage, Kamerawerte mit `quelle` „ale“; der Clip bekommt `clip.studio_take_id`. Die Stage übernimmt den Take in ihre Datenbank und nummeriert bei Kollision neu. Der Server erzwingt `herkunft` und die Feldliste (`take_aus_clip::studio_take_aenderung`, Sperre in `plate.rs`).
- **Art am Studio-Take:** dieselbe Auswahl wie bei Plate-Takes (`studio_take.art`), kein 02_PLATES; die Stage holt sie zurück.
- **Löschen:** nur Takes mit `herkunft` „ingest“, weich (`geloescht`), mit Rückfrage; der Clip wird in Zusammenfassungen und Datenbank gelöst und steht wieder unter „Zu klären“.

**Mittelbild auch im Studio (0.1.67; Marlon, 19.10.2026: „Wieso sehe ich da keine Captures? … Sollte die Ingest-App da nicht für die Takes ein Screen-Capture machen in der Mitte des Clips?“):** Das Mittelbild gab es nur für Takes des Plate Assistant, weil es als `foto` an Plate und Take hängt; Studio-Takes gehören der Stage und haben dort keine Plate. Jetzt rendert der Ingest nach dem Einlesen für jeden Take (Studio wie Plate) das Bild aus der Mitte des Clips (ART CMD, 1280 px, JPEG) und legt es als `05_METADATEN/<Clip>.jpg` neben die Metadaten jeder guten Kopie; für Plate-Takes geht es zusätzlich wie bisher in die Datenbank (ohne zweiten Lauf von ART CMD). Fehlende Bilder holt die Projektseite nach dem Laden im Hintergrund nach (je Sitzung und Projekt einmal, Takes mit erreichbarem Clip) und lädt danach neu. Die Projektseite zeigt sie unter „Fotos“ der Einstellung als Kachel wie ein Foto, auch ohne ART CMD auf diesem Rechner; Einsortieren nimmt sie mit der CSV mit, „Endgültig löschen“ entfernt sie mit dem Clip. Die Stage kann sie vom NAS lesen (Systemkarte). Beim Aufnehmen selbst gibt es die Clipdatei noch nicht; ein Sofortbild aus dem SDI-Signal wäre Sache der Stage (DeckLink, Phase 5).

**Darstellung je Take (Marlon, 17.10.2026, „zweimal dasselbe Bild“):** Die Take-Tabelle zeigt den Clip, wie er auf der Karte heisst (der geplante Name der App bleibt als `clip_geplant` daneben); ein Take ohne Clip heisst „Ohne Clip“ und zeigt keinen Namen; liegt seine Karte noch nicht vor, steht der Name laut Plate Assistant als „erwartet“ da; ein aus abgebrochenem Einlesen aufgenommener Clip macht den Take „Ungeprüft“, nie „Sicher“. Je Take höchstens eine Vorschau-Kachel: hat er ein Mittelbild (`foto.quelle = clip`), fällt das Standbild der Kamera (`quelle = kamera`) weg; Setup-Fotos zuerst, dann die Takes nach Nummer. Fehlende Mittelbilder holt die App nach dem Laden der Projektseite im Hintergrund nach (ART CMD, eines nach dem anderen, je Take höchstens eines). Ein Foto, das im Speicher fehlt, heisst „noch nicht hochgeladen“. Das Löschprotokoll in `04_BERICHTE/` gilt auch, wenn ein abgebrochener Lauf den Clip in der Zusammenfassung liess. Ein Clip, der einem Drehort ohne Plates zugeordnet ist, gilt als erledigt.

**Art ändern (Marlon, 17.10.2026: „die Takes im Nachhinein noch ändern … in Take, Clean Plate etc. Teilweise macht man das falsch. On Location … in der Ingest-App noch ändern und das dann auch umkopiert wird und überall nachgetragen wird“; mit dem Plate Assistant abgestimmt):** Auf der Projektseite hat jeder Take in der Spalte „Art · Bewertung“ eine Auswahl (Take, Clean Plate, Graukugel, Chromkugel) und jede Einstellung draussen im Kopf „Plate“ oder „On Location“. Studio-Einstellungen gehören der Stage und bleiben, wie sie sind. Jede Änderung geht nach einer Rückfrage über `aenderungen_anwenden` an `take.art` oder `plate.art`; die Sperre in `plate.rs` lässt nur diese zwei Felder mit ihren Werten zu (wie der Server, `take_art_wert`, `plate_art_wert`). Die Bewertung bleibt unangetastet (Plate Assistant). Antwortet der Server „aelter“, hat ein iPhone gleichzeitig jünger geändert: Die App meldet „nicht übernommen“. Danach `02_PLATES` des Drehorts auf allen verbundenen Zielen (`plates::drehordner_ueberall`):
- Take-Art: `plate.json` neu.
- On Location → Plate: Plate-Ordner mit `plate.json` und Referenzfotos anlegen.
- Plate → On Location: den Plate-Ordner nach `05_METADATEN/frueher/02_PLATES/<Ordner>_<Zeit>` legen. Er enthält nur `plate.json` und Fotos, keine Clips; gelöscht wird nichts.

Ohne verbundenes Ziel folgt `02_PLATES` beim nächsten Einlesen. Der Plate Assistant und die Stage sehen die neue Art beim nächsten Abholen.

**Tilt und Roll an den Takes schreibt der Ingest (Marlon, 17.10.2026: „Wenn das iPhone Daten hat, dann sind sie unter Roll und Tilt iPhone. Das normale Spalte Tilt und Roll kommt aus den File, das soll der Ingest machen. Und es an alle anderen weitergeben. Also alles kommt in die Datenbank.“; mit dem Plate Assistant abgestimmt, `src-tauri/src/aus_clip.rs`):**
- Die Regel ist dieselbe wie bei den iPhones bis Build 35, damit nichts hin und her springt. Unter den Clips, die auf den Take zeigen, ist der Clip der A-Kamera massgebend, sonst der Kamera mit dem kleinsten Buchstaben.
- Sein `clip.aus_clip` kommt auf 0,1° gerundet an den Take, halbe Werte von null weg wie Swift `.rounded()`. Zeigt kein Clip auf den Take, ist `take.aus_clip` leer.
- Der Ingest gleicht nach jedem Einlesen die Takes der Karte ab, und die Projektseite trägt beim Laden nach, was abweicht, im Hintergrund.
- Die Projektseite leert nur, wenn die Clips der Datenbank das Feld mitbringen, sonst nichts.
- Echte Daten 17.10.2026: von 81 Takes stimmten 47, 30 bekamen Werte, keiner wurde geleert.
- Ab Build 36 des Plate Assistant schreibt nur noch der Ingest (Vorschlag des Plate Assistant an Marlon).
- Referenz-Takes zeigen keine Bewertung (wie im Plate Assistant); sie bleibt gespeichert und erscheint als Take wieder.

**Alle Werte aus den Dateien in die Datenbank (0.1.63, `clip.technik`, Migration 0031, live 17.10.2026):**
- **Inhalt:** Je Clip steht, was `technik::lesen` aus der Kopie liest: Codec, Auflösung, Bildrate, Bilder, Dauer, Timecode, Grösse, Kamerawerte, Objektiv, Tilt, Roll, Brennweite und alle Rohwerte aus der Datei (`datei:`) und aus ART CMD (`artcmd:`), als Text, als Ganzes geschrieben.
- **Kamerawerte typisiert (`kamerawerte`, für die Stage, 17.10.2026):** Jede Spalte von ART CMD ist fest zugeordnet (`artcmd::kamerawerte`), geprüft an allen 50 Clips der ALEXA Mini auf dem NAS. Text: `modell`, `seriennummer`, `objektiv`, `sensor`, `look`, `gamma`, `farbraum`. Wahr/falsch: `lookEingebrannt`. Zahlen mit der Einheit im Namen: `iso`, `weissK`, `tint`, `belichtungS`, `shutterGrad` (360 × Belichtungszeit × Sensorrate), `ndDichte`, `sensorFps`, `projektFps`, `brennweiteMm`, `filmbackBreiteMm` und `filmbackHoeheMm` (aufgenommener Sensorausschnitt × Pixelabstand). Dazu `aufloesungPx` („BxH“), `cdl` (`slope`, `offset`, `power` je RGB, `saturation`) und `quelle` „artcmd“.
  - **Werte:** Es gilt der Wert im ersten Bild. Ändert sich eine Zahl im Clip, steht ihr Bereich unter `aenderung.<schlüssel>` als `{min, max}`. Tilt und Roll stehen als Mittel und Bereich in `tilt`/`tiltBereich`/`roll`/`rollBereich` und am Take in `take.aus_clip`.
  - **Blende und Fokus fehlen:** Ohne Objektivdaten (LDS) schreibt ART CMD nur rohe Encoderwerte (0) und Fokusgrenzen (65535). Das ist keine Blende. Die Spalten mit Objektivdaten und ihre Einheiten sind an keinem Clip geprüft.
  - **Spaltenwerte:** Die Anzeige (`ei`, `weissK`, `shutter` „180.0“, `nd` „ND 2.1“ wie CAP, `gamma`, `look`, `cdl` …) kommt aus denselben Werten; ein Take aus einem Clip bekommt sie so an `take.kamera`. Vorher stand bei Blende der rohe Encoderwert, bei Gamma `blackGamma` 0,5, bei CDL nur der erste Wert; Shutter, Sensorrate und Look fehlten. Die Metadaten im MOV (`com.arri.camera.*`, nur nach Namen zugeordnet) füllen nur noch, was ART CMD nicht hat. Für ProRes-Clips der Amira ist das alles ungeprüft: Auf dem NAS liegt noch kein Amira-Clip.
  - **Takes aus Clips nachführen (0.1.64, Marlon: „Ja, so bauen“, Regeln vom Plate Assistant, Systemkarte ENTSCHEIDUNGEN 17.10.2026):** Nach dem Nachtragen von `clip.technik` führt die Projektseite `take.kamera` an Takes mit `quelle` „ale“ nach, aus `clip.technik` des massgebenden Clips (A-Kamera wie bei `aus_clip`). Geschrieben wird je Schlüssel (`kamera.nd` …; `kamera` ist am Server eine Teilwert-Spalte), nur was der Clip liefert und abweicht, nie `quelle`. Blende und Fokus schreibt der Ingest nie (ab 18.10.2026): Am Take gelten Hand-Werte vom iPhone („T2.8“, „2.50 m“, „∞“; Plate Assistant Build 39) und CAP, eine Quelle im Clip ist nicht geprüft; aus dem MOV stehen sie nur roh unter `datei:`. Er entfernt nur eine alte „0“ mit `null` (Predigerhof Plate 6 Take 7 und Plate 4 Take 3). Leer, „0“ oder ein fehlender Wert im Clip überdeckt nie einen Wert aus CAP oder von Hand.
- **Grösse:** über 60 KB fallen zuerst die Rohwerte weg. Echte CSV von A010C022: 153 Werte, 7,8 KB.
- **Wann geschrieben:**
  - nach dem Einlesen aus der Hauptkopie, nur was sich geändert hat (jedes Schreiben ändert `geaendert_am` am Clip);
  - für ältere Karten mit erreichbarer Kopie im Hintergrund der Projektseite, je Sitzung und Projekt einmal, höchstens 100 Clips je Durchgang, nur Clips ohne Wert oder mit älterer Lesart (`lesart`; 2 ab 0.1.64, die Einträge von 0.1.63 haben keine und werden neu geschrieben).
- **Vorbedingung:** Der Ingest fragt je Sitzung, ob die Spalte da ist. Ohne sie schreibt und liest er nichts.
- **Anzeige:** Ohne erreichbare Datei nimmt die Take-Tabelle alle Werte aus `clip.technik`, auf jedem Rechner. Plate Assistant und Stage dürfen sie lesen.

**Tilt und Roll ohne Clipdatei (Marlon, 17.10.2026: „Wieso werden hier die Metadaten nicht gezeigt? Tilt, Roll …“):** Ist die Clipdatei hier nicht erreichbar, nimmt die Take-Tabelle Tilt und Roll aus `take.aus_clip`, sonst aus `clip.aus_clip`. Letzteres schreibt der Ingest beim Einlesen für jeden Clip. Anlass: Predigerhof, Plate 6. Dort hatte nur Take 7 die Werte am Take, weil der Ingest ihn selbst aus dem Clip angelegt hatte. Kamerahöhe, Abstand und Richtung kommen nur aus der Messung im Plate Assistant.

**Karten-Identität (0.1.66; Code-Prüfung 19.10.2026, Marlon: „Paket Karten-Identität“):** Bis 0.1.65 erkannte die App eine Karte nur an ihrem Namen (Pfad bzw. Volume-Name). ARRI-Rollennamen sind eindeutig, „Untitled“ oder „NO NAME“ nicht. Vier Folgen, alle behoben:
- **Auswerfen:** Das Urteil merkt sich den Fingerabdruck der Karte (Dateiliste mit Grössen, wie das Kartengedächtnis). Steckt unter demselben Pfad eine Karte mit anderem Fingerabdruck, sagt das Urteil „Im Leser steckt jetzt eine andere Karte“, bietet weder Auswerfen noch „Kopie ergänzen“ an, und die neue Karte wird links angeboten. Rust wirft mit Fingerabdruck nur aus, wenn er stimmt (`auswerfen`, `karte_fingerabdruck`).
- **Wegwerfen eines `_ALT_`-Ordners:** nur, wenn jede Datei darin mit gleicher XXH3-128 in der aktuellen Kopie derselben Karte steckt (`zielstand::wegwerfen_erlaubt`; Hash aus der eigenen Historie des Ordners, sonst wird die Datei gelesen). Die Freigabe der Zusammenfassung gleichen Namens reicht nicht mehr: Sie könnte zu einer anderen Karte gehören.
- **Endgültig löschen:** „Zu klären“ fasst Zeilen nur noch je Drehordner zusammen, und `clip_loeschen` nimmt nur Zusammenfassungen eines Drehordners an.
- **Kopie aus Kopie:** schreibt die Freigabe nur in die Zusammenfassung mit genau diesem Dateinamen, nicht in jede mit demselben Namensanfang („Untitled 1“).

Dazu: Die Merkdatei einer Ablage wird nie auf die Karte geschrieben (`ablage::nie_auf_der_karte`: nicht auf die Quelle, nicht in sie, nicht auf ein als Karte erkanntes Laufwerk; vorher lief `ablage_sicherstellen` vor allen Prüfungen, und unter Windows konnte der Kartenleser den Buchstaben der fehlenden Shuttle-Platte tragen). Und: Nur ein auf der Einlesen- oder Prüfen-Seite gestarteter Vorgang setzt die Phase; Einsortieren schickt dieselben Fortschritts-Ereignisse und liess die App bis zum Neustart „beschäftigt“.

Offen aus derselben Prüfung: Die Kaskade nimmt `ganze_karte` fest an und verliert eine Abweichung von der Kartenhistorie; ein NAS mit unauflösbarem Namen zählt doppelt; Windows-Updater und Cmd+Q am Mac umgehen die Kopiersperre; Testschwelle 1 ohne Vermerk; „Stattdessen neu kopieren“ bei Ergänzen scheitert.

**Freigabe vor dem Auswerten (0.1.65; Marlon, 19.10.2026, beim Einlesen von A013R132 auf dem i9: „muss ich hier noch warten? … das dauert hier sehr lange“, „kann ich die Karte entfernen?“):** Die Freigabe steht fest, sobald alle Kopien geprüft sind; das Auswerten ändert sie nicht mehr. Die App zeigt sie deshalb sofort („Sicher zum Formatieren: N geprüfte Kopien. Die Karte darf raus, die Auswertung läuft weiter.“). Danach liest ART CMD Bewegungsdaten und Kamerawerte, dazu QR-Klappe, Vorschaubilder, Bericht und Datenbank, alles aus der Kopie (über das Netz dauert ART CMD bei 94 GB viele Minuten). In dieser Phase gibt es keinen Knopf „Abbrechen“ mehr; er hätte nichts mehr abgebrochen. Den Kartennamen liest die App vor dem Kopieren und merkt ihn sich: Unter Windows kommt er vom Laufwerk, und ohne Karte stand sonst „Karte“ in Zusammenfassung und Datenbank. Die nächste Karte kann erst nach dem Auswerten beginnen.

**Spalten auf allen Ingest-Rechnern gleich (0.1.64; Marlon, 17.10.2026: „wenn die aktiven Spalten auf der Projektseite synchronisiert sind zwischen den Programmen“, auf Nachfrage: alle Ingest-Rechner):** Die gewählten Spalten der Take-Tabellen stehen am Konto, in `user_metadata.stage_ingest.spalten` (GoTrue `PUT /auth/v1/user`; mit dem Plate Assistant abgestimmt, keine Migration; App und Server lesen `user_metadata` nicht, Rechte hängen nur an `app_metadata`).
- **Lesen:** beim Öffnen der Projektseite und danach jede Minute; die Wahl des Kontos gilt. Hat das Konto noch keine, geht die von hier hinauf.
- **Schreiben:** jede Änderung nach 1,5 s, immer das ganze Objekt `stage_ingest` (GoTrue führt nur die oberste Ebene zusammen; schreiben zwei Rechner gleichzeitig, gilt der letzte). Eine hier geänderte Wahl, die noch nicht am Konto steht, überschreibt das Lesen nie.
- **Grenzen:** höchstens 2 KB, denn der Wert steht im Token jedes Geräts dieses Kontos; eine grössere Wahl bleibt nur auf diesem Rechner. Ohne Netz gilt die lokal gemerkte Wahl. Nur Oberfläche, nie Rechte: Jeder Benutzer kann `user_metadata` selbst ändern.

**Endgültig löschen (Marlon, 15.10.2026):** In der Klärungsliste lässt sich ein Clip, der nicht ins Projekt gehört (z. B. ein alter Clip, der noch auf der Karte lag), endgültig löschen: auf allen Kopien, nie auf der Karte, nie während eines Kopiervorgangs, nach einer einfachen Bestätigung. Je Kopie (`kern/src/loeschen.rs`): Clipdatei (bei ARRIRAW der Bildordner) und `05_METADATEN/<Clip>.*` weg; die ASC-MHL-Historie nennt den Clip und wandert deshalb vollständig nach `05_METADATEN/frueher/<Karte>_<Zeit>_vor_loeschen/`, die Kopie bekommt eine neue Historie über das Verbleibende (Hashes aus der alten übernommen; besteht `ascmhl verify` der Referenz, Test `nach_endgueltigem_loeschen_besteht_verify`); Löschprotokoll `04_BERICHTE/<Karte>_GELOESCHT_<Clip>_<Zeit>.txt` mit Benutzer, Rechner, Pfad, Grösse, XXH3-128. In der Zusammenfassung verschwindet der Clip und steht unter `geloescht`. Wird die Karte später nochmals eingelesen und hat den Clip noch, kommt er beim Ergänzen wieder herein und steht wieder in „Zu klären“. In der Datenbank nur weich: `clip.geloescht = true` (Plate Assistant 15.10.2026: nie hart entfernen; die App blendet ihn überall aus).

**Slate in der Kamera (entschieden 07.10.2026, Systemkarte `SCHNITTSTELLEN.md`):** Szene = Filmszene + Buchstabe der Plate (z. B. `42A`), Take = Take-Nummer, Info 1 = `PA:<take.id>` (erste Wahl der Zuordnung), Info 2 bleibt vorerst leer. Der Plate-Buchstabe ist ein eigenes Feld an der Plate (läuft je Filmszene über den ganzen Film) und wird nie aus der Plate-Nummer abgeleitet. CAP-Grenzen: Szene 16, Take 8, Info je 128 Zeichen, nur ASCII. Ob die Info-Felder im Clip ankommen, wird beim Mini-Test um den 20.10. geprüft.

**Timecode:** Beim Plate-Dreh läuft die Kamera auf Tageszeit-Timecode (Pflicht); der Rückfall über den Timecode bleibt.


## 6a. Soll-Liste: was gedreht wurde

Idee von Marlon (07.10.2026), mit der Stage abgestimmt. Der Ingest weiss schon vor dem Einlegen der Karte, welche Takes gedreht wurden, und gleicht die Karte dagegen ab:

- **Im Studio** liest der Ingest die Takes der Stage mit (WebSocket des Stage-Servers, Ereignisse `takes`, `einstellungen`, `sitzung`; nur lesen, keine eigene CAP-Verbindung zur Kamera). Draussen sind die Takes des Plate Assistant die Soll-Liste.
- Beim Einlesen: „Einstellung/Szene X, Take n → Clip `A001C004` liegt auf der Karte“. Clipnamen werden ohne Endung verglichen (je nach Firmware mit oder ohne `.mov`).
- **Erwarteter Clip fehlt** → Warnung vor der Freigabe (gold, mit Take). **Unerwarteter Clip** → Klärungsliste.
- Die Prüfung der Bytes bleibt davon unabhängig: die Freigabe hängt weiter an den geprüften Kopien; die Soll-Liste kommt als zusätzliche Warnung dazu.
- Rückweg an die Stage (Phase 2): ein Befehl pro Karte mit der Clipliste (Name, Reel, TC, UUID, NAS-Pfad, Prüfsumme, optional ALE).

## 7. Bewegungs- und Objektivdaten (ART CMD)

Pro Clip werden mit ARRI ART CMD die Werte **pro Bild** herausgezogen (positional/orientation: tilt, roll; `lensEntrancePupilOffset` u. a.) und als eigene Datei in `05_METADATEN` abgelegt. Mittelwert und Bereich gehen als `aus_clip` an den Plate Assistant. Felder und Vorzeichen wie in der Systemkarte (`SCHNITTSTELLEN.md`) und im Werkzeug der Stage. Dazu pro Karte das **ALE** (von der Karte oder selbst erzeugt) in die Struktur und an den Stage-Server.

## 7a. Abspielen

Doppelklick auf einen Clip (Take-Tabellen, „Zu klären“) spielt ihn in der App, Leertaste/Esc schliesst, ← → nächster Take, K Pause, `,` `.` Bild für Bild. **ARRIRAW in MXF** (ALEXA Mini) entwickelt die App selbst (`kern/src/arriraw.rs`, Protokoll `arriraw` in `src-tauri/src/arri_abspielen.rs`): Bild für Bild direkt aus dem Original, halbe Auflösung, Rec.709 wie ARRI 709, keine Zusatzdateien (Marlon, 15.10.2026: Vorschau-Videos „generieren zu viel Daten“; der ART Viewer lädt keinen Clip von aussen, ARRI dokumentiert nur Ziehen und Ablegen; einen freien ARRIRAW-Player gibt es nicht, ffmpeg kann es nicht). Gemessen an 40 Clips der Mini und gegen ART CMD abgeglichen (mittlere Abweichung unter 3 von 255): 12 Bit, stückweise verdichtet (oberhalb 1024 je 512 Werte doppelte Schrittweite), 44 Byte Vorspann je Bild, Bayer B G / G R, Weissabgleich und EI aus dem ARRI-Kopf. Volle 25 B/s brauchen etwa 175 MB/s vom Speicher; kommt das Netz nicht mit, überspringt der Player Bilder und sagt es. Anderer Aufbau (ALEXA 35/HDE, ARRICORE, ProRes in MXF) → Hinweis und „Im ART Viewer öffnen“. MOV/MP4 spielt das Video-Element.

## 7b. Objektivwechsel und Kamerabewegung (0.1.72)

Marlon (28.10.2026): nach einem Objektivwechsel wird die Brennweite oft nicht nachgeführt, und die Kamera wird zwischen Takes bewegt, ohne neue Einrichtung. Die Nachfrage nach „Cut“ bauen Plate Assistant und Stage (Systemkarte, ENTSCHEIDUNGEN 28.10.2026). Der Ingest prüft nachträglich aus den Clips und meldet unter „Zu klären“, ändert aber nichts; „Zur Kenntnis genommen“ blendet die Meldung aus (`stimmt_so`).

- **Objektiv aus der Klappe:** Die Stage schreibt vor REC `LENS:<Name>;<mm>mm;<T-Stop>` in User Info 2 der Kamera. Der Ingest liest den Wert aus dem Clipkopf (`kennung::objektiv_schnell`, ASCII und UTF-16) oder aus der ART-CMD-Tabelle und legt ihn als `objektivKlappe` in `clip.technik.kamerawerte` ab (Spalte „Objektiv (Klappe)“).
- **LDS oder Handeintrag:** Die Sony-Objektive sind passiv (Marlon, 29.10.2026). `kamerawerte.objektivdaten` ist `lds`, wenn das Objektiv eine Seriennummer oder Encoderwerte liefert, sonst `manuell`: dann ist `brennweiteMm` im Clip der Handeintrag „Lens Data“ der Mini, keine Messung. Rang: Clip `lds` > CAP > Klappe > Clip `manuell`.
- **Brennweite uneinheitlich:** Je Take werden alle Angaben verglichen (Take: Klappe/CAP, Einrichtung oder Plate, Clip: LDS oder Kamera-Eintrag, Info 2). Weichen sie um mehr als 0,5 mm ab, erscheint „Brennweite uneinheitlich (Klappe 35 mm, Kamera-Eintrag 50 mm)“; welche stimmt, entscheidet das Set.
- **Kamera bewegt:** Aufeinanderfolgende Takes derselben Einrichtung (`take.lage.einrichtung`) mit Tilt- oder Roll-Sprung über 0,5° aus `aus_clip` → „Kamera zwischen Take 2 und Take 3 bewegt, ohne neue Einrichtung“. Beispiel Plate 1 „Demo“ (Tilt 5,1° → 18,3° → −1,1°, eine Einrichtung). Im Studio keine Bewegungsprüfung (Tracking).

## 7c. Werte kopieren (0.1.73)

Marlon (03.11.2026): „Die GPS-Daten lassen sich nicht kopieren … auf den Wert doppelklicken“, „Werte kopieren sollte man bei allen können.“ Ein Doppelklick auf eine Tabellenzelle mit Text kopiert ihren Wert in die Zwischenablage und zeigt kurz „Kopiert: …“ (`src/zwischenablage.ts`, in allen Tabellen). GPS kopiert die Koordinaten ungerundet (`data-kopie` an der Zelle). Zellen mit Knopf oder Bild und leere Zellen behalten ihr Verhalten (Vorschau: Take abspielen); in „Alle Takes“ öffnet ein einfacher Klick die Plate erst nach einer kurzen Pause, damit der Doppelklick kopieren kann. Die Dateiliste im Protokoll ist ausgenommen (Doppelklick öffnet wie im Finder, Pfad über Rechtsklick).

## 7d. Himmelsrichtung, Sonne, Dauer ohne Clip (0.1.74)

Marlon (03.11.2026): Himmelsrichtung „in Norden und ein Grad oder Nordwest … oder Süden“, Sonnenstand „auch weitergeben in die Ingest-App“. Spalte **Himmelsrichtung** zeigt den Kompasswert des Plate Assistant als Wort mit ganzen Grad in acht Sektoren („Südwest 212°“), dazu die Güte der Messung („±10°“, „Magnetfeld unruhig“); Quelle `take.lage.richtung`, sonst `plate.richtung`. Spalte **Sonne** zeigt `take.sonne.text` („von links hinten, 20° hoch“), vom iPhone aus Standort, Richtung und Startzeit gerechnet. **Dauer** rechnet ohne Clip `end_zeit − start_zeit`. Befund Predigerhof 16.10.: für Plates 4–6 wurde nie eine Messung übernommen (Sonne „Kamerarichtung fehlt“, kein Eintrag im Verlauf); der Plate Assistant fragt künftig nach, wenn das Messblatt ohne Übernehmen geschlossen wird. Spaltenabgleich mit dem Plate Assistant am 03.11.2026: alles, was am Set entsteht, schreibt die App; nur Clip oder Kamera liefern Vorschau, Container-Werte, Gamma, CDL, Tilt/Roll der Kamera und Objektiv (Klappe).

## 7e. Katalog: Typ, Kunde, Kurzname 32 (0.1.75)

Migration 0034 des Plate Assistant (live 04.11.2026, Systemkarte ENTSCHEIDUNGEN 01./02.11.): `projekt.typ`, `phase`, `kunde_id` (Pflicht, Platzhalter `kunde-offen`), `produktionsnummer`, Tabelle `kunde`. Der Ingest (Marlon, 04.11.2026: „Ja, alles“):

- **Nur Film:** Projekte mit `typ` ungleich `film` erscheinen nicht; ohne Typ (vor 0034) gilt Film (`plate.rs projekte_aus`).
- **Kunde beim Anlegen:** Pflichtfeld „Kunde“ im Formular „Neues Projekt“, Liste aus `kunde` (auch ohne Netz gemerkt, `vorrat.kunden`) oder „Neuer Kunde“ mit Name und Kurzzeichen (`^[A-Z0-9]{2,6}$`, Vorschlag aus den Anfangsbuchstaben; `OFFEN` reserviert). Gibt es das Kurzzeichen schon, wird der vorhandene Kunde genommen, nie ein zweites `_anlegen` (ein jüngeres Anlegen überschriebe den Namen). Der Kunde wird vor dem Projekt angelegt, `kunde_id` kommt im `_anlegen` des Projekts mit.
- **Kurzname-Vorschlag** (Karte 14b1009, gleich wie das iPhone ab Build 42): Kurzzeichen + `_` + Vorschlag aus dem Namen (`TKB_IMAGEFILM`), bei `kunde-offen` nur der Name; gekürzt auf höchstens 32 Zeichen ohne `_` am Ende; zieht nach, solange niemand den Kurznamen getippt hat. Kein `NEU_`, kein Umbenennen; die Produktionsnummer kommt später nur als Feld (Karte 85fa280). Grenze 32 auch in der Vorschlagsregel (`struktur.rs`), in der Oberfläche und im Stage-Befehl `ingest.karte` (Stage prüft 32 seit 804d098).
- **Kunde fehlt:** Steht ein Projekt auf `kunde-offen`, zeigt die Projektseite einen Hinweis mit Sprung in die Projekt-Einstellungen; dort ist der Kunde wählbar (`projekt.kunde_id` je Feld, Recht des persönlichen Kontos).

## 7f. Schrift unter Windows (0.1.76)

Marlon (04.11.2026): „die Schrift ist bisschen treppeneffekt-artig, unter macOS ist es ok.“ Geist Variable ist nicht gehintet; WebView2 glättet sie schlechter als macOS. Unter Windows setzt `main.tsx` vor dem ersten Bild `data-os="windows"`, und `stil.css` nimmt dort die Systemschrift mit ClearType-Hinting: Segoe UI Variable Text (Windows 11), sonst Segoe UI; für Zahlen, Pfade und Clipnamen Cascadia Mono, sonst Consolas. Tracking neutral, weil Segoe weiter läuft als Geist. Alles andere (Grössen, Gewichte, Farben, Tag und Nacht) bleibt gleich; macOS bleibt bei Geist.

## 7g. HDRI-Dienst auf Abruf: Wecker und Selbststopp (0.1.77)

Marlon (07.11.2026): „Es wäre super, wenn die Ingest-App den Dienst starten kann, auf dem Ada-Rechner, und dass der dann nach Inaktivität nach 30 Minuten wieder sich schliesst.“ Gewählt: Wächter-Aufgabe auf Ada (Systemkarte e115464, bewusste Ausnahme vom Autostart-Verbot). Die geplante Aufgabe **HDRI-Wecker** ruft alle 2 Minuten `python -m hdri_dienst wecken` (Sekundenbruchteile, kein GPU): startet die Aufgabe HDRI-Dienst nur, wenn hochgeladene Aufnahmen ohne fertigen Job oder Jobs im Zustand `wartet` da sind, der Dienst nicht läuft und weder nDisplay/Unreal noch eine Einmessung laufen; schreibt nur dann nach `wecker.log`. Der Dienst beendet sich nach 30 Minuten ohne Arbeit selbst (`--leerlauf`, 0 = nie). In der App: Knopf **„HDRI rechnen“** an hochgeladenen, nicht gerechneten Aufnahmen setzt den Job auf `wartet` (`hdri_job_anstossen`, legt ihn mit `projekt_id` an, wenn er fehlt); eine neu hochgeladene Aufnahme weckt den Dienst auch ohne Knopf. Dazu trägt der Dienst seit 068cb9b `projekt_id` in jeden Job ein (Datenzentrale findet Jobs je Projekt); die sechs alten Jobs wurden am 07.11.2026 nachgetragen.

## 7h. Ort, Wetter und Speicher-Status (0.1.78)

Migrationen 0035 und 0036 des Plate Assistant (live 07.11.2026). Marlon (07.11.2026): „Ja, alles.“

- **Ort und Wetter je Drehort** (`dreh.ortsname`, `dreh.wetter`, Form Systemkarte 04.11.2026): Spalten „Ort“ (`ortsname.text`) und „Wetter“ in den Take-Tabellen. Das Wetter ist die Stunde zur Startzeit des Takes (`src-tauri/src/wetter.rs`, nächster Eintrag in `wetter.tage[].stunden[]`, höchstens 90 Minuten entfernt), sonst der Tag: „Regen, 12 °C, Wind 20 km/h, 0,3 mm“. Quellenangaben von Apple: unter jeder Tabelle mit den Spalten „Ort“ oder „Wetter“ stehen „Apple Maps“ (Rückfall gspe21-ssl.ls.apple.com/html/attribution.html) und „Apple Weather“ mit dem Link aus `dreh.wetter.quelle.url`; im PDF-Bericht stehen „Ort“ und „Wetter“ (Tag) mit „Quelle: Apple Weather, <Link>“ in den Projektangaben.
- **Speicher-Status** (`projekt.speicher_status`, Datenzentrale): Beim Einlesen in ein pausiertes Projekt fragt die App und setzt den Status mit dem Einlesen auf `aktiv` (der einzige Wert, den der Ingest schreibt). Bei einem archivierten Projekt wird die Karte nach Rückfrage trotzdem abgelegt, der Status bleibt; die Datenzentrale fragt nach dem Reaktivieren (Zurückkopieren). Die Projektseite zeigt pausiert, archiviert und „Archiv in Vorbereitung“ als Hinweis.

## 7i. Scans der PortalCam (0.1.83, 04.12.2026)

Marlon (04.12.2026, Anforderung der Session gaussian-splat-remote, deren Konzept `docs/KONZEPT.md`): PortalCam (XGRIDS, Gaussian-Splat-Scanner) als Gerät im Ingest, alles in einem Zug. Systemkarte: BESITZ `11_SCAN`, SCHNITTSTELLEN „Scans der PortalCam“, ENTSCHEIDUNGEN 04.12.2026.

- **Erkennen:** Laufwerk mit `model/<Name>_JJJJ-MM-TT-HHMMSS/<Stempel>.xbin` (Ortszeit des Beginns); in der Seitenleiste „PortalCam · 3 Scans“. Gewählt zeigt die Seite Einlesen statt Karte/Ziele/Drehort die Scan-Liste (`src/seiten/Scans.tsx`).
- **Je Scan ein Drehordner:** Vorschlag nach Datum (genau ein Drehort an dem Tag → dieser; keiner → `<Datum>_OHNE_DREHORT`; mehrere → wählen), andere Tage wählbar. Ziel `<KURZNAME>/<Datum>_<DREHORT>/11_SCAN/<Scanordner>/`, Name wie auf der Kamera, darin `ascmhl/`; Bericht und Zusammenfassung `<Scanordner>_scan.json` in `04_BERICHTE/` (eigene Endung, damit Projektseite und Protokoll sie nicht für eine Karte halten).
- **Erst auf die SSD, dann aufs NAS** (Marlon): Das Einlesen schreibt nur auf lokale Platten (die Ablagen ohne Netzlaufwerk), damit die Kamera nach Minuten wieder frei ist. Danach geht der Scan in die Upload-Liste. Das NAS ist die Ablage auf einem Netzlaufwerk; sie wird gemerkt, damit sie auch unterwegs ohne Verbindung als NAS gilt.
- **Kopieren und Prüfen** wie bei einer Karte (`ablauf::sichern`), mit `ganze_karte = true`: Ein Scan ist die Einheit, gelöscht wird auf der Kamera Scan für Scan, nie formatiert. Freigabe „Sicher zum Löschen auf der Kamera“ nach `projekt.kopien`.
- **Ampel** (`kern/src/scan.rs`, Sekunden): rot sperrt die Freigabe, gelb steht als Hinweis im Urteil und im Bericht (Abschnitt „Scan-Prüfung“). Regeln in der Systemkarte. Seriennummer, UUID, Benutzer und Projekt-ID der Kamera werden nie gelesen; Tests nur mit synthetischen Scans, echte nur über `SCAN_REFERENZ=<Ordner> cargo test -p ingest-kern --test scan_echt -- --nocapture` (nie im Repo).
- **Upload** (`kaskade::hochladen`, eigener Platz neben dem Einlesen, ein Upload zur Zeit, derselbe Scan nie in beidem): Kopie aus Kopie gegen die Prüfsummen der Kamera, fortsetzbar auch mitten in einer Datei (`kopie::Auftrag::teile_fortsetzen`: halbe Dateien bleiben stehen, beim nächsten Lauf werden ganze Blöcke behalten, der letzte neu geschrieben; gelesen und gerechnet wird trotzdem alles). Danach das ganze NAS-Ziel ohne Cache zurücklesen; was falsch ankam, wird entfernt und beim nächsten Lauf neu übertragen. Erst dann die ASC-MHL-Generation im Ziel (`transfer`), die Zusammenfassung auf beiden Kopien und die Merkdatei. „Fertig“ heisst: das Ziel trägt eine eigene `transfer`-Generation mit den Prüfsummen der Kamera; die Quelle bleibt unverändert. Nach einem Netzfehler setzt der Upload nach 60 s von selbst fort, die Liste überlebt einen Neustart. Während eines Uploads kein Update und kein Schliessen.
- **Ada** (gaussian-splat-remote): arbeitet in beiden Schritten (Import und SLAM/voll) nur bei ruhiger Stage (Marlon, Systemkarte aa06b04); der Ingest zeigt dann „Ada wartet auf ruhige Stage“.
- **NAS ohne Klick (0.1.84, Marlon nach dem ersten Test: „ohne weitere Klicks automatisch im Hintergrund … und mir anzeigt“):** Nach dem Einlesen kommt jeder Scan immer in die Upload-Liste, auch wenn das NAS gerade fehlt; Scans, die schon auf der SSD, aber nicht auf dem NAS liegen, holt der Ingest beim Öffnen der Kamera oder der Seite Scans von selbst nach. Das NAS ist eine Ablage auf einem Netzlaufwerk, gefunden unter den Zielen oder auf jedem eingehängten Netzlaufwerk (einmal im Finder verbinden genügt) oder von Hand gewählt; gemerkt mit der Adresse der Freigabe (`smb://server/Freigabe` ohne Benutzer, Windows `\\server\Freigabe`) und der ID ihrer Merkdatei. Wartet ein Upload und das NAS ist nicht da, verbindet sich der Ingest selbst (Mac `mount volume` mit dem Passwort aus dem Schlüsselbund, Windows `net use`), höchstens alle 2 min, und prüft, dass dort dieselbe Ablage liegt. Unter Einlesen stehen je Scan „Lädt hoch · 45 %“, „Upload wartet auf das NAS“ oder „Verbindet mit dem NAS …“, darunter der Upload-Block; im Kopf „Lädt hoch“ bzw. „Upload wartet“. Der Ingest bleibt beim NAS als Ziel, die Ada holt dort ab (Marlon nochmals bestätigt 04.12.2026).
- **Hochladen und Prüfen gleichzeitig (0.1.85, Marlon 04.12.2026):** Der Upload hat zwei Plätze. Ist ein Scan übertragen (`kaskade::uebertragen`), wird er auf dem NAS geprüft (`kaskade::abschliessen`), während der nächste schon hochlädt; die Leitung zum NAS bleibt so ausgelastet, das Zurücklesen läuft in die andere Richtung. Die Übertragung samt den dabei gerechneten Prüfsummen der Quelle bleibt bis zur gelungenen Prüfung gemerkt: Bricht die Prüfung ab (Netz), wird nur sie wiederholt; fällt sie durch, kommt nur dieser Scan zurück in die Liste. Das Prüfen meldet zurückgelesene Bytes (`pruefen::zurueckpruefen_zaehlend`), die Anzeige zeigt Prozent, Tempo und Rest für beide Schritte.
- **Grundbild 04.12.2026 (Marlon):** Scans sind Rohdaten und bleiben auf F: (`11_SCAN`); der Ingest zeigt jeden Scan mit „Im Finder/Explorer zeigen“. Stufen nur noch Import (die Ada legt in LCC das Projekt an, rechnet nicht) und Voll (rechnen, Export ins Projekt unter `10_SCANS/<Drehordner>/<Scan>`, Feld `ausgabe` im Ergebnis); SLAM ist gestrichen (LCC rechnet es nicht getrennt), ältere Merkdateien mit „slam“ gelten wie „voll“. Systemkarte b7ee55d.
- **Merkdatei und Ergebnis** neben dem Scanordner (`<Scanordner>.scan-auftrag.json` vom Ingest, `<Scanordner>.scan-ergebnis.json` von der Ada), nie darin: Der Scanordner bleibt 1:1 wie auf der Kamera. Stufe beim Einlesen wählbar (Import, SLAM, volle Berechnung), auf der Seite Scans höher nachbestellbar.
- **Seite Scans:** Upload mit Fortschritt (Anhalten, Fortsetzen), darunter alle Scans der Ablagen mit Drehordner, Kopien, Freigabe, Ampel, NAS-Stand und Ergebnis der Ada (alle 30 s neu gelesen).
- **Simulation** (`kern/tests/simulation_upload.rs`, `SIM_UPLOAD_ANZAHL`, mit `ASCMHL_DEBUG`): Kamera → SSD → NAS mit Abbrüchen an zufälligen Stellen, verkürzten, gekippten und verlängerten halben Dateien, stiller Beschädigung auf dem NAS und verfälschter SSD-Kopie. 04.12.2026: 400 Scans ohne Fehler, Kopier-Simulation 2000 Karten ohne Fehler (nach der Änderung am Kopier-Kern).
- **Noch nicht:** Zeilen in der gemeinsamen Datenbank, Protokoll und Projektseite für Scans, Einsortieren aus `OHNE_DREHORT`, Rückfrage bei pausiertem Projekt wie bei Karten.

## 8. HDRI

- Ein HDRI hängt an einer **Plate** oder an einem **Drehort**. Ein Take nimmt das HDRI seiner Plate, sonst das zeitlich nächste seines Drehorts.
- Rohdaten kommen **immer über Supabase Storage (TUS)** vom Plate Assistant. Gelöscht werden sie dort erst, wenn sie geprüft im Ingest liegen und der Bericht ok ist.
- **HDRI-Dienst auf Ada:** rechnet nur, wenn **nDisplay nicht läuft**. Startet nDisplay, wird ein laufender Job sofort abgebrochen und später neu gestartet. Ada ist der nDisplay-Node der Stage: nichts darf einen Take gefährden.
- Pipeline (Einzelheiten in `docs/HDRI-BRIEFING.md`): Debevec-Merge mit den echten Belichtungszeiten → Stitching (IMU-Startwert + Feature-Verfeinerung) → lineares 32-Bit-EXR, Equirectangular 2:1, mit Clip-Maske → später Nadir (ComfyUI) und Lichter (DiffHDR). „Gemessen“ und „ergänzt“ bleiben getrennt sichtbar; die rein gemessene Version wird immer mit abgelegt.
- **Korrektur in der ersten Version:** Prüfen/Freigeben (gemessen ↔ ergänzt, Maske, Belichtung) und Ausrichten (Horizont, Norden).
- Zustände am HDRI: `captured` und `uploaded` setzt der Plate Assistant (ihm gehört der HDRI-Datensatz); `processed` und `linked` sowie die HDRI-Jobs gehören dem Ingest.
- **nDisplay-Prüfung** macht der Dienst lokal auf Ada; es gibt keine Schnittstelle zur Stage.

## 9. Bericht und Meldungen

- **Bericht** auf jedem Ziel: PDF + ASC MHL.
- **Meldungen:** an den Plate Assistant (Karte freigegeben, Speicherort, `aus_clip`, HDRI-Zustand) und an den Stage-Server (Clips, ALE der Karte).
- **Verlauf** aller Vorgänge in der App.

**Protokoll (Marlon, 17.10.2026: „einen Verlauf der Importvorgänge, wo man visuell sieht, was alles auf der Karte war und dass alles kopiert ist … ein sicheres Gefühl“):** eigene Seite neben „Einlesen“. Links alle eingelesenen Karten auf allen erreichbaren Zielen und Ablagen (auch was ein anderer Rechner eingelesen hat) und mit Netz alle aus der gemeinsamen Datenbank (siehe „Alle Ingest-Rechner synchron“), rechts je Karte: Urteil, Kopien mit Pfad und Stand, Verlauf, Dateien. Gelesen werden nur die ASC-MHL-Historien, die Lösch- und Bereinigungsprotokolle in `04_BERICHTE/` und die Ordnerliste, nicht der Inhalt der Dateien; das volle Nachlesen bleibt „Nachprüfen“ (`src-tauri/src/protokoll.rs`, `src/seiten/Protokoll.tsx`).

- **Dateien wie im Finder** (Marlon, 17.10.2026): Liste mit Dreieck zum Aufklappen, Ordner- und Dateizeichen nach Art, Zebrastreifen, Spalten Name · Geändert (`lastmodificationdate` der Karte) · Grösse · Art und je Kopie der Stand mit Zeichen und Wort. Sortieren über die Spaltenköpfe, alle Ordner auf- oder zuklappen. Ordner mit mehr als 40 Dateien (ARRIRAW-Bilder) sind anfangs zu. **Als Liste oder als Symbole** (Marlon, 17.10.2026: „eine Listenansicht und eine Symbolansicht mit der Bildvorschau … so wie bei macOS“), Umschalter wie im Finder, gemerkt je Rechner. Die Symbolansicht zeigt je Ordner Kacheln mit dem Mittelbild jedes Clips (ART CMD, sonst Quick Look; erst wenn die Kachel sichtbar wird, ein Bild je Clip, im Zwischenspeicher der App), dazu Name, Grösse, Datum und den Stand über alle Kopien; ein ARRIRAW-Ordner zeigt das Bild aus seiner Mitte. Pfadleiste und Zurück wie im Finder; höchstens 240 Kacheln je Ordner. **Doppelklick** (oder Eingabetaste) öffnet: Clips im Player der App (mit den übrigen Clips zum Weiterschalten), Ordner in der Symbolansicht, alles andere im Standardprogramm; geöffnet wird die Datei auf der ersten verbundenen Kopie, auf der sie liegt.
- **Geprüft** heisst: Die Datei steht mit derselben Prüfsumme in einer Generation, die beim Einlesen geschrieben wurde (aktuelle oder beiseitegelegte Historie in `05_METADATEN/frueher/`), und liegt heute mit gleicher Grösse da. Eine Generation, die beim Löschen oder Bereinigen entstand (gleiche Sekunde wie das Protokoll), belegt das nicht. **Ungeprüft** (gold): liegt da, aber kein Einlesen hat sie mit der Karte verglichen. Rot: fehlt, andere Prüfsumme, Prüfung fehlgeschlagen, nicht mehr da. **Gelöscht** (grau, durchgestrichen, mit Zeit und Benutzer): laut Löschprotokoll von Hand gelöscht; Angaben aus der beiseitegelegten Historie.
- **Verlauf** aus allen Historien und Protokollen: eingelesen und geprüft, nachgeprüft, von Hand gelöscht (mit oder ohne neue Historie), Historie bereinigt; je Vorgang Rechner, Benutzer, Werkzeug und Kopien.

**Alle Ingest-Rechner synchron (Marlon, 17.10.2026: „Es wäre einfach grandios, wenn alle Ingest-Apps synchron sind mit allem, was sie haben und gemacht haben. Die Files liegen ja auf dem NAS, sind ja nur Metadaten“; gewählt: „Alles über Datenbank“):** Anlass: Der i9 las A010R132 auf das NAS ein, das MacBook ohne verbundenes NAS sah die Karte im Protokoll nicht. Bis dahin lagen Verlauf (`verlauf.jsonl`) und Kartengedächtnis nur auf dem Rechner, der eingelesen hatte; Prüfsummen, Lösch- und Bereinigungsprotokolle und die Entscheidungen in „Zu klären“ nur bei den Kopien. Der Austausch läuft über die gemeinsame Datenbank, die auch ohne NAS erreichbar ist; die Dateien bleiben, wo sie sind.
- **Stufe 1 (0.1.59, ohne Änderung an der Datenbank):** Das Protokoll zeigt mit Netz auch alle Karten aus `karte`/`clip`, die hier auf keinem Ziel liegen: Datum, Projekt, Drehordner, Freigabe, unabhängige Kopien, Art der Ablage (`karte.ablage`: „NAS“ oder „Platte …“; nicht der Name der Merkdatei) mit dem Ort im Projektordner als Kopie „nicht verbunden“, dazu die Clipnamen. Dieselbe Kopie ist, was hier am selben Ort im Projektordner liegt. Das Kartengedächtnis fragt nach dem eigenen Verlauf die Datenbank, unter dem Namen des Kartenlaufwerks und der Rolle (Reel): gleiche Clips heisst „schon eingelesen auf einem anderen Rechner (Kopie auf „NAS“)“, alle von damals da und neue dazu heisst „nicht formatiert“. Ohne Netz bleibt alles wie bisher. Echte Daten: ohne NAS alle sieben Karten der Datenbank (A010R132 mit 27 Clips), mit NAS-Spiegel keine doppelte Kopie.
- **Lesen in Seiten:** Der Server liefert je Abfrage höchstens 1000 Zeilen (`PGRST_DB_MAX_ROWS`). Der Ingest fragt mit `Prefer: count=exact` und holt den Rest geordnet nach `id` in Seiten; eine Abfrage mit eigenem `limit` bleibt, wie sie ist (`plate.rs` `alle_seiten`, Test). Vorher hätte die Projektseite ab 1000 Clips je Projekt still Clips verloren.
- **Stufe 2 (0.1.60, Tabelle `ingest_vorgang`, Migration 0030 des Plate Assistant, live 17.10.2026):** Jeder Vorgang steht als eigene Zeile in der gemeinsamen Datenbank, nur angehängt (danach ist nur `geloescht` änderbar). Die Vorgänge entstehen aus dem, was bei der Kopie liegt (`protokoll::vorgaenge`):
  - je Generation der ASC-MHL-Historie, auch der beiseitegelegten, „eingelesen“ oder „nachgeprueft“, mit Rechner, Version, Dateiliste samt XXH3 und Fingerabdruck wie im Kartengedächtnis; eine Generation, die beim Löschen oder Bereinigen entstand, gehört zu diesem Vorgang;
  - je Lösch- oder Bereinigungsprotokoll „geloescht“ oder „bereinigt“, mit Benutzer, Rechner und den gelöschten Dateien;
  - aus der Zusammenfassung „beibehalten“, „gehoert_nicht_dazu“ und „ohne_clip_bestaetigt“.

  Die ID errechnet sich aus Merkdatei-ID der Ablage, Karte und Generation (ohne Merkdatei: voller Pfad), nicht aus dem Ort, damit Einsortieren nichts verdoppelt. Jeder Rechner kommt so für denselben Vorgang auf dieselbe ID; ein zweiter bekommt „Datensatz existiert bereits“, das gilt als „schon da“. Deshalb kann jeder Rechner mit NAS die alten Vorgänge nachtragen.

  **Ausgangskorb** (`vorgang.rs`, im Datenordner der App): Nach Einlesen, Kaskade, Nachprüfen, Löschen, Bereinigen und Bestätigen kommen die Vorgänge der betroffenen Kopien hinein.
  - Mit Verbindung und Ingest-Recht geht der Korb jede Minute hinaus, in Stapeln bis 20 Vorgänge oder 2 MB.
  - Die Änderungs-ID bleibt fest; eine Wiederholung liefert dasselbe Ergebnis mit `wiederholt`.
  - Ohne Ingest-Recht bleibt alles im Korb.
  - Andere Ablehnungen kommen nach `ausgang_abgelehnt.jsonl`, eine neue App-Version versucht sie nochmals.
  - Zeiten gehen mit höchstens 6 Nachkommastellen hinaus (der Server lehnt die 9 des ASC MHL ab; geprüft vom Plate Assistant mit SQL-Test V6).
  - Dateilisten über 900 KB gehen ohne Liste hinaus, nur mit Zahl.

  Voll abgeglichen wird einmal je Programmstart (20 s nach dem Verbinden) und bei jedem Öffnen des Protokolls: Die App geht alle erreichbaren Kopien durch und merkt vor, was der Datenbank fehlt, aber nicht während eines Kopiervorgangs. Bis 0.1.63 geschah das nur im Protokoll; deshalb stand am 17.10.2026 abends noch kein Vorgang in der Datenbank, auch kein abgelehnter (Änderungsprotokoll des Servers geprüft).

  **Lesen:**
  - Die Protokoll-Liste nimmt die Kopien aus den Vorgängen aller Rechner: dieselbe Ablage (Merkdatei-ID) heisst dieselbe Kopie, angezeigt am neuesten Ort und mit der neuesten bekannten Dateizahl.
  - Die Ansicht einer Karte zeigt die Vorgänge, die hier nicht aus einer Historie kommen, zusätzlich im Verlauf. Ist keine Kopie lesbar, zeigt sie die Dateien mit Prüfsumme aus den Vorgängen („Beim Einlesen geprüft … laut gemeinsamer Datenbank“, Stand „Offline“, von Hand gelöschte grau).
  - Das Kartengedächtnis vergleicht den Fingerabdruck genau.
  - Die Projektseite übernimmt die Entscheidungen anderer Rechner aus „Zu klären“ in die Zusammenfassungen im Speicher.

  **Echte Daten (NAS-Spiegel):** 11 Vorgänge aus 4 Karten, alle mit verschiedenen IDs:
  - A008R56E: eingelesen am i9 (0.1.39, 24 Dateien), dazu 5 Löschvorgänge vom MacBook;
  - A010R132: eingelesen am i9 (0.1.49, 29 Dateien);
  - A007R132: eingelesen am MacBook (0.1.31), dazu 2 Löschvorgänge;
  - A008R132: eingelesen am i9.

  Ohne NAS zeigt die Ansicht genau diese Dateien, Löschungen und den Verlauf.

**Löschen nacheinander, Historie bereinigen (17.10.2026):** Am 16.10.2026 liefen zwei Löschvorgänge auf derselben Kopie gleichzeitig (0.1.47, macOS über SMB). Der eine las die Historie, während der andere sie beiseitelegte: Die Historie von A008R56E nennt seither den gelöschten A008C001 noch, und in A007R132 liegt „0001“ zweimal im Ordner `ascmhl` (die Kette nennt eine; die Referenz liest beide). Ausserdem nahm das Löschen damals Dateien, die die Historie nicht kannte, aus der Kopie selbst in die neue Historie auf (seit 0.1.50 gesperrt); das Protokoll zeigt sie als ungeprüft. Seither: Im Kern läuft immer nur ein Lösch- oder Bereinigungslauf (Test `gleichzeitig_loeschen_laeuft_nacheinander`, ohne Sperre 6 von 6 Läufen falsch); die App belegt dafür denselben Zustand wie Kopieren und Prüfen, und die Projektseite reiht mehrere Löschaufträge nacheinander ein. „Bereinigen“ im Protokoll (`loeschen::historie_bereinigen`) bringt solche Kopien in Ordnung: Nennt die Historie von Hand gelöschte Dateien, wandert sie nach `05_METADATEN/frueher/<Karte>_<Zeit>_vor_bereinigen/` und die Kopie bekommt eine neue über das Verbleibende (Hashes aus der alten); sonst wandern nur Generationen ausserhalb der Kette nach `…_ausserhalb_kette/`. Nichts wird gelöscht oder neu gelesen; Protokoll `04_BERICHTE/<Karte>_BEREINIGT_<Zeit>.txt`. Fehlt eine Datei ohne Löschprotokoll oder liegt eine Datei da, die die Historie nicht kennt, geschieht nichts.

**Rückweg (entschieden 07.10.2026):** eigene Tabellen des Ingest in der Supabase des Plate Assistant (`ingest_meldung`, HDRI-Jobs), Rolle `ingest_writer`, angelegt von Marlon. Der Ingest schreibt nie in Tabellen des Plate Assistant; `aus_clip` steht in der Meldung, der Plate Assistant übernimmt ihn an seinen Take.

Wege und Formate stehen in der Systemkarte (`SCHNITTSTELLEN.md`); was dort „offen“ ist, wird erst mit der zuständigen Session abgestimmt, dann gebaut.

## 10. Updates und Releases

- Wie Syncomat: Tauri-Updater, Banner oben in der App.
- **Pflicht-Update** nur, wenn sich Bericht, Ordnerstruktur oder eine Schnittstelle ändern (Feld `mindestVersion` in `latest.json`). Ein laufender Kopiervorgang wird nie unterbrochen.
- Öffentliche Releases auf GitHub, Endpunkt `https://github.com/casebasel/stage-ingest/releases/latest/download/latest.json`.
- Signierschlüssel nach Syncomat `docs/RELEASING.md`; die Secrets `TAURI_SIGNING_PRIVATE_KEY` und `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` legt Marlon an. Der private Schlüssel kommt nie ins Repo.
- Builds über GitHub Actions für Mac (Apple Silicon) und Windows.

## 11. Phasen

| Phase | Inhalt | Ziel |
| --- | --- | --- |
| **0** | Prüfungen: DiffHDR auf Ada messen; Entwerten an einer Ersatzkarte an der Amira testen; CAP-Schema Szene/Take mit dem Plate Assistant abstimmen | vor dem Bau der jeweiligen Funktion |
| **1** | Kopieren, Prüfen, ASC MHL, PDF-Bericht, Freigabe, Updates | **bis zum Plate-Dreh mit der ALEXA Mini Ende Oktober 2026** |
| **2** | Zuordnung Clip ↔ Take, Ordnerstruktur, ART CMD, ALE, Anbindung Plate Assistant und Stage | |
| **3** | HDRI ohne KI (Merge, Stitching, EXR, Maske) + Prüfen/Ausrichten | |
| **4** | KI-Stufen: Nadir (ComfyUI), Lichter (DiffHDR) | |
| **5** | DeckLink-Livebild mit Neigung/Rollen aus dem SDI-Signal | |

## 12. Arbeitsweise

- Gebaut in der Session `stage-ingest`; Builds über GitHub Actions.
- Windows-App wird auf Ada bzw. einer Windows-VM per SSH getestet; Ablage dort nur unter `C:\claude\tasks\JJJJ-MM-TT_kurzname`. Mac-Test durch Marlon.
- Getestet wird mit echten Clips einer ALEXA Mini (ProRes 422 HQ); der Pfad steht in der lokalen Einstellung.

## 13. Offen

- Info-Felder im Clip an der Mini prüfen (um den 20.10.).
- Empfang von Clips/ALE auf dem Stage-Server (mit Stage).
- Laufzeit und VRAM von DiffHDR auf Ada (Phase 0).

## 14. Stand (07.10.2026)

Phase 1 gebaut und automatisch getestet (Linux, macOS, Windows in der CI):

| Teil | Stand |
| --- | --- |
| Karte einmal lesen, an alle Ziele gleichzeitig schreiben, XXH3-128 (+ MD5) | gebaut, getestet |
| Jedes Ziel ohne Cache zurücklesen (macOS `F_NOCACHE` beim Schreiben und Lesen, Windows `NO_BUFFERING`, Linux `fadvise`) | gebaut, getestet; macOS-Cache per `mincore` belegt |
| Geräteerkennung: physische Platte (macOS `diskutil`, Windows Plattennummer + Seriennummer), NAS = Server; Unbewiesenes zählt zusammen als eine Kopie | gebaut, an echten Geräten zu prüfen |
| Freigabe ab N unabhängigen Kopien, Hinweise (NAS-Cache, unbestimmte Platte) | gebaut, getestet |
| Vorab-Prüfung: Ziel auf der Karte, Platz, Gross/Klein-Namen, Ziele auf derselben Platte | gebaut, getestet |
| ASC MHL v2 mit Kette, Ordner- und Wurzel-Hashes; mitgebrachte Historie wird fortgesetzt | gebaut, gegen `ascmhl-debug verify` und das XSD geprüft |
| PDF-Bericht (Typst, Geist) auf jedes Ziel, neben dem Kartenordner | gebaut |
| Verlauf in der App, Ziele/Einstellungen pro Rechner gemerkt | gebaut |
| Abbruch nur auf zweiten Klick; Fenster schliesst nicht während des Kopierens; halbe Ziele werden weggeräumt | gebaut |
| Updater mit Banner und Pflicht-Update (`MINDESTVERSION`) | gebaut; erstes Release braucht die Secrets (`docs/RELEASING.md`) |
| Entwerten | bewusst nicht gebaut (erst nach Test an der Amira) |

Noch zu tun vor dem Plate-Dreh: Test mit echten Karten und Platten an Mac und Windows, erstes Release.
