//! Gaussian-Splat-Scans der PortalCam (XGRIDS), Marlon 04.12.2026, mit der Session gaussian-splat-remote abgestimmt
//! (Konzept dort `docs/KONZEPT.md`, Systemkarte BESITZ `11_SCAN`, SCHNITTSTELLEN „Scans der PortalCam“).
//!
//! Die Kamera hängt sich als Laufwerk `PortalCam` ein. Jeder Scan ist ein Ordner `model/<Name>_JJJJ-MM-TT-HHMMSS/`
//! (Ortszeit des Scan-Beginns) und wird **einzeln** wie eine Karte kopiert: einmal lesen, an alle Ziele, ohne Cache
//! zurücklesen, ASC MHL im Scanordner, Bericht. Ziel `<Drehordner>/11_SCAN/<Scanordner>/`.
//!
//! Danach prüft [`pruefen`] die geprüfte Kopie in Sekunden auf eine **Ampel**:
//! - **rot** (sperrt die Freigabe): `.xbin` fehlt oder passt nicht zu seinem eigenen Aufbau (abgeschnitten),
//!   `project_data/poses.csv` oder `project_data/log/project.json` fehlt oder ist unlesbar. Dazu kommt beim Einlesen
//!   „Prüfsumme der Kopie ≠ Kamera“ (dann gibt es keine gute Kopie).
//! - **gelb**: Trajektorie kürzer als 80 % der Scan-Dauer, Lücke über 1 s, Absturz der Kamera-Software (Coredump) im
//!   Zeitfenster des Scans, Vorschau-Modell fehlt oder ohne Punkte; ausserdem alles, was sich nicht prüfen liess.
//! - **grün**: sonst.
//!
//! Einzelne gekippte Bytes mitten im `.xbin` findet nur die Prüfsumme, nicht dieser Strukturcheck; es braucht beides.
//!
//! 🔴 `project.json` und der `.xbin`-Kopf enthalten Seriennummer und Benutzerkennung. Gelesen werden nur die Felder
//! unten; nichts davon landet in Texten, Dateien oder im Repo (Tests nur mit synthetischen Dateien).

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{NaiveDateTime, TimeDelta};
use serde::{Deserialize, Serialize};

/// Volume-Name der Kamera.
pub const GERAET: &str = "PortalCam";
/// Ordner der Scans auf der Kamera.
pub const MODELL_ORDNER: &str = "model";
/// Zusammenfassung eines eingelesenen Scans neben dem Bericht (`04_BERICHTE/<Scanordner>_scan.json`).
pub const ENDUNG: &str = "_scan.json";
/// Merkdatei des Ingest für die Ada, neben dem Scanordner (`11_SCAN/<Scanordner>.scan-auftrag.json`).
pub const AUFTRAG_ENDUNG: &str = ".scan-auftrag.json";
/// Ergebnis der Ada, neben dem Scanordner (`11_SCAN/<Scanordner>.scan-ergebnis.json`); schreibt nur die Ada.
pub const ERGEBNIS_ENDUNG: &str = ".scan-ergebnis.json";
/// Früher geplante Ausgabe der Ada neben dem Scanordner; seit dem neuen Grundbild (Marlon 04.12.2026) liegt der Export
/// im Projekt unter `10_SCANS/<Drehordner>/<Scan>`. Ordner mit dieser Endung gelten trotzdem nie als Scan.
pub const LCC_ENDUNG: &str = "_LCC";
pub const FORMAT: u32 = 1;

/// Trajektorie muss mindestens diesen Anteil der Scan-Dauer abdecken (Referenz Restaurant: 370 von 385 s = 96 %).
const TRAJEKTORIE_MINDESTENS: f64 = 0.8;
/// Grösste erlaubte Lücke zwischen zwei Posen (10 Hz).
const LUECKE_HOECHSTENS_S: f64 = 1.0;
/// |q| einer Pose darf so weit von 1 abweichen.
const QUATERNION_TOLERANZ: f64 = 0.01;
/// Zeitfenster für Coredumps: ab kurz vor dem Beginn bis eine Weile nach dem Ende (die Kamera rechnet danach noch
/// die Vorschau; ein Absturz dabei gehört zum Scan).
const ABSTURZ_VORHER_S: i64 = 60;
const ABSTURZ_NACHHER_S: i64 = 600;
/// Ein `.xbin` endet auf einer 4-KiB-Grenze; die Füllung nach dem Index ist kürzer.
const XBIN_GRENZE: u64 = 4096;

/// Name eines Scanordners: `<Titel>_JJJJ-MM-TT-HHMMSS` (Ortszeit des Beginns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanName {
    pub titel: String,
    pub beginn: NaiveDateTime,
}

pub fn name_lesen(ordner: &str) -> Option<ScanName> {
    let (titel, stempel) = ordner.rsplit_once('_')?;
    if stempel.len() != 17 {
        return None;
    }
    let beginn = NaiveDateTime::parse_from_str(stempel, "%Y-%m-%d-%H%M%S").ok()?;
    Some(ScanName { titel: titel.to_owned(), beginn })
}

/// Ein Scan auf der Kamera, für die Auswahl beim Einlesen.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanQuelle {
    pub pfad: PathBuf,
    /// Ordnername wie auf der Kamera (auch der Ordnername im Ziel).
    pub ordner: String,
    pub titel: String,
    /// `JJJJ-MM-TT`, Ortszeit des Beginns (für den Drehort-Vorschlag).
    pub datum: String,
    /// `HH:MM:SS`
    pub zeit: String,
    pub bytes: u64,
    pub dateien: usize,
}

fn hat_xbin(ordner: &Path) -> bool {
    std::fs::read_dir(ordner).into_iter().flatten().flatten().any(|e| ist_xbin(&e.file_name().to_string_lossy()))
}

fn ist_xbin(name: &str) -> bool {
    !name.starts_with('.') && name.to_ascii_lowercase().ends_with(".xbin")
}

/// Ist `pfad` ein Scanordner auf der Kamera (`…/model/<Name>_JJJJ-MM-TT-HHMMSS/` mit `.xbin`)?
pub fn ist_scanordner(pfad: &Path) -> bool {
    let im_modell = pfad.parent().and_then(Path::file_name).is_some_and(|n| n.eq_ignore_ascii_case(MODELL_ORDNER));
    let name = pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    im_modell && name_lesen(&name).is_some() && pfad.is_dir() && hat_xbin(pfad)
}

