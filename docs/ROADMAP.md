# Roadmap Stage Ingest

Stand 07.10.2026 (Release 0.1.7). Nur diese App; app-übergreifende Abhängigkeiten stehen in der Systemkarte (`casebasel/stage-system`). Phasen wie in `docs/KONZEPT.md`, Kapitel 11.

## Jetzt: Phase 1 abschliessen (Ziel: Plate-Dreh mit der ALEXA Mini, Ende Oktober 2026)

Gebaut ist der Kern (siehe KONZEPT Kapitel 14). Offen, in dieser Reihenfolge:

1. ~~Releases 0.1.1~~ (Update-Banner getestet); 0.1.2 mit allen Funden der Code-Prüfung als Pflicht-Update; ~~0.1.7 neue Oberfläche~~ (Kategorie-Standard wie Silverstack/ShotPut/Resolve, Seiten Einlesen · Projekt · Prüfen · Einrichtung, eingesteckte Karten erkennen und anbieten, Karte auswerfen).
2. **Sicherheit nachschärfen**
   - ~~Optional: Karte ein zweites Mal lesen~~ gebaut
   - ~~„Ziel nachprüfen“ gegen ASC MHL~~ gebaut
   - ~~Seriennummer der Platte auch am Mac~~ gebaut (system_profiler)
   - ~~Unabhängige Code-Prüfung des Kerns~~ gemacht, alle Funde behoben (5 kritische, 7 mittlere)
3. **Test mit echter Hardware** (Marlon)
   - Mac: echte Karte über den Kartenleser auf zwei externe Platten und aufs NAS
   - Windows: auf Ada mit `A001R132`
   - Bericht und Gerätekennung kontrollieren
   - Kartenerkennung und Auswerfen mit einer echten ALEXA-Karte
   - ~~Echter ALEXA-Clip~~ (Ada, A001R132, 08.10.2026): Karte ist ARRIRAW in MXF; MXF-Leser gebaut und bestätigt
     (Timecode, Dauer, fps, ARRIRAW, 2880x1620). Offen: Sensor-fps steht im ARRIRAW-Bildkopf (Kandidaten bei
     Byte 416/420/432 = 25000); eindeutig erst mit einem Clip, bei dem Sensor- und Projekt-fps verschieden sind
4. Erst danach: Stage Ingest am Dreh einsetzen, die ersten Tage parallel zum bisherigen Werkzeug.

## PortalCam-Scans (Marlon 04.12.2026, KONZEPT 7i, Systemkarte „Scans der PortalCam“)

- ~~Erkennen, je Scan geprüft nach `11_SCAN`, Ampel, fortsetzbarer Upload aufs NAS, Merkdatei, Ergebnis der Ada, Seite Scans~~ gebaut 04.12.2026, Release 0.1.83 (Simulationen und drei echte Scans ohne Fehler)
- **Test mit der echten PortalCam am Mac** (Marlon): Erkennen, Einlesen auf die externe SSD, Upload über ZeroTier mit einem absichtlichen Abbruch (WLAN aus), Merkdatei auf dem NAS, Ergebnis der Ada
- Danach Release; später: Scans in Projektseite und Protokoll, Einsortieren aus `OHNE_DREHORT`, Zeilen in der gemeinsamen Datenbank (erst mit Marlon und dem Plate Assistant)

## Projektfarben und sofortige Rückmeldung (Systemkarte DESIGN-GEMEINSAM 02d9952, Marlon 08.11.2026)

**Gebaut in 0.1.79** (`src/projektfarbe.ts`, Kante an Projektwahl, Projektchip und Protokoll; Ein-Hinweis-Regel auf der Projektseite; Update-Banner und Rückfrage ohne Hinweisfläche). Ursprüngliche Notiz:

Gemeinsam für alle Apps, im Ingest beim nächsten Anfassen der Projektwahl: **Projektfarbe** je Projekt, 12 Farben von Le Corbusier (Codes, Hex und Testwerte in der Systemkarte DESIGN-GEMEINSAM 2ad6f87, z. B. `projekt-exlibris` → `0xC2968CAF`, Index 11), Wahl FNV-1a 32 Bit über `projekt.id` mod 12, als 3-px-Kante an Zeile oder Pfad, immer mit dem Namen daneben, nie als Zustandsfarbe (Signalregeln bleiben). Dazu **sofortige Rückmeldung** nach jedem Klick (Zustand sichtbar, bevor der Server antwortet). Palette und Testwerte aus der Karte übernehmen, nicht erfinden. Nicht gebaut.

## Objektivwechsel und Kamerabewegung (Marlon, 28.10.2026; Systemkarte ENTSCHEIDUNGEN 28.10.2026)

Ingest-Teil gebaut in 0.1.72 (KONZEPT 7b: Info 2 lesen, `lds`/`manuell`, Brennweiten-Abgleich und Kamera-bewegt unter „Zu klären“). Offen: Nachfrage nach „Cut“ in Plate Assistant und Stage.

### Ursprüngliche Notiz

Marlon vergisst beim Objektivwechsel zwischen Takes die Brennweite nachzuführen; die Kamera wird bewegt, ohne neue Einrichtung (Plate 1 „Demo“: Tilt laut Clips 5,1° → 18,3° → −1,1°, eine Einrichtung). Die Nachfrage nach „Cut“ bauen Plate Assistant und Stage. Teil des Ingest, nach der Karte:

- **Brennweite: Kamera-Eintrag gegen Take.** Die Sony-Objektive sind passiv (Marlon, 29.10.2026); `brennweiteMm` im Clip ist der Handeintrag „Lens Data“ der Mini (lensModel „SONY CA 35 0“, Seriennummer 0, Encoder 0), kein Messwert. Nur als Abgleich zweier Handangaben melden („Kamera sagt 50 mm, Take 35 mm“), nicht als Wahrheit; die Spaltenquelle entsprechend beschriften.
- **Kamera bewegt:** Tilt/Roll aus dem Clip zwischen aufeinanderfolgenden Takes derselben Einrichtung; Sprung über eine Schwelle (z. B. 0,5°) → „Kamera zwischen Take 2 und 3 bewegt, Messung fehlt“ unter „Zu klären“. Korrigieren kann nur das Set; der Ingest zeigt, welche Takes falsche Höhen tragen.

## Code-Prüfung 19.10.2026: offene Punkte

Vier Prüfer haben den Code gelesen (Kopierpfad, Löschen und Verschieben, Netz und Zugangsdaten, Oberfläche). Das Paket „Karten-Identität“ ist in 0.1.66 gebaut (KONZEPT, Abschnitt „Karten-Identität“). Offen, in dieser Reihenfolge:

1. **Kopie aus Kopie übernimmt das erste Urteil.** Die Kaskade nimmt fest an, die ganze Karte sei gesichert, und vergleicht nur gegen die Historie der Quellkopie. Nötig: „ganze Karte“ und den Abgleich mit der Kartenhistorie in die Zusammenfassung schreiben; war das erste Einlesen nur ein Ordner oder wich die Karte von ihrer Historie ab, gibt die Kaskade nie frei.
2. **Netzziele:** Lässt sich der Servername nicht auflösen, gilt die Kennung als unsicher und zählt nicht; sonst kann dasselbe NAS unter zwei Namen (Bonjour, IP) als zwei Platten zählen.
3. **Beenden während einer Kopie:** Unter Windows beendet der Updater die App vor dem Installieren, am Mac geht Cmd+Q am Schutz vorbei (Tauri fängt nur das Fenster-X); der Klick aufs X gibt keine Rückmeldung (`ingest://schliessen-gesperrt` hört niemand ab). Einlesen sperren, solange ein Update lädt; Cmd+Q und Update mit Hinweis abfangen.
4. **Testschwelle 1 vermerken:** in Zusammenfassung, Protokoll und Datenbank; im Protokoll „Fehlende Kopie erstellen“ anbieten, wenn die Karte nur mit einer Kopie freigegeben wurde.
5. **Sackgassen beim Ergänzen:** „Stattdessen neu kopieren“ legt auch eine zu ergänzende Kopie zur Seite (heute endet es mit „Ziel existiert schon“); eine frühere Kopie, die beim Zurücklesen abweicht, bekommt einen Ausweg in der App (zur Seite legen und neu schreiben), damit niemand im Finder löschen muss.
6. **HDRI-Dienst:** Aufnahme-ID vor jeder Pfadbildung auf `[A-Za-z0-9_-]{10,40}` prüfen, Arbeits- und Ergebnisordner nur unter der Wurzel.
7. **ART CMD:** SHA-256 des heruntergeladenen Pakets je Plattform fest im Code prüfen, bevor es ausgeführt wird; CSV-Grösse und Laufzeit begrenzen.
8. **Repo-Hygiene:** interne Rechner- und Benutzernamen aus Code, Tests und Doku entfernen (Regel in CLAUDE.md).
9. **Niedrig:** Abbrechen wirkt beim Zurücklesen erst nach der laufenden Datei und während der Vorbereitung gar nicht; während des Laufs steht „Geprüft“ auch bei einer Abweichung; `ascmhl_chain.xml` atomar schreiben (Teildatei, dann umbenennen); Abgleich mit der Kartenhistorie bei Lesefehler als Abweichung werten; http-Adressen ablehnen; Token-Cache an Adresse und E-Mail binden; „Karte zweimal lesen“ als Standard erwägen (nur das erkennt einen Leser, der falsche Bytes liefert).