/// Ist `wurzel` eine PortalCam (`model/` mit mindestens einem Scanordner)?
pub fn ist_portalcam(wurzel: &Path) -> bool {
    !auflisten(wurzel).is_empty()
}

/// Alle Scans unter `<wurzel>/model/`, ältester zuerst.
pub fn auflisten(wurzel: &Path) -> Vec<ScanQuelle> {
    let Some(modell) = std::fs::read_dir(wurzel)
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(MODELL_ORDNER) && e.path().is_dir())
        .map(|e| e.path())
    else {
        return vec![];
    };
    let mut liste: Vec<ScanQuelle> = std::fs::read_dir(&modell)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let ordner = e.file_name().to_string_lossy().into_owned();
            let name = name_lesen(&ordner)?;
            let pfad = e.path();
            if !hat_xbin(&pfad) {
                return None;
            }
            let (bytes, dateien) = crate::kopie::ueberblick(&pfad).map(|u| (u.bytes, u.dateien)).unwrap_or((0, 0));
            Some(ScanQuelle {
                ordner,
                titel: name.titel,
                datum: name.beginn.format("%Y-%m-%d").to_string(),
                zeit: name.beginn.format("%H:%M:%S").to_string(),
                pfad,
                bytes,
                dateien,
            })
        })
        .collect();
    liste.sort_by(|a, b| (&a.datum, &a.zeit, &a.ordner).cmp(&(&b.datum, &b.zeit, &b.ordner)));
    liste
}

// ---------------------------------------------------------------------------------------------------------------
// Ampel

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Ampel {
    Gruen,
    Gelb,
    Rot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Befund {
    pub stufe: Ampel,
    pub text: String,
}

/// Messwerte des Scans für Anzeige und Bericht (ohne Seriennummer und Benutzerkennung).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kennzahlen {
    /// Ortszeit des Beginns aus dem Ordnernamen, `JJJJ-MM-TT HH:MM:SS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beginn: Option<String>,
    /// `ProjectInfo.ScanTime` (Sekunden).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_dauer_s: Option<f64>,
    /// Erste bis letzte Pose in `poses.csv`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trajektorie_s: Option<f64>,
    #[serde(default)]
    pub posen: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groesste_luecke_s: Option<f64>,
    /// `ProjectInfo.MoveDistance` (Meter).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strecke_m: Option<f64>,
    /// Punkte der Vorschau-Punktwolke (`project_data/model/metadata.json`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub punkte_vorschau: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modell: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub software: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xbin_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pruefung {
    pub ampel: Ampel,
    pub befunde: Vec<Befund>,
    pub kennzahlen: Kennzahlen,
}

impl Pruefung {
    /// Ampel rot ohne eigene Prüfung (z. B. keine gute Kopie).
    pub fn rot(text: impl Into<String>) -> Self {
        Pruefung {
            ampel: Ampel::Rot,
            befunde: vec![Befund { stufe: Ampel::Rot, text: text.into() }],
            kennzahlen: Kennzahlen::default(),
        }
    }

    /// Befunde einer Stufe als ein Satz („Trajektorie …; Lücke …“).
    pub fn text(&self, stufe: Ampel) -> String {
        self.befunde.iter().filter(|b| b.stufe == stufe).map(|b| b.text.as_str()).collect::<Vec<_>>().join("; ")
    }
}

struct Sammler(Vec<Befund>);

impl Sammler {
    fn rot(&mut self, t: impl Into<String>) {
        self.0.push(Befund { stufe: Ampel::Rot, text: t.into() });
    }
    fn gelb(&mut self, t: impl Into<String>) {
        self.0.push(Befund { stufe: Ampel::Gelb, text: t.into() });
    }
}