## Erster echter Dreh (14.10.2026)

- ~~Weitergedrehte Karte nachtragen~~ gebaut (0.1.32): frühere geprüfte Kopie wird ergänzt (nur Neues), ALE/BIN der
  Kamera erneuert (alte Fassung und frühere ASC MHL in `05_METADATEN/frueher/`), alles nachgeprüft; vorher wurde
  `A007R132` doppelt kopiert (`_ALT_`), weil ALE und BIN mit jedem Clip wachsen.
- ~~Review~~ gebaut (0.1.33, korrigiert 0.1.34): Leertaste/Play öffnet MXF/ARRIRAW im ARRI Reference Tool Viewer
  mit dem Clip als Argument, MOV/MP4 spielt der Player in der App (← → blättern, Esc schliesst). Die Rec.709-Vorschau
  aus ART CMD (0.1.33) ist wieder weg: „generiert zu viel Daten“ (Marlon, 14.10.2026); die App räumt sie beim Start weg.
  Offen: an Marlons Mac prüfen, ob der ART Viewer den Clip lädt.
- ~~Bild aus der Mitte des Clips beim Darüberfahren über den Clipnamen~~ gebaut (0.1.34).
- Mittelbild je Take als Standbild an den Take (`foto`, `quelle = clip`): abgestimmt mit dem Plate Assistant, baut
  nach Migration 0029.

## Export (Marlon, 15.10.2026)

- ~~Clip exportieren~~ gebaut (0.1.39): Rechtsklick auf eine Take-Zeile → „Exportieren …“. ProRes MOV (422 LT bis
  4444 XQ; ART CMD → MXF, ohne Neukodieren in MOV), MP4 H.264/H.265 (über ProRes HQ und `avconvert`, nur Mac), EXR
  (linear ACES AP0, PIZ). Farbe Rec.709 mit Look, Rec.709 oder Log (Vorgabe der Kamera); Breite Original/3840/1920/1280.
  Ziel `<Drehordner>/06_EXPORT/<Art>/` oder frei; nie überschreiben. ~~Mehrere Clips auf einmal~~ gebaut (0.1.71,
  20.10.2026): Takes in der Plate-Tabelle markieren (Klick, ⌘/Ctrl, Shift), Rechtsklick → „N markierte Takes
  exportieren …“, dieselben Einstellungen und derselbe Zielordner, einer nach dem anderen, Abbrechen nach dem
  laufenden Take. Offen: MP4 unter Windows (ffmpeg), Ton (ART CMD `export … .wav`), Abspielfassung der Stage
  (`plate_version`).

## Prüfung und Konkurrenzvergleich (09.10.2026)

Unabhängige Code-Prüfung: nichts, was eine fehlerhafte Karte als sicher durchlässt. Behoben: Zielordner nur mit
`.DS_Store` (Ausweg nur im Finder), Finder-Spuren liessen frühere Kopien durchfallen, Zurücklesen nacheinander
(jetzt je Platte gleichzeitig), Seriennummer bei jeder Vorab-Prüfung (`system_profiler`), Kartenerkennung alle 3 s
über alle Platten, neue HTTP-Verbindung pro Anfrage. Gebaut aus dem Vergleich (Silverstack, ShotPut, OffShoot,
Ingesto, FoolCat): Platz-Check exakt (Blockgrösse des Ziels), Kartengedächtnis (schon eingelesen / nicht
formatiert), Abspielen je nach Format (QuickTime, ARRI Reference Tool Viewer), ART CMD mit einem Klick bei ARRI laden.
Release nur noch Mac (Windows weiter in der CI geprüft), Zwischenspeicher vorgewärmt: Release 3 statt 13 Minuten.

Offen aus der Prüfung (nach Wirkung):
- Jede Datei einzeln auf die Platte sichern (`sync_all`, am Mac F_FULLFSYNC) bremst Karten mit Tausenden kleiner
  Dateien; bündeln, ohne die Regel „erst umbenennen, wenn sicher auf der Platte“ zu brechen