/// Prüft einen Scanordner (Kamera oder Kopie). Liest nur Kopf und Ende des `.xbin`, dazu die kleinen Dateien.
pub fn pruefen(ordner: &Path) -> Pruefung {
    let mut b = Sammler(Vec::new());
    let mut k = Kennzahlen::default();
    let name = ordner.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let scan_name = name_lesen(&name);
    k.beginn = scan_name.as_ref().map(|n| n.beginn.format("%Y-%m-%d %H:%M:%S").to_string());

    // Rohdaten
    let mut xbin: Vec<PathBuf> = std::fs::read_dir(ordner)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| ist_xbin(&e.file_name().to_string_lossy()) && e.path().is_file())
        .map(|e| e.path())
        .collect();
    xbin.sort();
    if xbin.is_empty() {
        b.rot("Rohdaten fehlen: keine .xbin-Datei im Scanordner");
    }
    let mut xbin_bytes = 0u64;
    for x in &xbin {
        let datei = x.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match xbin_pruefen(x) {
            Ok(g) => xbin_bytes += g,
            Err(e) => b.rot(format!("{datei}: {e}")),
        }
    }
    k.xbin_bytes = (!xbin.is_empty()).then_some(xbin_bytes);

    // Projektangaben (nur die nötigen Felder; Seriennummer und Benutzer bleiben ungelesen)
    let projekt = ordner.join("project_data/log/project.json");
    let mut start_ms: Option<i64> = None;
    match std::fs::read(&projekt) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => b.rot("project_data/log/project.json fehlt"),
        Err(e) => b.rot(format!("project_data/log/project.json nicht lesbar: {e}")),
        Ok(daten) => match serde_json::from_slice::<serde_json::Value>(&daten) {
            Err(_) => b.rot("project_data/log/project.json ist kein gültiges JSON"),
            Ok(v) => {
                let info = &v["ProjectInfo"];
                k.scan_dauer_s = zahl(&info["ScanTime"]).filter(|s| *s > 0.0);
                k.strecke_m = zahl(&info["MoveDistance"]);
                start_ms = zahl(&info["Timestamp"]).map(|t| t as i64);
                k.modell = text(&v["DeviceInfo"]["DeviceModel"]);
                k.software = text(&v["DeviceInfo"]["SoftwareVersion"]);
                if k.scan_dauer_s.is_none() {
                    b.gelb("Scan-Dauer (ProjectInfo.ScanTime) fehlt: Länge der Trajektorie nicht prüfbar");
                }
            }
        },
    }

    // Trajektorie
    let posen = ordner.join("project_data/poses.csv");
    match std::fs::read(&posen) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => b.rot("project_data/poses.csv fehlt"),
        Err(e) => b.rot(format!("project_data/poses.csv nicht lesbar: {e}")),
        Ok(daten) => posen_pruefen(&daten, &mut k, &mut b),
    }

    // Abstürze der Kamera-Software während des Scans
    let fenster = scan_name.as_ref().map(|n| n.beginn).or_else(|| ortszeit(start_ms?, &projekt)).map(|beginn| {
        let dauer = k.scan_dauer_s.unwrap_or(0.0).round() as i64;
        (beginn - TimeDelta::seconds(ABSTURZ_VORHER_S), beginn + TimeDelta::seconds(dauer + ABSTURZ_NACHHER_S))
    });
    let logs = ordner.join("project_data/log/lixel.zip");
    if !logs.is_file() {
        b.gelb("Gerätelogs (project_data/log/lixel.zip) fehlen: Abstürze nicht prüfbar");
    } else {
        match (coredumps(&logs), fenster) {
            (Err(e), _) => b.gelb(format!("Gerätelogs (lixel.zip) nicht lesbar ({e}): Abstürze nicht prüfbar")),
            (Ok(_), None) => b.gelb("Beginn des Scans unbekannt: Abstürze nicht prüfbar"),
            (Ok(liste), Some((von, bis))) => {
                let mut im_scan: Vec<NaiveDateTime> = liste.into_iter().filter(|t| *t >= von && *t <= bis).collect();
                im_scan.sort();
                if !im_scan.is_empty() {
                    let zeiten = im_scan.iter().map(|t| t.format("%H:%M:%S").to_string()).collect::<Vec<_>>();
                    b.gelb(format!(
                        "Absturz der Kamera-Software während des Scans ({} Coredump{}, {})",
                        im_scan.len(),
                        if im_scan.len() == 1 { "" } else { "s" },
                        zeiten.join(", ")
                    ));
                }
            }
        }
    }

    // Vorschau-Modell der Kamera
    let meta = ordner.join("project_data/model/metadata.json");
    match std::fs::read(&meta).ok().map(|d| serde_json::from_slice::<serde_json::Value>(&d)) {
        None => b.gelb("Vorschau-Modell der Kamera fehlt (project_data/model/metadata.json)"),
        Some(Err(_)) => b.gelb("Vorschau-Modell nicht lesbar (project_data/model/metadata.json)"),
        Some(Ok(v)) => {
            k.punkte_vorschau = v["points"].as_u64();
            if k.punkte_vorschau.unwrap_or(0) == 0 {
                b.gelb("Vorschau-Modell der Kamera ohne Punkte");
            }
        }
    }

    let ampel = b.0.iter().map(|x| x.stufe).max().unwrap_or(Ampel::Gruen);
    Pruefung { ampel, befunde: b.0, kennzahlen: k }
}

fn zahl(v: &serde_json::Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())
}

fn text(v: &serde_json::Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// Ortszeit des Beginns aus `ProjectInfo.Timestamp` und `DeviceInfo.TimeZone`, falls der Ordnername nicht lesbar ist.
fn ortszeit(start_ms: i64, projekt: &Path) -> Option<NaiveDateTime> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(projekt).ok()?).ok()?;
    let zone: chrono_tz::Tz = v["DeviceInfo"]["TimeZone"].as_str()?.parse().ok()?;
    Some(chrono::DateTime::from_timestamp_millis(start_ms)?.with_timezone(&zone).naive_local())
}

/// Prüft den eigenen Aufbau eines `.xbin` („XBAG“): an 0x18 der Index-Offset (u64 LE), dort die Länge des Index
/// (u32 LE, zählt ab dem Offset samt diesem Feld), danach `0x20` bis zur nächsten 4-KiB-Grenze = Dateiende.
/// An allen drei Referenz-Scans bestätigt (16.10.2026, Firmware V3.2.5: Füllung 1 623, 1 089 und 897 Byte).
/// Gibt die Dateigrösse zurück.
pub fn xbin_pruefen(pfad: &Path) -> Result<u64, String> {
    let mut f = std::fs::File::open(pfad).map_err(|e| format!("nicht lesbar ({e})"))?;
    let groesse = f.metadata().map_err(|e| format!("nicht lesbar ({e})"))?.len();
    if groesse < 0x20 {
        return Err(format!("abgeschnitten: nur {groesse} Byte"));
    }
    let mut kopf = [0u8; 0x20];
    f.read_exact(&mut kopf).map_err(|e| format!("Kopf nicht lesbar ({e})"))?;
    if &kopf[0..4] != b"XBAG" {
        return Err("kein XBAG-Kopf: keine Rohdaten der PortalCam oder beschädigt".into());
    }
    let index = u64::from_le_bytes(kopf[0x18..0x20].try_into().expect("8 Byte"));
    if index < 0x20 || index.saturating_add(4) > groesse {
        return Err(format!(
            "abgeschnitten: der Index liegt laut Kopf bei Byte {index}, die Datei hat nur {groesse} Byte"
        ));
    }
    f.seek(SeekFrom::Start(index)).map_err(|e| format!("Index nicht lesbar ({e})"))?;
    let mut feld = [0u8; 4];
    f.read_exact(&mut feld).map_err(|e| format!("Index nicht lesbar ({e})"))?;
    let laenge = u64::from(u32::from_le_bytes(feld));
    let ende = index + laenge;
    if laenge < 4 || ende > groesse {
        return Err(format!("abgeschnitten: der Index endet laut Länge bei Byte {ende}, die Datei hat {groesse} Byte"));
    }
    let fuellung = groesse - ende;
    if groesse % XBIN_GRENZE != 0 {
        return Err(format!("abgeschnitten: Dateiende ({groesse} Byte) liegt nicht auf einer 4-KiB-Grenze"));
    }
    if fuellung >= XBIN_GRENZE {
        return Err(format!(
            "nach dem Index folgen {fuellung} Byte statt höchstens {}: passt nicht zum Aufbau",
            XBIN_GRENZE - 1
        ));
    }
    let mut rest = vec![0u8; fuellung as usize];
    f.seek(SeekFrom::Start(ende)).map_err(|e| format!("Ende nicht lesbar ({e})"))?;
    f.read_exact(&mut rest).map_err(|e| format!("Ende nicht lesbar ({e})"))?;
    if rest.iter().any(|&x| x != 0x20) {
        return Err("Füllung nach dem Index stimmt nicht: Ende der Datei beschädigt".into());
    }
    Ok(groesse)
}

/// `poses.csv`: ohne Kopfzeile, 8 Spalten (Unix-Zeit in s, x, y, z, Quaternion), 10 Hz.
fn posen_pruefen(daten: &[u8], k: &mut Kennzahlen, b: &mut Sammler) {
    let Ok(text) = std::str::from_utf8(daten) else {
        return b.rot("project_data/poses.csv ist keine Textdatei");
    };
    let zeilen: Vec<(usize, &str)> =
        text.lines().enumerate().map(|(i, z)| (i + 1, z.trim())).filter(|(_, z)| !z.is_empty()).collect();
    let mut zeiten = Vec::with_capacity(zeilen.len());
    let mut kaputt = Vec::new();
    let mut lage_falsch = 0usize;
    for (i, (nr, z)) in zeilen.iter().enumerate() {
        let werte: Vec<f64> = z.split(',').filter_map(|w| w.trim().parse::<f64>().ok()).collect();
        if werte.len() != 8 || z.split(',').count() != 8 || !werte.iter().all(|w| w.is_finite()) {
            kaputt.push((i, *nr));
            continue;
        }
        let q = (werte[4] * werte[4] + werte[5] * werte[5] + werte[6] * werte[6] + werte[7] * werte[7]).sqrt();
        if (q - 1.0).abs() > QUATERNION_TOLERANZ {
            lage_falsch += 1;
        }
        zeiten.push(werte[0]);
    }
    k.posen = zeiten.len();
    if zeiten.is_empty() {
        return b.rot("project_data/poses.csv enthält keine Pose");
    }
    match kaputt.as_slice() {
        [] => {}
        // Nur die letzte Zeile halb: Kamera beim Schreiben unterbrochen, der Rest ist brauchbar.
        [(i, nr)] if *i == zeilen.len() - 1 => {
            b.gelb(format!("project_data/poses.csv: letzte Zeile ({nr}) unvollständig"))
        }
        [(_, nr), ..] => {
            return b.rot(format!(
                "project_data/poses.csv unlesbar: {} Zeile{} ohne 8 Zahlen (zuerst Zeile {nr})",
                kaputt.len(),
                if kaputt.len() == 1 { "" } else { "n" }
            ))
        }
    }
    if lage_falsch > 0 {
        b.gelb(format!("Lage unplausibel in {lage_falsch} von {} Posen (|q| ≠ 1)", zeiten.len()));
    }
    let dauer = zeiten[zeiten.len() - 1] - zeiten[0];
    k.trajektorie_s = Some(runden(dauer));
    let mut luecke = 0.0f64;
    let mut luecke_bei = 0.0f64;
    let mut rueckwaerts = 0usize;
    for w in zeiten.windows(2) {
        let d = w[1] - w[0];
        if d <= 0.0 {
            rueckwaerts += 1;
        }
        if d > luecke {
            luecke = d;
            luecke_bei = w[0] - zeiten[0];
        }
    }
    k.groesste_luecke_s = (zeiten.len() > 1).then(|| runden(luecke));
    if rueckwaerts > 0 {
        b.gelb(format!("Zeit in der Trajektorie springt {rueckwaerts}-mal zurück"));
    }
    if luecke > LUECKE_HOECHSTENS_S {
        b.gelb(format!("Lücke von {:.1} s in der Trajektorie (nach {:.0} s)", luecke, luecke_bei));
    }
    if let Some(scan) = k.scan_dauer_s {
        if dauer < TRAJEKTORIE_MINDESTENS * scan {
            b.gelb(format!(
                "Trajektorie deckt nur {:.0} s von {:.0} s Scan-Dauer ab ({:.0} %)",
                dauer,
                scan,
                100.0 * dauer / scan
            ));
        }
    }
}