- ~~MD5 im selben Faden wie das Lesen~~ gebaut (0.1.23): eigener Faden, Lesen und MD5 gleichzeitig
- 8-MB-Puffer pro Block neu angelegt; Pool wiederverwenden
- ~~Fortschrittsliste quadratisch~~ gebaut (0.1.23): Ereignisse alle 100 ms gesammelt angewendet
- Karte und Ziele werden vor dem Kopieren mehrfach durchlaufen (Vorab-Prüfung, Zielstand); einmal bestimmen
- ~~Kern von `einlesen` ohne Test~~ herausgelöst als `ingest_kern::ablauf::sichern` mit Ablauftests (Freigabe,
  frühere Kopien, Abbruch, Teil der Karte); offen: `Einlesen.tsx` und `Projekt.tsx` teilen
- Karte mit eigenem `ascmhl/` gilt nie als vorhandene Kopie (wird zur Seite gelegt und neu kopiert; sicher, aber
  unnötig): braucht eine saubere Regel für die Kette auf der Karte
- „Karte zweimal lesen“ ist aus: ein Kartenleser, der beim einzigen Lesen falsch liefert, ergibt gleich falsche
  Kopien. Entscheidung bewusst treffen

Gebaut in 0.1.20 (09.10.2026): **Einsortieren** aus `<Datum>_OHNE_DREHORT` (Umbenennen auf derselben Platte, volle
Prüfung gegen ASC MHL, `karte.speicherort` und Stage `ingest.karteVerschoben` nachgeführt), **Vorschaubilder** (ART CMD
nach Rec.709, sonst Quick Look; Spalte „Vorschau“ und Abschnitt „Clips“ im Bericht), **Fortsetzen nach Unterbruch**
(Vorhandenes bleibt, Fehlendes kommt dazu, alles wird zurückgelesen).

Offen aus dem Vergleich (nicht gewählt, 09.10.2026): Push aufs Handy bei fertig/fehlgeschlagen, Tilt/Roll als Kurve mit
Export, Live-Protokoll auf jedem Ziel, Kiosk-Ansicht, Codex-HDE (`.arx`) erkennen. Offen beim Fortsetzen: eine beim
Fortsetzen behaltene, verfälschte Datei gleicher Grösse fällt beim Zurücklesen auf; dann „Zur Seite legen und neu
kopieren“ (die App löscht sie nicht selbst).

## Farbe (Systemkarte 13510c3, Entscheide Marlon 09.10.2026; noch nicht beauftragt)

Farbe reist als Angabe an bestehenden Datensätzen (Aufnahme-Gamma, Look, CDL, EI, Weissabgleich, Tint), Vorrang Clip →
CAP → Hand, Warnung statt Sperre. Projekt-Vorgabe Aufnahme-Gamma/Look (z. B. „Log C“, „ARRI 709“); weicht ein Clip
ab (eingebrannter Look), warnt der Ingest gold. Abspielfassungen der Plates: Rec.709 (BT.1886), ProRes 422 HQ,
`plate_version.farbraum = rec709-bt1886`. OCIO-, LUT- und Look-Dateien nie in die Datenbank oder auf die Karte, nur
Namen und Verweise. Ideen: Gamma, CDL, „Look eingebrannt“ aus Clip-Kopf bzw. ART CMD; ALE-Spalten Gamma, Look_name,
ASC_SOP/ASC_SAT; Berichtszeile „EI · K · Tint · Look · Gamma“. Reihenfolge bestimmt Marlon.
Stand 93f1e5d: HDRI-Aufnahme im Plate Assistant sperrt Weissabgleich, ISO und Fokus ab dem ersten Bild (die Reihe
ändert nur die Belichtungszeit): der HDRI-Dienst darf einen Weissabgleich je Aufnahme annehmen. `plate_version.farbraum`
ist freier Text (0022), Wert `rec709-bt1886`. CAP-IDs für Look (`0x0041`), WB, Tint, EI und vermutlich CDL (`0x0050`)
in KAMERAS.md.

## Laufend, ohne fremde Abhängigkeit

- ~~Clips gegen die Kameraeinstellungen des Projekts (fps, Codec, Auflösung `BxH`), nur Warnung~~ gebaut (Systemkarte 0d270db); aktiv, sobald der Plate Assistant Migration 0016 liefert. Sensor-fps/-modus nach dem Test an echtem Clip.
- Kopieransicht: Dateiliste mit Stand pro Ziel (wie Silverstack)
- ~~Mehrere Karten nacheinander (Warteschlange)~~ entschieden: vorerst nicht, eine Karte nach der anderen (Marlon, 08.10.2026)

## Clips und Karten in der gemeinsamen Datenbank (Systemkarte c996e96/fc42079, freigegeben 08.10.2026)

- Eigene Tabellen des Ingest `clip` (Zuordnung zu Take oder Drehort, auch „Zu klären“ von Hand, Neigung/Rollen aus
  ART CMD) und `karte` (Projekt, Reel, freigegeben, Kopien, Speicherort, Bericht). Ersetzen `ingest_meldung`.
  Nur der Ingest schreibt; Plate Assistant und Stage lesen. Gebaut (1c53eaf): nach jedem Einlesen mit Projekt,
  „Zu klären“ hängt den Clip dort mit um. Gegen den Server ungeprüft, solange PostgREST die Tabellen nicht kennt.

## Projektmanager (Grill-Me 08.10.2026, Systemkarte 4a44307 + ce9e976)

- **Schritt 1 (gebaut):** Projektwahl oben links für alle Seiten, gemerkt; Projektseite als Baum Drehort → Plate mit
  Details: Fotos als Vorschaubilder (Klick gross, ← →), HDRI mit Stand des Dienstes, Takes, Karten je Drehort; leere
  Drehorte und Plates sichtbar. Nur lesen.
- **Spalten der Take-Tabellen** (Wunsch Marlon 08.10.2026, gebaut): Menü „Spalten“ über jeder Take-Tabelle, Auswahl
  gemerkt. Gruppen Bild (Container: Codec, Auflösung, FPS, Bilder, Dauer, TC, Grösse), Kamerawerte (MOV-Metadaten
  bzw. ART CMD, sonst Plate Assistant), Bewegung (ART CMD, sonst `aus_clip`), Plate Assistant (alle Felder von Take
  und Plate) und alle übrigen Felder roh. Gelesen aus der Kopie, nur der Kopf, eigener Leser (kein ffprobe nötig).
  Namen wie im Stage-CSV (`export.ts`); gemeinsamer Spaltenkatalog mit der Konsole der Stage in Abstimmung.
  Offen: Spaltennamen der Kamerawerte von ARRI an einem echten Clip der Mini prüfen (MOV-Metadaten, ART-CMD-CSV).
- **HDRI-Vorschau:** Der HDRI-Dienst lädt `hdri/<hdri_id>/vorschau.jpg` hoch und trägt den Pfad in
  `hdri_job.ergebnis.vorschau_speicher` ein (gebaut e54ea57; wartet auf Migration 0021). **Beim späteren Löschen der
  Rohdaten nach der Freigabe `ergebnis.jpg` ausnehmen** (0015/0020 erlauben das Löschen jeder Datei der Aufnahme).
- **Ziel existiert / Kopien ergänzen** (gebaut, v0.1.15): frühere vollständige Kopie wird nur nachgeprüft (gegen Karte
  und frühere MHL-Prüfsumme, Generation in-place/verified) und gezählt; abweichende Ordner nur auf Bestätigung zur
  Seite gelegt (_ALT_<Datum>_<Zeit>); Start mit zu wenigen Kopien nur nach Rückfrage (steht im Bericht); „Kopie
  ergänzen“; Kopie aus Kopie (Kaskade) unter Prüfen, gegen die ursprünglichen Karten-Prüfsummen. Kopienzahl pro
  Projekt (vorerst lokal; Feld `projekt.kopien` beim Plate Assistant angefragt). Offen: Löschen zur Seite gelegter
  Fassungen in der App (mit Bestätigung, nur wenn eine geprüfte Kopie existiert).
- **Fotos am Drehort** (0023/0024 beim Plate Assistant gebaut, noch nicht angewendet): Fotos vom Fotoapparat beim
  Einlesen nach `foto` (dreh_id, plate_id über Zeit/GPS, quelle fotoapparat, xxh128 eindeutig, original relativ),
  JPEG ≤ 3072 px ohne Metadaten in den Bucket.
- **Kamera-Register** (Systemkarte KAMERAS.md, Schema beim Plate Assistant): Clips über die Seriennummer aus dem Clip
  einer Kamera zuordnen (`clip.kamera` = Rolle A/B des Projekts, dazu Seriennummer). Unglaubwürdiges Aufnahmedatum
  (nicht gestellte Kamerauhr, z. B. 2012) erzeugt eine Warnung im Bericht und kein `karte.erste_aufnahme` (gebaut).