fn runden(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Änderungszeiten (Ortszeit der Kamera, DOS-Zeit im ZIP) aller Coredumps in `lixel.zip` (`…/coredump/…`). Die Namen
/// tragen kein Datum; alte Dumps früherer Tage liegen im Normalfall mit darin.
fn coredumps(zip: &Path) -> Result<Vec<NaiveDateTime>, String> {
    let datei = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let mut archiv = zip::ZipArchive::new(datei).map_err(|e| e.to_string())?;
    let mut zeiten = Vec::new();
    for i in 0..archiv.len() {
        let eintrag = archiv.by_index_raw(i).map_err(|e| e.to_string())?;
        let name = eintrag.name().replace('\\', "/");
        if eintrag.is_dir() || !name.split('/').any(|t| t.eq_ignore_ascii_case("coredump")) {
            continue;
        }
        if let Some(t) = eintrag.last_modified().and_then(|t| {
            chrono::NaiveDate::from_ymd_opt(t.year().into(), t.month().into(), t.day().into())?.and_hms_opt(
                t.hour().into(),
                t.minute().into(),
                t.second().into(),
            )
        }) {
            zeiten.push(t);
        }
    }
    Ok(zeiten)
}

// ---------------------------------------------------------------------------------------------------------------
// Zusammenfassung eines eingelesenen Scans (`04_BERICHTE/<Scanordner>_scan.json`, auf jeder guten Kopie)

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Zusammenfassung {
    pub format: u32,
    pub scan: String,
    /// Erstes Einlesen von der Kamera (RFC 3339).
    pub beginn: String,
    pub version: String,
    pub freigegeben: bool,
    pub unabhaengige_kopien: usize,
    pub mindest_kopien: usize,
    pub grund: String,
    pub pruefung: Pruefung,
    /// Kopien, die der Ingest geprüft geschrieben hat.
    #[serde(default)]
    pub kopien: Vec<KopieEintrag>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projekt: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KopieEintrag {
    pub ablage: String,
    /// `platte`, `nas` oder `unbestimmt`
    pub art: String,
    /// Kennung des Geräts (`geraet::Kennung::wert`): verschiedene Werte = unabhängige Kopien.
    #[serde(default)]
    pub geraet: String,
    /// Gerät sicher bestimmt (sonst zählt die Kopie nicht als unabhängig).
    #[serde(default)]
    pub sicher: bool,
    pub geprueft_am: String,
}

pub fn zusammenfassung_pfad(scanordner: &Path) -> PathBuf {
    let name = scanordner.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    crate::struktur::berichtordner(scanordner).join(format!("{name}{ENDUNG}"))
}

pub fn zusammenfassung_lesen(scanordner: &Path) -> Option<Zusammenfassung> {
    serde_json::from_slice(&std::fs::read(zusammenfassung_pfad(scanordner)).ok()?).ok()
}

pub fn zusammenfassung_schreiben(scanordner: &Path, z: &Zusammenfassung) -> std::io::Result<PathBuf> {
    let pfad = zusammenfassung_pfad(scanordner);
    if let Some(o) = pfad.parent() {
        std::fs::create_dir_all(o)?;
    }
    atomar_schreiben(&pfad, &serde_json::to_vec_pretty(z).map_err(std::io::Error::other)?)?;
    Ok(pfad)
}

/// Schreibt zuerst `<datei>.tmp`, bringt sie auf die Platte und benennt sie dann um: Wer liest (die Ada über SMB),
/// sieht nie eine halbe Datei.
pub fn atomar_schreiben(pfad: &Path, inhalt: &[u8]) -> std::io::Result<()> {
    let mut tmp = pfad.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    crate::sicher_schreiben(&tmp, inhalt)?;
    if let Err(e) = std::fs::rename(&tmp, pfad) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Some(o) = pfad.parent() {
        crate::ohne_cache::ordner_sichern(o)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Merkdatei für die Ada und Ergebnis der Ada (Systemkarte SCHNITTSTELLEN „Scans der PortalCam“)

/// Gewünschte Stufe auf der Ada: `import` (prüfen, LCC-Projekt in bester Qualität anlegen, nicht rechnen), `voll`
/// (rechnen, Export ins Projekt). `slam` ist gestrichen (Marlon 04.12.2026: LCC rechnet SLAM nicht getrennt), bleibt
/// aber lesbar und gilt wie `voll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Stufe {
    Import,
    Slam,
    Voll,
}

/// Datei des Scans mit der Prüfsumme der Kamera (aus der ersten ASC-MHL-Generation, beim Einlesen gerechnet).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuftragDatei {
    pub pfad: String,
    pub groesse: u64,
    pub xxh128: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FruehererAuftrag {
    pub auftrag_id: String,
    pub stufe: Stufe,
    pub erstellt: String,
}

/// `11_SCAN/<Scanordner>.scan-auftrag.json`: schreibt nur der Ingest, erst wenn die NAS-Kopie geprüft ist, atomar.
/// Nachbestellen (höhere Stufe) schreibt die Datei neu mit neuer `auftragId` und neuem `erstellt`; der alte Auftrag
/// wandert nach `frueher`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Auftrag {
    pub format: u32,
    pub scan: String,
    /// `sa-` + 32 Hex, neu je Bestellung.
    pub auftrag_id: String,
    pub stufe: Stufe,
    /// RFC 3339 (UTC), neu je Bestellung.
    pub erstellt: String,
    /// Kurzname des Projekts (Ordner unter der Ablage).
    pub projekt: String,
    /// `<Datum>_<DREHORT>`
    pub drehordner: String,
    /// Scanordner relativ zur Ablage, mit `/`: `<KURZNAME>/<Datum>_<DREHORT>/11_SCAN/<Scanordner>`.
    pub pfad: String,
    /// ASC-MHL-Historie relativ zum Scanordner (`ascmhl`, Kette `ascmhl/ascmhl_chain.xml`).
    pub mhl: String,
    pub groesse: u64,
    /// Dateien des Scans (ohne `ascmhl/`) mit der Prüfsumme der Kamera: gegen sie prüft die Ada ihre lokale Kopie.
    pub dateien: Vec<AuftragDatei>,
    /// Sofort-Check des Ingest.
    pub ampel: Ampel,
    pub befunde: Vec<Befund>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modell: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub software: Option<String>,
    pub rechner: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frueher: Vec<FruehererAuftrag>,
}

/// Was die Ada gerade tut oder getan hat. Unbekannte Werte (neuere Ada) bleiben lesbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AdaZustand {
    Wartet,
    Laeuft,
    Pausiert,
    Fertig,
    Fehler,
    #[serde(other)]
    Unbekannt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AdaAmpel {
    Gruen,
    Gelb,
    Rot,
    /// LCC-Version nicht getestet: kein falsches Grün.
    Ungetestet,
    #[serde(other)]
    Unbekannt,
}

/// `11_SCAN/<Scanordner>.scan-ergebnis.json`: schreibt nur die Ada (gaussian-splat-remote), atomar; der Ingest liest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ergebnis {
    #[serde(default)]
    pub format: u32,
    #[serde(default)]
    pub scan: String,
    /// Auftrag, auf den sich das Ergebnis bezieht (`auftragId` und `erstellt` aus der Merkdatei).
    #[serde(default)]
    pub auftrag_id: Option<String>,
    #[serde(default)]
    pub auftrag_erstellt: Option<String>,
    #[serde(default)]
    pub stufe: Option<Stufe>,
    pub zustand: AdaZustand,
    #[serde(default)]
    pub ampel: Option<AdaAmpel>,
    #[serde(default)]
    pub befunde: Vec<Befund>,
    /// Lokale Kopie auf der Ada passt zu den Prüfsummen der Kamera.
    #[serde(default)]
    pub kopie_geprueft: Option<bool>,
    #[serde(default)]
    pub lcc_version: Option<String>,
    #[serde(default)]
    pub lcc_getestet: Option<bool>,
    /// Export nach „voll“, relativ zum Projektordner: `10_SCANS/<drehordner>/<Scanordner>` (bei „import“ leer).
    #[serde(default)]
    pub ausgabe: Option<String>,
    #[serde(default)]
    pub rechner: Option<String>,
    #[serde(default)]
    pub begonnen: Option<String>,
    #[serde(default)]
    pub fertig: Option<String>,
    #[serde(default)]
    pub aktualisiert: Option<String>,
}

fn neben(scanordner: &Path, endung: &str) -> PathBuf {
    let name = scanordner.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    scanordner.with_file_name(format!("{name}{endung}"))
}

pub fn auftrag_pfad(scanordner: &Path) -> PathBuf {
    neben(scanordner, AUFTRAG_ENDUNG)
}

pub fn ergebnis_pfad(scanordner: &Path) -> PathBuf {
    neben(scanordner, ERGEBNIS_ENDUNG)
}

pub fn auftrag_lesen(scanordner: &Path) -> Option<Auftrag> {
    serde_json::from_slice(&std::fs::read(auftrag_pfad(scanordner)).ok()?).ok()
}

pub fn auftrag_schreiben(scanordner: &Path, a: &Auftrag) -> std::io::Result<PathBuf> {
    let pfad = auftrag_pfad(scanordner);
    atomar_schreiben(&pfad, &serde_json::to_vec_pretty(a).map_err(std::io::Error::other)?)?;
    Ok(pfad)
}

/// Ergebnis der Ada; `Err` mit Grund, wenn die Datei da, aber nicht lesbar ist.
pub fn ergebnis_lesen(scanordner: &Path) -> Option<Result<Ergebnis, String>> {
    let daten = std::fs::read(ergebnis_pfad(scanordner)).ok()?;
    Some(serde_json::from_slice(&daten).map_err(|e| format!("Ergebnis der Ada nicht lesbar: {e}")))
}

/// Gehört das Ergebnis zum aktuellen Auftrag? (gleiche `auftragId`, sonst gleiches `erstellt`)
pub fn ergebnis_passt(auftrag: &Auftrag, ergebnis: &Ergebnis) -> bool {
    match (&ergebnis.auftrag_id, &ergebnis.auftrag_erstellt) {
        (Some(id), _) => id == &auftrag.auftrag_id,
        (None, Some(e)) => e == &auftrag.erstellt,
        (None, None) => false,
    }
}

/// Dateien eines Scans mit den Prüfsummen der Kamera: aus der ersten Generation der ASC-MHL-Historie der Kopie
/// (dort stehen die beim Einlesen von der Kamera gerechneten Werte).
pub fn kamera_pruefsummen(scanordner: &Path) -> std::io::Result<Vec<AuftragDatei>> {
    let generationen = crate::mhl::generationen_lesen(scanordner)?;
    let (_, erste) = generationen.into_iter().next().ok_or_else(|| std::io::Error::other("ASC MHL ohne Generation"))?;
    let mut dateien: Vec<AuftragDatei> = erste
        .into_iter()
        .filter(|d| !d.pfad.starts_with("ascmhl/"))
        .filter_map(|d| Some(AuftragDatei { xxh128: d.xxh128.clone()?, groesse: d.groesse, pfad: d.pfad }))
        .collect();
    dateien.sort_by(|a, b| a.pfad.cmp(&b.pfad));
    Ok(dateien)
}

// ---------------------------------------------------------------------------------------------------------------
// Kopien auf einer Ablage finden

/// Alle Scanordner unter einer Ablage (`<basis>/<KURZNAME>/<Dreh>/11_SCAN/<Scanordner>`), ohne zur Seite gelegte
/// (`_ALT_`) und ohne die Ausgabe der Ada (`_LCC`).
pub fn auf_ablage(basis: &Path) -> Vec<PathBuf> {
    let mut gefunden = Vec::new();
    let unterordner = |p: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(p)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.') && e.path().is_dir())
            .map(|e| e.path())
            .collect()
    };
    for projekt in unterordner(basis) {
        for dreh in unterordner(&projekt) {
            let scans = dreh.join(crate::struktur::SCAN);
            if !scans.is_dir() {
                continue;
            }
            for s in unterordner(&scans) {
                let n = s.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if n.contains("_ALT_") || n.ends_with(LCC_ENDUNG) || name_lesen(&n).is_none() {
                    continue;
                }
                gefunden.push(s);
            }
        }
    }
    gefunden.sort();
    gefunden
}