- **Studio im Baum** (Systemkarte „Übersicht, Studio-Spiegel, VFX“): Drehort STUDIO mit gespiegelten Einstellungen und
  Studio-Takes der Stage; Studio-Karten zusätzlich in `karte`/`clip` mit `clip.studio_take_id` (nicht `take_id`).
  Studio-Takes darf der Ingest **bewerten und mit Notiz versehen** (nur diese zwei Felder, Recht kommt mit 0022).
  Regeln 0022 (plate-assistant `docs/SCHEMA-STUDIO-VFX.md` Fassung 2): höchstens `take_id` oder `studio_take_id`;
  beim Umhängen im selben Aufruf zuerst `take_id` = null, dann `studio_take_id`. `einstellung` nur lesen.
- **VFX-Rücklauf** (`plate_version`, Entwurf Plate Assistant SCHEMA-STUDIO-VFX 1.3): Version 0 = Kamera-Clip ohne
  Transcode (Abspielfassung von Hand); VFX-Fassungen 1, 2 … mit Pfad relativ zum Projektordner, Prüfsumme/MHL,
  Farbraum, Zustand geliefert/freigegeben/verworfen. Fest: projekt_id, take_id, version, art; Version eindeutig je
  Take auch unter gelöschten (`version_vergeben`); `pfad`/`mhl_pfad` relativ (kein /, ://, .., Laufwerk);
  `abspielbar` nur mit pfad; `xxh128` 32 kleine Hex-Zeichen.
- **Regel beim späteren Bearbeiten von Plates** (Systemkarte b2ade5a, Marlon 10.10.2026): `plate.art` ('plate' |
  'location') nur ändern, solange die Einheit nichts trägt (kein Take, auch kein gelöschter, keine Fotos, kein HDRI,
  keine Messwerte, kein Soll-Wert); sonst neu anlegen. Der Server prüft es nicht, der Ingest muss es selbst prüfen.
- **Schritt 2 (wartet auf Rechte vom Plate Assistant):** Takes bewerten + Notiz, Take (und Plate) aus einem Clip
  anlegen, Plates vorab planen, Umbenennen/Verschieben/Papierkorb. Jüngste Änderung gewinnt, Löschen nur Papierkorb.
- **Umbenennen samt Kurzname** (Drehort und Projekt): Ordner auf allen erreichbaren Zielen umbenennen, Pfade in
  Datenbank und `_ingest.json` nachführen, fehlende Platten beim nächsten Einstecken; nie während eines Kopiervorgangs.
- **ULID für alle IDs** (auch Drehort, Karte, Clip), Bestand einmal umstellen (Migration Plate Assistant). Danach
  sucht der Ingest eine Karte über Projekt + Reel statt über eine ausgerechnete ID. Auch **neue Projekte** bekommen dann
  eine ULID (heute legt `plate.rs` `projekt-<kurzname>` an und verlässt sich auf das Zusammenführen gleicher IDs; nach
  der Umstellung braucht es dafür die Eindeutigkeit des Kurznamens am Server). Studio-Slate ist `STUDIO-NN` (Stage).

## Datenfluss (Entscheid Marlon 10.10.2026, Systemkarte a4aac00 / 15df122)

Vor dem Plate-Dreh nur Robustheit, gebaut in 0.1.30: Nachträge statt verlorener Fehler nach dem Bericht, ohne Netz
gemerkte Projekte/Drehorte (fester Kurzname), Nachtragen in die Datenbank aus `_ingest.json`, Einsortieren auf jeder
Platte. **Ohne Zeitplan, sofort (Marlon 10.10.2026: „wir warten auf nichts“):** letztes Wort zur Zuordnung Clip ↔ Take
beim Ingest. ~~Mehrdeutiges in beide Richtungen nach „Zu klären“; Zeitfenster nur im Projekt am Drehtag ± 1, höchstens
30 min~~ (c139668); ~~Info 1 `PA:`/`ST:` als erste Wahl~~ (gebaut, Ort im Clip am Mini-Test bestätigen); ~~QR der Klappe~~ (gebaut, an
echter Klappe prüfen); ~~im Studio `studio_take` statt CSV, `clip.studio_take_id`~~ (gebaut; die CSV der Stage nur noch als Rückfall ohne
Konto); offen: `qr` in `clip.zuordnung` nach Migration 0029 (bis dahin `info1`); `ingest.karte` fällt weg, sobald die Stage `clip` liest (die CSV bleibt für
Resolve); HDRI aufs NAS und Pfadregel: abgestimmt (Systemkarte 7f256b7, „Pfade und HDRI“). Pfade relativ zum Drehordner
(`<ordner_datum>_<Kurzname>`, über `dreh_id`) bzw. ohne Drehort zum Projektordner, Ablage `nas` | `platte:<Kennung>`;
`karte.ordner_datum`/`karte.ablage` und `qr` kommen mit 0029 (baut der Plate Assistant auf Marlons Wort; erst nach
Bestätigung von aussen schreiben). HDRI: EXR, `_ki.exr`, Vorschau und `roh/` mit ASC MHL nach `09_HDRI/<hdri_id>/` (vorher `06_HDRI`; 06 ist durch `06_EXPORT` belegt, Karte 10.11.2026),
Rohdaten im Bucket erst löschen bei `projekt.kopien` geprüften Kopien, `linked` und Bericht ok; `ergebnis.jpg` und
`vorschau.jpg` im Bucket nie löschen, `vorschau_speicher` unverändert, `gesichert: {ablage, pfad, kopien, am}` erst nach
erfüllter Löschbedingung. Auf Ada nur ohne nDisplay (lokale Prüfung).

## Szene an der Einstellung (Entscheid Marlon 10.10.2026, wartet auf Stufe B beim Plate Assistant)

Szene am Projekt (Nummer, INT/EXT, Tag/Nacht, Kurzbeschreibung; Motive später). Haupt-Szene je Einstellung ergibt den
Slate Szene + Buchstabe (42A, je Szene über den Film, ohne I/O, über alle Arten); weitere Szenen n:m freiwillig. Ohne
Drehbuch bleibt `KURZNAME-NN` (Marlon 10.10.: Slate nach Szene, sobald die Einstellung eine Haupt-Szene hat; die
Ansicht nach Drehort/Szene ist ein Schalter und ändert den Slate nie). Pflege überall, **Ingest als Hauptort**: Szenenliste am Projekt, an der Einstellung
Haupt-Szene und weitere Szenen, auch nachträglich; Seitenleiste „Szene“ nutzt das. Nach dem ersten Take änderbar **mit
Warnung** („Clips tragen den alten Slate“). Braucht Migration Stufe B und Schreibrecht des Ingest auf `szene`, die
Verknüpfung und die Planfelder von `plate` (heute im Code gesperrt, erst nach BESITZ öffnen).

## Filmlogik (Systemkarte 64edac1 … 64185e7, wartet auf die Migrationen des Plate Assistant)

- Projektseite: Motive, Szenen, Drehorte, geplante Plates anlegen und bearbeiten (Schreibrecht wie die Stage, Regel im Code)
- Stufe A (0017): Drehort anlegen mit Kurzname (Vorschlag aus dem Namen, änderbar, 2–12 Zeichen, eindeutig im Projekt, Warnung bei Doppel, ID `dreh-<projekt>-<drehort>` klein; STUDIO fürs Studio); Ordner nach `dreh.kurzname` (vorbereitet); `plate.verwendung`, `plate.plan`
- Stufe B (0018): Motiv, Szene, Motiv ↔ Drehort, Plate ↔ Szene, Buchstabenzähler
- Stufe C (0019): Drehort ohne Datum: Ordnerdatum = Aufnahmedatum der Clips, Soll-Liste über `take.start_zeit`

## Phase 0: Prüfungen (laufen nebenher)

| Prüfung | Wer | Wann |
| --- | --- | --- |
| CAP-Info-Felder (`PA:<take.id>`) kommen im Clip/ALE an | Plate Assistant schreibt, Ingest liest | Mini-Test um den 20.10. |
| Entwerten an einer Ersatzkarte an der echten Amira | Marlon + Ingest | vor Freischalten der Funktion |
| DiffHDR auf Ada messen (Zeit, VRAM) | Ingest | vor Phase 4 |

## Phase 2: Zuordnung, Ordnerstruktur, Anbindung

- ~~Ordnerstruktur `<KURZNAME>/<Datum>_<Dreh>/01_KAMERA … 05_METADATEN`, Bericht nach `04_BERICHTE`~~ bestätigt und gebaut (Projekt vorerst als Text)
- Projekt aus der gemeinsamen Supabase auswählen, anlegen und ändern (Tabelle `projekt`, Paket `casebasel/stage-projekt` mit der Stage; entschieden 07.10.2026, Systemkarte 58963fa)
- ~~Plate Assistant lesen (Projekt, Drehort, Takes als Soll-Liste) und Projekt anlegen~~ gebaut (Anmeldung mit eigenem Benutzer, Passwort im Schlüsselbund); offen: Test, sobald Marlon Migrationen 0007–0010 anwendet und den Benutzer anlegt; Fotos; Rückmeldungen (`ingest_meldung`, eigene Migration später)
- ~~Clip ↔ Take: Clipname → Timecode-Überlappung; Klärungsliste~~ gebaut, ebenso Info 1 und Zeitfenster der Klappe (siehe Datenfluss)
- **Entscheid Marlon 10.10.2026 (Slate und Klappe):** draussen mit Schauspielern = „Einstellung“ im Plate Assistant,
  Plate ist eine Art davon (Feld für die Art an `plate`, z. B. 'plate'/'einstellung'; Schema folgt): nur Plates nach
  `02_PLATES`. ID überall: Info 1 und QR auf jeder Klappe, draussen `PA:<take.id>`, im Studio `ST:<ULID>` → `studio_take`
  (mit der Stage vereinbart, dort live 2a1193f: QR Q 25 × 25, Info 1 vor REC nur diese Zeichenkette; `STAGE:` als
  Rückfall mitlesen; offen: ob die Mini 0x0098 schreiben lässt). Studio-Modus im Plate Assistant ändert für den Ingest nichts.
- QR-Klappe (`PA:<take.id>` im Bild) lesen: **stärkste Quelle**, vor Info 1, Clipname, Timecode und Zeitfenster
  (Systemkarte SCHNITTSTELLEN „Clip ↔ Take“, 09.10.2026). Widersprechen sich QR und Info 1: nach dem QR zuordnen und
  den Clip mit Hinweis in die Klärungsliste (Info 1 kann vom vorigen Take stammen, wenn das Schreiben per CAP scheiterte).
  Lesefenster: erste und letzte 8 s des Clips (Klappe und ENDKLAPPE des Plate Assistant, je etwa 2 s nach bestätigtem
  REC bzw. vor dem Stoppen). Gleicher QR am Anfang und Ende ist kein Widerspruch; zwei verschiedene IDs → „Zu klären“
- ~~Soll-Liste Studio~~ gebaut (07.10.2026): Stage-CSV-Export, Abgleich nach Kamera+Reel, fehlende Clips als Hinweis vor der Freigabe; offen: Plate-Takes vom Plate Assistant als zweite Quelle
- ~~ART CMD: Neigung, Rollen, Objektiv pro Bild nach `05_METADATEN`, Mittel/Bereich~~ gebaut (optional, Pfad lokal); offen: Test mit echtem ART CMD und Clip, Vorzeichen prüfen, `aus_clip` an den Plate Assistant
- ~~ALE pro Karte aus den Clips (Start-TC, fps)~~ gebaut, gegen den Stage-Parser geprüft; ~~an den Stage-Server schicken~~ gebaut (`ingest.karte`), gemeinsam getestet; Stage ist seit 07.10.2026 in Betrieb, offen: erster Test im Studio mit einer echten Karte
- ~~`02_PLATES/`: pro Plate `plate.json` (Lage, Kamera, Takes mit Verweis auf den Clip, Referenz-Takes) und Referenzfotos~~ gebaut; offen: Test mit echten Daten
- ~~Projektseite: Plan und Stand eines Projekts (Drehorte, Plates, Takes, Fotos, HDRI), eingelesene Karten von den Zielen, Takes ohne Clip = Karte fehlt~~ gebaut (Wunsch Marlon 07.10.2026); offen: Studio-Takes der Stage (braucht Projekt am Take in der Stage), Test mit echten Daten

## Phase 3: HDRI ohne KI

HDRI-Dienst auf Ada (rechnet nur, wenn nDisplay nicht läuft): Debevec-Merge, Stitching, EXR mit Maske; Prüfen/Freigeben und Ausrichten in der App; Rohdaten aus Supabase Storage, Löschen erst nach geprüftem Ingest.

## Phase 4: KI-Stufen

Nadir (ComfyUI), Lichter (DiffHDR); „gemessen“ und „ergänzt“ getrennt sichtbar.

## Phase 5: DeckLink-Livebild

Neigung/Rollen aus dem SDI-Signal.

## Entscheidungen, die Marlon noch treffen muss

- ~~Farbwelt~~ entschieden: Kategorie-Standard (PRODUCT.md, DESIGN.md)
- Rolle `ingest_writer` in der Plate-Assistant-Supabase anlegen (Phase 2)
- Zugang von VM 170 zu Ada für Windows-Tests (oder Tests von Hand)