/// Scanordner relativ zur Ablage (`<KURZNAME>/<Dreh>/11_SCAN/<Scanordner>`), wenn er in einer Drehstruktur liegt.
pub fn relativ_zur_ablage(scanordner: &Path) -> Option<(PathBuf, String)> {
    let scan = scanordner.parent()?;
    if scan.file_name()? != crate::struktur::SCAN {
        return None;
    }
    let dreh = scan.parent()?;
    let projekt = dreh.parent()?;
    let basis = projekt.parent()?;
    let rel = [projekt.file_name()?, dreh.file_name()?, scan.file_name()?, scanordner.file_name()?]
        .iter()
        .map(|t| t.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    Some((basis.to_path_buf(), rel))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// Synthetischer Scan nach dem Aufbau der Referenz (ohne echte Seriennummer oder Kennung).
    pub(crate) struct Gebaut {
        pub ordner: PathBuf,
    }

    /// `.xbin` mit Kopf, Nutzdaten, Index der Länge `index_laenge` (samt 4-Byte-Feld) und Füllung bis 4 KiB.
    pub(crate) fn xbin(nutz: usize, index_laenge: u32) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(b"XBAG");
        d.extend_from_slice(&[2, 1, 0, 0]);
        d.extend_from_slice(&1_792_150_820_000_000u64.to_le_bytes());
        d.extend_from_slice(&4519u64.to_le_bytes());
        let index = (0x20 + nutz) as u64;
        d.extend_from_slice(&index.to_le_bytes());
        d.extend((0..nutz).map(|i| (i * 7 % 251) as u8));
        d.extend_from_slice(&index_laenge.to_le_bytes());
        d.extend(std::iter::repeat_n(0xAB, index_laenge as usize - 4));
        while d.len() % 4096 != 0 {
            d.push(0x20);
        }
        d
    }

    pub(crate) fn scan_bauen(wurzel: &Path, name: &str, posen: usize, scan_s: u64) -> Gebaut {
        let ordner = wurzel.join("model").join(name);
        let pd = ordner.join("project_data");
        std::fs::create_dir_all(pd.join("log")).unwrap();
        std::fs::create_dir_all(pd.join("model")).unwrap();
        std::fs::create_dir_all(ordner.join("external_data")).unwrap();
        let stempel = &name[name.len() - 17..];
        std::fs::write(ordner.join(format!("{stempel}.xbin")), xbin(10_000, 1234)).unwrap();
        let mut p = std::fs::File::create(pd.join("poses.csv")).unwrap();
        for i in 0..posen {
            writeln!(p, "{:.6},1.0,2.0,0.5,0,0,0.70710678,0.70710678", 1_792_150_823.415673 + i as f64 * 0.1).unwrap();
        }
        std::fs::write(pd.join("gnss.csv"), b"").unwrap();
        std::fs::write(pd.join("control_points.csv"), b"").unwrap();
        std::fs::write(pd.join("preview_photo.jpg"), [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
        std::fs::write(
            pd.join("log/project.json"),
            serde_json::json!({
                "DeviceInfo": {"DeviceModel": "PortalCam", "DeviceSN": "TEST-SN", "SoftwareVersion": "V3.2.5",
                               "TimeZone": "Europe/Zurich", "ActivitionInfo": {"UserName": "test"}},
                "ProjectInfo": {"ID": "TEST-SN-1", "ScanTime": scan_s, "MoveDistance": 142.17,
                                "Timestamp": 1_792_150_820_000u64}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(pd.join("log/data.ulg"), b"ULog").unwrap();
        zip_bauen(&pd.join("log/lixel.zip"), &[]);
        std::fs::write(pd.join("model/metadata.json"), br#"{"version":"2.0","name":"potree","points":426672}"#)
            .unwrap();
        std::fs::write(pd.join("model/octree.bin"), b"octree").unwrap();
        Gebaut { ordner }
    }

    /// `lixel.zip` mit einem Log und Coredumps zu den angegebenen Ortszeiten.
    pub(crate) fn zip_bauen(pfad: &Path, dumps: &[(&str, NaiveDateTime)]) {
        use zip::write::SimpleFileOptions;
        let mut z = zip::ZipWriter::new(std::fs::File::create(pfad).unwrap());
        let opt = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        z.start_file("var/log/syslog", opt).unwrap();
        z.write_all(b"log").unwrap();
        for (name, t) in dumps {
            use chrono::{Datelike, Timelike};
            let zeit = zip::DateTime::from_date_and_time(
                t.year() as u16,
                t.month() as u8,
                t.day() as u8,
                t.hour() as u8,
                t.minute() as u8,
                t.second() as u8,
            )
            .unwrap();
            z.start_file(format!("var/log/coredump/{name}"), opt.last_modified_time(zeit)).unwrap();
            z.write_all(b"dump").unwrap();
        }
        z.finish().unwrap();
    }

    const NAME: &str = "Restaurant_2026-10-16-134020";

    fn zeit(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    #[test]
    fn name_mit_unterstrich_im_titel() {
        let n = name_lesen("predigerhof_kreuzung_2026-10-16-114325").unwrap();
        assert_eq!(n.titel, "predigerhof_kreuzung");
        assert_eq!(n.beginn, zeit("2026-10-16 11:43:25"));
        assert!(name_lesen("Restaurant_2026-10-16").is_none());
        assert!(name_lesen("A001C003_261016_R1AB").is_none());
    }

    #[test]
    fn guter_scan_ist_gruen() {
        let t = tempfile::tempdir().unwrap();
        let g = scan_bauen(t.path(), NAME, 3700, 385);
        let p = pruefen(&g.ordner);
        assert_eq!(p.ampel, Ampel::Gruen, "{:?}", p.befunde);
        assert_eq!(p.kennzahlen.posen, 3700);
        assert_eq!(p.kennzahlen.trajektorie_s, Some(369.9));
        assert_eq!(p.kennzahlen.punkte_vorschau, Some(426_672));
        assert_eq!(p.kennzahlen.modell.as_deref(), Some("PortalCam"));
        let text = serde_json::to_string(&p).unwrap();
        assert!(!text.contains("TEST-SN") && !text.contains("\"test\""), "nie Seriennummer oder Benutzer: {text}");
        assert!(ist_portalcam(t.path()) && ist_scanordner(&g.ordner));
        let l = auflisten(t.path());
        assert_eq!((l.len(), l[0].datum.as_str(), l[0].zeit.as_str()), (1, "2026-10-16", "13:40:20"));
    }

    #[test]
    fn xbin_aufbau() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("a.xbin");
        let gut = xbin(5000, 300);
        std::fs::write(&p, &gut).unwrap();
        assert_eq!(xbin_pruefen(&p), Ok(gut.len() as u64));
        // Abgeschnitten mitten in den Nutzdaten, im Index, in der Füllung und auf einer 4-KiB-Grenze davor.
        for n in [100, 5000, gut.len() - 300, gut.len() - 1, gut.len() - 4096] {
            std::fs::write(&p, &gut[..n]).unwrap();
            assert!(xbin_pruefen(&p).is_err(), "abgeschnitten bei {n}");
        }
        // Füllung beschädigt
        let mut x = gut.clone();
        let l = x.len();
        x[l - 1] = 0;
        std::fs::write(&p, &x).unwrap();
        assert!(xbin_pruefen(&p).unwrap_err().contains("Füllung"));
        // Index-Offset über 4 GiB (u64), Datei kleiner: abgeschnitten, kein Überlauf
        let mut x = gut.clone();
        x[0x18..0x20].copy_from_slice(&(5u64 << 32).to_le_bytes());
        std::fs::write(&p, &x).unwrap();
        assert!(xbin_pruefen(&p).unwrap_err().contains("abgeschnitten"));
        // Falscher Kopf
        let mut x = gut;
        x[0] = b'Y';
        std::fs::write(&p, &x).unwrap();
        assert!(xbin_pruefen(&p).is_err());
    }

    #[test]
    fn rot_wenn_pflichtteile_fehlen() {
        let t = tempfile::tempdir().unwrap();
        let g = scan_bauen(t.path(), NAME, 3700, 385);
        std::fs::remove_file(g.ordner.join("project_data/poses.csv")).unwrap();
        assert_eq!(pruefen(&g.ordner).ampel, Ampel::Rot);

        let g = scan_bauen(t.path(), "B_2026-10-16-134020", 3700, 385);
        std::fs::write(g.ordner.join("project_data/log/project.json"), b"{kaputt").unwrap();
        assert_eq!(pruefen(&g.ordner).ampel, Ampel::Rot);

        let g = scan_bauen(t.path(), "C_2026-10-16-134020", 3700, 385);
        let x = g.ordner.join("2026-10-16-134020.xbin");
        let d = std::fs::read(&x).unwrap();
        std::fs::write(&x, &d[..d.len() / 2]).unwrap();
        let p = pruefen(&g.ordner);
        assert_eq!(p.ampel, Ampel::Rot);
        assert!(p.text(Ampel::Rot).contains("abgeschnitten"), "{:?}", p.befunde);

        let g = scan_bauen(t.path(), "D_2026-10-16-134020", 3700, 385);
        std::fs::remove_file(g.ordner.join("2026-10-16-134020.xbin")).unwrap();
        assert_eq!(pruefen(&g.ordner).ampel, Ampel::Rot);

        let g = scan_bauen(t.path(), "E_2026-10-16-134020", 3700, 385);
        std::fs::write(g.ordner.join("project_data/poses.csv"), b"").unwrap();
        assert_eq!(pruefen(&g.ordner).ampel, Ampel::Rot);

        let g = scan_bauen(t.path(), "F_2026-10-16-134020", 3700, 385);
        let p = g.ordner.join("project_data/poses.csv");
        let mut d = std::fs::read_to_string(&p).unwrap();
        d.insert_str(100, "x,");
        std::fs::write(&p, d).unwrap();
        assert_eq!(pruefen(&g.ordner).ampel, Ampel::Rot, "kaputte Zeile mitten drin");
    }

    #[test]
    fn gelb_bei_kurzer_trajektorie_luecke_absturz_und_vorschau() {
        let t = tempfile::tempdir().unwrap();
        // 200 s von 385 s
        let g = scan_bauen(t.path(), NAME, 2000, 385);
        let p = pruefen(&g.ordner);
        assert_eq!(p.ampel, Ampel::Gelb);
        assert!(p.text(Ampel::Gelb).contains("Trajektorie deckt nur"), "{:?}", p.befunde);

        // Lücke von 2 s
        let g = scan_bauen(t.path(), "L_2026-10-16-134020", 3700, 385);
        let pfad = g.ordner.join("project_data/poses.csv");
        let zeilen: Vec<String> = std::fs::read_to_string(&pfad)
            .unwrap()
            .lines()
            .enumerate()
            .filter(|(i, _)| !(1000..1020).contains(i))
            .map(|(_, z)| z.to_owned())
            .collect();
        std::fs::write(&pfad, zeilen.join("\n")).unwrap();
        assert!(pruefen(&g.ordner).text(Ampel::Gelb).contains("Lücke von 2.1 s"));

        // Coredump im Scan gelb, alter Coredump (Februar) nicht
        let g = scan_bauen(t.path(), "K_2026-10-16-134020", 3700, 385);
        zip_bauen(
            &g.ordner.join("project_data/log/lixel.zip"),
            &[("alt.dmp", zeit("2026-02-05 10:00:00")), ("x.dmp", zeit("2026-10-16 13:44:02"))],
        );
        let p = pruefen(&g.ordner);
        assert_eq!(p.ampel, Ampel::Gelb);
        assert!(p.text(Ampel::Gelb).contains("1 Coredump, 13:44:02"), "{:?}", p.befunde);
        zip_bauen(&g.ordner.join("project_data/log/lixel.zip"), &[("alt.dmp", zeit("2026-02-05 10:00:00"))]);
        assert_eq!(pruefen(&g.ordner).ampel, Ampel::Gruen);

        // Vorschau ohne Punkte
        std::fs::write(g.ordner.join("project_data/model/metadata.json"), br#"{"points":0}"#).unwrap();
        assert!(pruefen(&g.ordner).text(Ampel::Gelb).contains("ohne Punkte"));

        // Letzte Zeile halb: gelb, nicht rot
        let g = scan_bauen(t.path(), "H_2026-10-16-134020", 3700, 385);
        let pfad = g.ordner.join("project_data/poses.csv");
        let mut d = std::fs::read_to_string(&pfad).unwrap();
        d.push_str("1792151193.5,1.0,2");
        std::fs::write(&pfad, d).unwrap();
        let p = pruefen(&g.ordner);
        assert_eq!(p.ampel, Ampel::Gelb, "{:?}", p.befunde);
    }

    #[test]
    fn merkdatei_und_ergebnis() {
        let t = tempfile::tempdir().unwrap();
        let s = t.path().join("HAPPY_END/2026-10-16_PREDIGERHOF/11_SCAN").join(NAME);
        std::fs::create_dir_all(&s).unwrap();
        assert_eq!(auftrag_pfad(&s), s.with_file_name(format!("{NAME}.scan-auftrag.json")));
        let (basis, rel) = relativ_zur_ablage(&s).unwrap();
        assert_eq!(basis, t.path());
        assert_eq!(rel, format!("HAPPY_END/2026-10-16_PREDIGERHOF/11_SCAN/{NAME}"));
        assert_eq!(auf_ablage(t.path()), vec![s.clone()]);
        let a = Auftrag {
            format: FORMAT,
            scan: NAME.into(),
            auftrag_id: "sa-1".into(),
            stufe: Stufe::Import,
            erstellt: "2026-12-04T10:00:00Z".into(),
            projekt: "HAPPY_END".into(),
            drehordner: "2026-10-16_PREDIGERHOF".into(),
            pfad: rel,
            mhl: "ascmhl".into(),
            groesse: 1,
            dateien: vec![],
            ampel: Ampel::Gruen,
            befunde: vec![],
            modell: None,
            software: None,
            rechner: "mac".into(),
            version: "0".into(),
            frueher: vec![],
        };
        auftrag_schreiben(&s, &a).unwrap();
        assert_eq!(auftrag_lesen(&s), Some(a.clone()));
        assert!(!auftrag_pfad(&s).with_extension("json.tmp").exists());
        // Ergebnis einer neueren Ada mit unbekannten Feldern und Werten bleibt lesbar.
        std::fs::write(
            ergebnis_pfad(&s),
            br#"{"format":1,"scan":"x","auftragId":"sa-1","zustand":"neuerZustand","ampel":"gruen","neu":1}"#,
        )
        .unwrap();
        let e = ergebnis_lesen(&s).unwrap().unwrap();
        assert_eq!(e.zustand, AdaZustand::Unbekannt);
        assert!(ergebnis_passt(&a, &e));
        let neu = Auftrag { auftrag_id: "sa-2".into(), ..a };
        assert!(!ergebnis_passt(&neu, &e));
    }
}
