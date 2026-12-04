//! Tauri-Hülle um den Kern: Befehle für die Oberfläche, Fortschritt als Ereignisse.

mod arri_abspielen;
mod artcmd_laden;
mod aus_clip;
mod export;
mod karte_db;
mod mittelbild;
mod plate;
mod plates;
mod projekt;
mod protokoll;
mod qr;
mod scan;
#[cfg(test)]
mod simulation;
mod stage;
mod take_aus_clip;
mod technik;
mod vorgang;
mod vorschaubilder;
mod wetter;
mod zuordnung;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ingest_kern::ale::{self, ClipZeile};
use ingest_kern::artcmd::{self, Bewegung};
use ingest_kern::freigabe::{self, Freigabe};
use ingest_kern::geraet::{self, Kennung};
use ingest_kern::kopie::{self, Auftrag, Kopie, Meldung};
use ingest_kern::mhl;
use ingest_kern::pruefen::{self, Urteil};
use ingest_kern::soll::{self, Abgleich, SollClip};
use ingest_kern::struktur::{self, Dreh};
use ingest_kern::vorpruefen::{self, Befund, Stufe};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

/// Ein Kopiervorgang zur Zeit. Solange er läuft, lässt sich das Fenster nicht schliessen.
#[derive(Default)]
struct Laufend {
    aktiv: Arc<AtomicBool>,
    abbruch: Arc<AtomicBool>,
}

/// Belegt [`Laufend::aktiv`] für einen Vorgang ohne Fortschritt (Löschen, Bereinigen) und gibt es am Ende frei, auch bei
/// einem Fehler. Solange ist kein Kopieren, Prüfen oder zweites Löschen möglich und das Fenster bleibt offen.
struct Belegt(Arc<AtomicBool>);

impl Drop for Belegt {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn belegen(laufend: &Laufend, nicht: &str) -> Result<Belegt, String> {
    if laufend.aktiv.swap(true, Ordering::SeqCst) {
        return Err(format!(
            "Es läuft schon ein anderer Vorgang (Kopieren, Prüfen oder Löschen); {nicht}. Danach nochmals versuchen."
        ));
    }
    Ok(Belegt(Arc::clone(&laufend.aktiv)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KartenAuftrag {
    quelle: PathBuf,
    ziele: Vec<PathBuf>,
    mit_md5: bool,
    mindest_kopien: usize,
    /// Karte nach dem Kopieren ein zweites Mal lesen (erkennt einen unzuverlässigen Kartenleser).
    #[serde(default)]
    zweimal_lesen: bool,
    /// Adresse des Stage-Servers (lokale Einstellung): nach dem Einlesen wird die Karte dorthin gemeldet.
    #[serde(default)]
    stage_adresse: Option<String>,
    /// Soll-Liste (vor dem Start von der Stage geladen); leer, wenn keine Quelle eingestellt ist.
    #[serde(default)]
    soll: Vec<SollClip>,
    /// Drehstruktur anlegen (`<Produktion>/<Datum>_<Dreh>/01_KAMERA/…`); die Ziele sind dann schon Kartenziele darin.
    #[serde(default)]
    dreh: Option<Dreh>,
    /// Plate Assistant: Zugang und gewählter Drehort. Dann entstehen `02_PLATES/` mit plate.json und Fotos.
    #[serde(default)]
    plate_zugang: Option<plate::Zugang>,
    #[serde(default)]
    plate_dreh: Option<String>,
    /// Projekt aus dem Plate Assistant (fest gewählt): dann gehen Karte und Clips in die gemeinsame Datenbank.
    #[serde(default)]
    plate_projekt: Option<PlateProjekt>,
    /// Pfad zu ARRI ART CMD (lokale Einstellung). Leer = keine Bewegungsdaten.
    #[serde(default)]
    art_cmd: Option<PathBuf>,
    /// Standard-Kameraeinstellungen des Projekts: Abweichungen der Clips nur als Warnung, nie als Sperre.
    #[serde(default)]
    kamera: Option<ingest_kern::clip::Kameraeinstellung>,
    /// Produktionsfirma, Regie, DoP des Projekts (Projekt-Einstellungen): für Bericht und Zusammenfassung.
    #[serde(default)]
    projekt_angaben: Option<ProjektAngaben>,
    /// Bestehende, abweichende Zielordner, die der Benutzer zur Seite legen lässt (umbenennen, nie löschen).
    #[serde(default)]
    zur_seite: Vec<PathBuf>,
    /// Unterbrochene Kopien dieser Karte, die der Benutzer fortsetzen lässt (Vorhandenes bleibt, Fehlendes kommt dazu).
    #[serde(default)]
    fortsetzen: Vec<PathBuf>,
    /// Der Benutzer hat bestätigt, mit weniger Zielen als verlangten Kopien einzulesen (steht im Bericht).
    #[serde(default)]
    weniger_kopien_bestaetigt: bool,
}

/// Teilt die Ziele: zu schreibende (neu, leer oder zur Seite zu legen) und frühere, vollständige Kopien dieser
/// Karte, die nur nachgeprüft werden (`zielstand`). Jedes Mal frisch bestimmt, nie aus der Oberfläche übernommen.
fn ziele_aufteilen(auftrag: &KartenAuftrag) -> (Vec<PathBuf>, Vec<PathBuf>) {
    auftrag.ziele.iter().cloned().partition(|z| {
        !matches!(
            ingest_kern::zielstand::bestimmen(&auftrag.quelle, z),
            ingest_kern::zielstand::Stand::Vorhanden { .. }
        )
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlateProjekt {
    id: String,
    kurzname: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjektAngaben {
    #[serde(default)]
    firma: Option<String>,
    #[serde(default)]
    regie: Option<String>,
    #[serde(default)]
    dop: Option<String>,
}

/// Gefüllte Projektangaben in fester Reihenfolge: Projekt, Kurzname, Drehort, Ort, Wetter (0035, mit Quelle „Apple
/// Weather“ und Link, wie Apple es verlangt), Produktionsfirma, Regie, DoP.
fn projekt_zeilen(auftrag: &KartenAuftrag, umfeld: Option<&serde_json::Value>) -> Vec<(String, String)> {
    let mut z = Vec::new();
    if let Some(d) = &auftrag.dreh {
        z.push(("Projekt".to_owned(), d.projekt.clone()));
        z.push(("Kurzname".to_owned(), d.kurzname.clone().unwrap_or_else(|| struktur::kurzname(&d.projekt))));
        z.push(("Drehort".to_owned(), format!("{} · {}", d.name, d.datum)));
    }
    if let Some(u) = umfeld {
        if let Some(o) = u["ortsname"]["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
            let q = wetter::quelle(&u["ortsname"]).map(|(n, url)| format!(" · Quelle: {n}, {url}")).unwrap_or_default();
            z.push(("Ort".to_owned(), format!("{o}{q}")));
        }
        let datum = auftrag.dreh.as_ref().map(|d| d.datum.as_str());
        if let Some(t) = wetter::tages_text(&u["wetter"], datum) {
            let q = wetter::quelle(&u["wetter"]).map(|(n, url)| format!(" · Quelle: {n}, {url}")).unwrap_or_default();
            z.push(("Wetter".to_owned(), format!("{t}{q}")));
        }
    }
    if let Some(a) = &auftrag.projekt_angaben {
        for (n, w) in [("Produktionsfirma", &a.firma), ("Regie", &a.regie), ("DoP", &a.dop)] {
            if let Some(w) = w.as_ref().map(|t| t.trim()).filter(|t| !t.is_empty()) {
                z.push((n.to_owned(), w.to_owned()));
            }
        }
    }
    z
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
enum Fortschritt {
    Kopieren {
        meldung: Meldung,
    },
    Pruefen {
        ziel: usize,
        pfad: String,
    },
    Nachlesen {
        pfad: String,
    },
    Nachpruefen {
        pfad: String,
    },
    /// Freigabe steht fest, sobald die Kopien geprüft sind (Marlon, 19.10.2026: „Freigabe zuerst“): Die Karte darf raus,
    /// die Auswertung (ART CMD, QR, Vorschaubilder, Bericht, Datenbank) läuft weiter und ändert sie nicht mehr.
    Freigabe {
        sicher: bool,
        kopien: usize,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct KartenErgebnis {
    kopie: Kopie,
    urteile: Vec<Urteil>,
    kennungen: Vec<Kennung>,
    /// Pfad der neuen `.mhl` je Ziel, `None` bei einem fehlerhaften Ziel.
    mhl: Vec<Option<PathBuf>>,
    /// Angaben der Clips (Timecode, fps, Bilder), gelesen aus einer geprüften Kopie.
    clips: Vec<ClipZeile>,
    /// ALE je Ziel: Pfad, `None` bei einem fehlerhaften Ziel oder ohne Clips mit Timecode.
    ale: Vec<Option<PathBuf>>,
    /// Bewegungs- und Objektivdaten pro Clip (ART CMD), falls eingestellt: Clip und Auswertung.
    bewegung: Vec<(String, Bewegung)>,
    /// Ablage von `02_PLATES/` (Plates, neue Fotos, Fehler), `None` ohne Plate-Assistant-Drehort.
    plates: Option<plates::Ablage>,
    /// Antwort der Stage auf `ingest.karte` (oder Fehlertext), `None` ohne Stage-Adresse.
    stage: Option<Result<serde_json::Value, String>>,
    /// Gemeinsame Datenbank (`karte`/`clip`): ID der Karte oder Fehlertext, `None` ohne Projekt aus dem Plate Assistant.
    datenbank: Option<Result<String, String>>,
    /// Abgleich mit der Soll-Liste (`None` ohne Soll-Liste).
    abgleich: Option<Abgleich>,
    /// PDF-Bericht je Ziel: Pfad oder Fehlertext.
    berichte: Vec<Result<PathBuf, String>>,
    freigabe: Freigabe,
    /// Zeilen, die die Datenbank nicht übernommen hat (Karte steht trotzdem drin).
    datenbank_abgelehnt: Vec<String>,
    /// Probleme nach dem Bericht (Datenbank, Zusammenfassung, 02_PLATES, Stage): stehen nicht im PDF, darum in
    /// `04_BERICHTE/<Karte>_Nachtrag_<Zeit>.txt`, im Verlauf und in der Anzeige (Systemkarte „Datenfluss“, 10.10.2026).
    nachtraege: Vec<String>,
    /// Fingerabdruck der Karte (Dateiliste mit Grössen, wie im Kartengedächtnis): Daran erkennt die App, ob beim
    /// Auswerfen noch dieselbe Karte steckt (Prüfung 19.10.2026: Der Name allein verwechselt zwei „Untitled“).
    fingerabdruck: String,
}

/// Fingerabdruck einer Karte aus ihrer Dateiliste (relativer Pfad und Grösse), unabhängig vom Namen.
fn fingerabdruck_von(dateien: &std::collections::BTreeMap<String, u64>) -> String {
    ingest_kern::gedaechtnis::abdruck("", dateien).fingerabdruck
}

/// Fingerabdruck der Karte, die gerade unter `pfad` steckt.
fn karte_fingerabdruck_lesen(pfad: &Path) -> Result<String, String> {
    kopie::ueberblick_dateien(pfad).map(|d| fingerabdruck_von(&d)).map_err(|e| e.to_string())
}

const FORTSCHRITT: &str = "ingest://fortschritt";

/// Schreibt Karte und Clips (Tabellen `karte`/`clip`); gibt die Karten-ID und abgelehnte Änderungen zurück.
#[allow(clippy::too_many_arguments)]
fn karte_in_datenbank(
    app: &AppHandle,
    auftrag: &KartenAuftrag,
    z: &plate::Zugang,
    projekt: &PlateProjekt,
    kopie: &Kopie,
    urteile: &[Urteil],
    kennungen: &[Kennung],
    clips: &[ClipZeile],
    bewegung: &[(String, Bewegung)],
    take_von: &std::collections::HashMap<String, (String, &str)>,
    berichte: &[Result<PathBuf, String>],
    freigabe: &Freigabe,
) -> Result<(String, Vec<String>), String> {
    let gut: Vec<usize> = (0..urteile.len()).filter(|&i| urteile[i].gut()).collect();
    let haupt = gut.iter().find(|&&i| kennungen[i].art == geraet::Art::Netz).or(gut.first());
    let ist_clip = |p: &str| clips.iter().any(|c| c.pfad == p);
    // Unglaubwürdiges Datum (Kamerauhr nicht gestellt) nicht in die Datenbank; die Warnung steht schon im Bericht.
    let erste_aufnahme = kopie
        .dateien
        .iter()
        .filter(|d| ist_clip(&d.pfad))
        .map(|d| d.geaendert)
        .min()
        .filter(|t| karte_db::aufnahme_plausibel(*t, kopie.beginn));
    let reel = clips.iter().find_map(|c| soll::arri_reel(&c.pfad).map(|(r, k)| format!("{r}{k}")));
    let kartenname = geraet::kartenname(&auftrag.quelle);
    let karte = karte_db::Karte {
        projekt_id: &projekt.id,
        projekt_kurzname: &projekt.kurzname,
        name: &kartenname,
        reel: reel.as_deref(),
        eingelesen_am: kopie.beginn,
        erste_aufnahme,
        kopien: freigabe.unabhaengige_kopien,
        freigegeben: freigabe.sicher,
        speicherort: haupt.map(|&i| karte_db::ort(&urteile[i].ordner, Some(&kennungen[i])).0),
        ordner_datum: haupt.and_then(|&i| karte_db::ort(&urteile[i].ordner, None).1),
        ablage: haupt.and_then(|&i| karte_db::ort(&urteile[i].ordner, Some(&kennungen[i])).2),
        bericht_ok: !berichte.is_empty() && berichte.iter().all(Result::is_ok),
    };
    // Drehort je Clip: der Drehort seines Takes (eine Karte kann mehrere Drehorte haben); ohne Take keiner (zu klären).
    let take_dreh = app
        .state::<Arc<plate::Plate>>()
        .drehs_mit_plan(z, &projekt.id, None)
        .map(|v| zuordnung::take_zu_dreh(&v))
        .unwrap_or_default();
    // Studio-Takes (Quelle `studio`) gehen nach `clip.studio_take_id`, nie nach `take_id` (Systemkarte, 0022).
    let studio: std::collections::HashSet<&str> =
        auftrag.soll.iter().filter(|s| s.quelle == "studio").map(|s| s.take_id.as_str()).collect();
    // Drehort eines Studio-Takes: der Drehort seiner Einstellung.
    let studio_dreh: std::collections::HashMap<String, String> = if studio.is_empty() {
        Default::default()
    } else {
        app.state::<Arc<plate::Plate>>()
            .studio(z, &projekt.id)
            .map(|v| {
                v.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| Some((e["dreh_id"].as_str()?.to_owned(), e["studio_take"].as_array()?.clone())))
                    .flat_map(|(d, ts)| {
                        ts.into_iter().filter_map(move |t| Some((t["id"].as_str()?.to_owned(), d.clone())))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let namen: Vec<String> = clips.iter().map(|c| soll::ohne_endung(&c.pfad).to_owned()).collect();
    // Schon bekannte Karte (zweites Einlesen): Hand-Zuordnungen bleiben, ihre Felder werden nicht mitgeschickt.
    let von_hand: std::collections::HashSet<String> = app
        .state::<Arc<plate::Plate>>()
        .clips_von_hand(z, &karte_db::karte_id(&karte))
        .unwrap_or_default()
        .into_iter()
        .collect();
    let eintraege: Vec<karte_db::Clip> = clips
        .iter()
        .zip(&namen)
        .map(|(c, name)| {
            let (take, art) = take_von.get(name).map(|(t, a)| (Some(t.as_str()), *a)).unwrap_or((None, ""));
            let hand = karte_db::clipname(name).is_some_and(|n| von_hand.contains(&n));
            let (take, art) = if hand { (None, "") } else { (take, art) };
            let take = take.filter(|t| !t.is_empty());
            let (take, studio_take) = match take {
                Some(t) if studio.contains(t) => (None, Some(t)),
                t => (t, None),
            };
            let a = c.angaben.as_ref();
            karte_db::Clip {
                name,
                start_tc: a.and_then(|a| a.start_tc.as_deref()),
                end_tc: a.and_then(|a| a.end_tc.as_deref()),
                fps: a.and_then(|a| a.fps),
                dreh_id: match studio_take {
                    Some(t) => studio_dreh.get(t).map(String::as_str),
                    None => take.and_then(|t| take_dreh.get(t).map(String::as_str).or(auftrag.plate_dreh.as_deref())),
                },
                take_id: take,
                studio_take_id: studio_take,
                zuordnung: art,
                aus_clip: bewegung
                    .iter()
                    .find(|(p, _)| p == &c.pfad)
                    .and_then(|(_, b)| b.aus_clip())
                    .and_then(|x| serde_json::to_value(x).ok()),
            }
        })
        .collect();
    let (id, aenderungen, ungueltig) =
        karte_db::aenderungen(&karte, &eintraege, chrono::Utc::now(), plate::ulid_aehnlich);
    let mut abgelehnt = app.state::<Arc<plate::Plate>>().karte_schreiben(z, aenderungen)?;
    abgelehnt.extend(ungueltig.into_iter().map(|n| format!("Clip {n}: Name nicht verwendbar")));
    // Tilt und Roll an die Takes dieser Clips, nach der Regel in `aus_clip` (ab 0.1.62 schreibt sie der Ingest).
    let mut takes: Vec<String> = eintraege.iter().filter_map(|c| c.take_id.map(str::to_owned)).collect();
    takes.sort();
    takes.dedup();
    if let Err(e) = app.state::<Arc<plate::Plate>>().aus_clip_abgleichen(z, &takes) {
        abgelehnt.push(e);
    }
    // Alle Werte aus den Dateien in die Datenbank (`clip.technik`, 0031; Marlon, 17.10.2026: „Also alles kommt in die
    // Datenbank“): aus der Hauptkopie, nur was sich geändert hat.
    if let Some(&i) = haupt {
        if let Err(e) = technik_in_datenbank(&app.state::<Arc<plate::Plate>>(), z, &id, &urteile[i].ordner, clips) {
            abgelehnt.push(e);
        }
    }
    Ok((id, abgelehnt))
}

/// `clip.technik` der Clips einer Kopie (Kartenordner) in die Datenbank, nur was sich geändert hat (Plate Assistant: jedes
/// Schreiben ändert `geaendert_am` am Clip). Ohne Spalte (vor 0031) nichts. Gibt die Zahl der geschriebenen zurück.
fn technik_in_datenbank(
    p: &plate::Plate,
    z: &plate::Zugang,
    karte_id: &str,
    kartenordner: &Path,
    clips: &[ClipZeile],
) -> Result<usize, String> {
    if !p.technik_spalte_da(z) {
        return Ok(0);
    }
    let soll: Vec<(String, serde_json::Value)> = clips
        .iter()
        .filter_map(|c| {
            let name = karte_db::clipname(soll::ohne_endung(&c.pfad))?;
            let csv = struktur::metadatenordner(kartenordner).join(format!("{}.csv", soll::ohne_endung(&c.pfad)));
            let w = technik::lesen(&technik::Anfrage { datei: kartenordner.join(&c.pfad), csv: Some(csv) });
            Some((karte_db::clip_id(karte_id, &name), technik::fuer_datenbank(&w)?))
        })
        .collect();
    let ist = p.technik_der_clips(z, &soll.iter().map(|(i, _)| i.clone()).collect::<Vec<_>>())?;
    // Nur Clips, die es in der Datenbank gibt, und nur, was anders ist.
    let neu: Vec<(String, serde_json::Value)> =
        soll.into_iter().filter(|(i, w)| ist.get(i).is_some_and(|x| x != w)).collect();
    if neu.is_empty() {
        return Ok(0);
    }
    p.technik_schreiben(z, &neu)
}

/// Gewählte Spalten der Projektseite am Konto (auf allen Ingest-Rechnern gleich; Marlon, 17.10.2026). `None`, wenn das
/// Konto noch keine hat.
#[tauri::command]
async fn spalten_lesen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
) -> Result<Option<Vec<String>>, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let v = p.oberflaeche_lesen(&zugang)?;
        Ok(serde_json::from_value::<Vec<String>>(v["spalten"].clone()).ok().filter(|s| !s.is_empty()))
    })
    .await
}

/// Gewählte Spalten am Konto speichern.
#[tauri::command]
async fn spalten_speichern(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    spalten: Vec<String>,
) -> Result<(), String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.oberflaeche_schreiben(&zugang, "spalten", serde_json::json!(spalten))).await
}

/// Projektseite: Kamerawerte an den Takes nachführen, die der Ingest aus einem Clip angelegt hat (Marlon, 17.10.2026;
/// Regeln vom Plate Assistant, siehe `take_aus_clip::kamera_abweichungen`). Nach `technik_nachtragen`, denn die Werte
/// kommen aus `clip.technik`. Gibt die Zahl der geschriebenen Werte zurück.
#[tauri::command]
async fn kamera_nachfuehren(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    projekt: PlateProjekt,
) -> Result<usize, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.kamera_nachfuehren(&zugang, &projekt.id)).await
}

/// Projektseite: `clip.technik` für ältere Karten nachtragen, deren Kopie hier erreichbar ist (Marlon, 17.10.2026: „Also
/// alles kommt in die Datenbank“). Nur Clips ohne Wert oder mit älterer Lesart (`technik::LESART`), höchstens 100 je
/// Aufruf (liest die Köpfe der Clipdateien). Gibt die Zahl der geschriebenen zurück.
#[tauri::command]
async fn technik_nachtragen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    projekt: PlateProjekt,
    basis: Vec<PathBuf>,
) -> Result<usize, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        if !p.technik_spalte_da(&zugang) {
            return Ok(0);
        }
        let ohne: std::collections::HashSet<String> = p
            .technik_lesen(&zugang, &projekt.id)?
            .into_iter()
            .filter(|(_, _, w)| technik::veraltet(w))
            .map(|(id, _, _)| id)
            .collect();
        let mut soll: Vec<(String, serde_json::Value)> = Vec::new();
        'karten: for w in protokoll::wurzeln(&basis) {
            for k in ingest_kern::uebersicht::suchen(&w, &projekt.kurzname).0 {
                let Some(kid) = k.inhalt.karte_id.clone() else { continue };
                let Some(dreh) = k.datei.parent().and_then(Path::parent) else { continue };
                let kartenordner = dreh.join(struktur::KAMERA).join(struktur::ordnername(&k.inhalt.karte));
                for c in &k.inhalt.clips {
                    let Some(name) = karte_db::clipname(&c.name) else { continue };
                    let id = karte_db::clip_id(&kid, &name);
                    if !ohne.contains(&id) || soll.iter().any(|(i, _)| *i == id) || c.pfad.is_empty() {
                        continue;
                    }
                    let datei = kartenordner.join(&c.pfad);
                    if !datei.is_file() {
                        continue;
                    }
                    let csv =
                        struktur::metadatenordner(&kartenordner).join(format!("{}.csv", soll::ohne_endung(&c.pfad)));
                    if let Some(v) =
                        technik::fuer_datenbank(&technik::lesen(&technik::Anfrage { datei, csv: Some(csv) }))
                    {
                        soll.push((id, v));
                    }
                    if soll.len() >= 100 {
                        break 'karten;
                    }
                }
            }
        }
        if soll.is_empty() {
            return Ok(0);
        }
        p.technik_schreiben(&zugang, &soll)
    })
    .await
}

/// Ergebnis des Nachtragens je Karte.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Nachgetragen {
    karte: String,
    ergebnis: Result<String, String>,
}

/// Trägt Karten, die nicht in der gemeinsamen Datenbank stehen (z. B. ohne Netz eingelesen), aus ihrer Zusammenfassung
/// `_ingest.json` nach: Karte und Clips mit Take-Zuordnung, Tilt/Roll aus ART CMD, falls die CSV daliegt. Danach steht
/// die ID der Karte in jeder Kopie der Zusammenfassung. Das Aufnahmedatum der ersten Aufnahme fehlt (nicht gespeichert).
fn karten_nachtragen_jetzt(
    p: &plate::Plate,
    z: &plate::Zugang,
    projekt: &PlateProjekt,
    dateien: &[PathBuf],
) -> Vec<Nachgetragen> {
    use ingest_kern::uebersicht::KartenZusammenfassung;
    let lesen = |d: &PathBuf| -> Option<KartenZusammenfassung> { serde_json::from_slice(&std::fs::read(d).ok()?).ok() };
    // Je Karte alle Kopien.
    let mut je_karte: std::collections::BTreeMap<String, Vec<(PathBuf, KartenZusammenfassung)>> = Default::default();
    for d in dateien {
        if let Some(z) = lesen(d).filter(|z| z.karte_id.is_none()) {
            je_karte.entry(z.karte.clone()).or_default().push((d.clone(), z));
        }
    }
    let take_dreh = p.drehs_mit_plan(z, &projekt.id, None).map(|v| zuordnung::take_zu_dreh(&v)).unwrap_or_default();
    let mut aus = Vec::new();
    for (name, kopien) in je_karte {
        let (datei, inhalt) = &kopien[0];
        let dreh = datei.parent().and_then(Path::parent);
        let kartenordner =
            dreh.map(|d| d.join(struktur::KAMERA).join(struktur::ordnername(&inhalt.karte))).filter(|o| o.is_dir());
        let bericht_ok = datei.parent().and_then(|b| std::fs::read_dir(b).ok()).is_some_and(|mut e| {
            e.any(|x| {
                x.is_ok_and(|x| {
                    x.file_name()
                        .to_string_lossy()
                        .starts_with(&format!("{}_Bericht_", struktur::ordnername(&inhalt.karte)))
                })
            })
        });
        let eingelesen_am = chrono::DateTime::parse_from_rfc3339(&inhalt.beginn)
            .map(|t| t.with_timezone(&chrono::Utc))
            .unwrap_or_else(|_| chrono::Utc::now());
        let reel = inhalt.clips.iter().find_map(|c| soll::arri_reel(&c.pfad).map(|(r, k)| format!("{r}{k}")));
        let ort = kartenordner.as_ref().map(|o| karte_db::ort(o, geraet::kennung_schnell(o).ok().as_ref()));
        let karte = karte_db::Karte {
            projekt_id: &projekt.id,
            projekt_kurzname: &projekt.kurzname,
            name: &inhalt.karte,
            reel: reel.as_deref(),
            eingelesen_am,
            erste_aufnahme: None,
            kopien: inhalt.unabhaengige_kopien,
            freigegeben: inhalt.freigegeben,
            speicherort: ort.as_ref().map(|o| o.0.clone()),
            ordner_datum: ort.as_ref().and_then(|o| o.1.clone()),
            ablage: ort.as_ref().and_then(|o| o.2.clone()),
            bericht_ok,
        };
        // Tilt/Roll aus der CSV von ART CMD, falls sie beim Einlesen geschrieben wurde.
        let aus_clip: Vec<Option<serde_json::Value>> = inhalt
            .clips
            .iter()
            .map(|c| {
                let csv = dreh?.join(struktur::METADATEN).join(format!("{}.csv", soll::ohne_endung(&c.pfad)));
                let b = artcmd::auswerten(&std::fs::read_to_string(csv).ok()?).ok()?;
                serde_json::to_value(b.aus_clip()?).ok()
            })
            .collect();
        let eintraege: Vec<karte_db::Clip> = inhalt
            .clips
            .iter()
            .zip(aus_clip)
            .map(|(c, aus_clip)| karte_db::Clip {
                name: &c.name,
                start_tc: c.start_tc.as_deref(),
                end_tc: c.end_tc.as_deref(),
                fps: None,
                dreh_id: c.dreh_id.as_deref().or_else(|| {
                    c.take_id.as_ref().filter(|_| !c.studio).and_then(|t| take_dreh.get(t)).map(String::as_str)
                }),
                take_id: c.take_id.as_deref().filter(|_| !c.studio),
                studio_take_id: c.take_id.as_deref().filter(|_| c.studio),
                zuordnung: &c.zuordnung,
                aus_clip,
            })
            .collect();
        let (id, aenderungen, ungueltig) =
            karte_db::aenderungen(&karte, &eintraege, chrono::Utc::now(), plate::ulid_aehnlich);
        let ergebnis = p.karte_schreiben(z, aenderungen).map(|mut abgelehnt| {
            abgelehnt.extend(ungueltig.into_iter().map(|n| format!("Clip {n}: Name nicht verwendbar")));
            // Die ID in jede Kopie der Zusammenfassung, damit nichts doppelt nachgetragen wird.
            for (d, z) in &kopien {
                let mut z = z.clone();
                z.karte_id = Some(id.clone());
                if let Some(o) = d.parent() {
                    let _ = ingest_kern::uebersicht::schreiben(o, &z);
                }
            }
            if abgelehnt.is_empty() {
                id.clone()
            } else {
                format!("{id} (nicht übernommen: {})", abgelehnt.join("; "))
            }
        });
        aus.push(Nachgetragen { karte: name, ergebnis });
    }
    aus
}

/// Projektseite: Tilt und Roll an den Takes nachtragen, wo sie nicht der Regel in `aus_clip` entsprechen (Marlon,
/// 17.10.2026: „Das normale Spalte Tilt und Roll kommt aus den File, das soll der Ingest machen. Und es an alle anderen
/// weitergeben“). Gibt die Zahl der übernommenen zurück.
#[tauri::command]
async fn aus_clip_nachtragen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    eintraege: Vec<projekt::AusClipNachtrag>,
) -> Result<usize, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let liste: Vec<(String, serde_json::Value)> = eintraege.into_iter().map(|e| (e.take_id, e.wert)).collect();
        p.aus_clip_schreiben(&zugang, &liste)
    })
    .await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ZuordnungNachgetragen {
    clip: String,
    ergebnis: Result<(), String>,
}

/// Projektseite: eindeutige Zuordnungen nachtragen, die die App erst nach dem Einlesen erkannt hat (Marlon, 17.10.2026:
/// „automatisch nachtragen“; siehe `projekt::Nachtrag`). Erst die Datenbank, dann die Zusammenfassungen, beides mit der
/// Art `clipname` und nur, wo der Clip noch offen ist. Schlägt die Datenbank fehl, bleibt alles, und das nächste Laden
/// versucht es wieder.
#[tauri::command]
async fn zuordnungen_nachtragen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    eintraege: Vec<projekt::Nachtrag>,
) -> Result<Vec<ZuordnungNachgetragen>, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let mut aus = Vec::new();
        for e in eintraege {
            let ergebnis = (|| {
                let a = karte_db::zuordnung_aenderungen_als(
                    &e.karte_id,
                    &e.clip,
                    Some(&e.take_id),
                    Some(&e.dreh_id),
                    "clipname",
                    chrono::Utc::now(),
                    plate::ulid_aehnlich,
                )
                .ok_or_else(|| format!("Clipname {} nicht verwendbar", e.clip))?;
                let abgelehnt = p.karte_schreiben(&zugang, a)?;
                if !abgelehnt.is_empty() {
                    return Err(format!("Datenbank: {}", abgelehnt.join("; ")));
                }
                for d in &e.dateien {
                    ingest_kern::uebersicht::eindeutig_nachtragen(d, &e.clip, &e.take_id, &e.dreh_id, "clipname")
                        .map_err(|x| format!("{}: {x}", d.display()))?;
                }
                Ok(())
            })();
            aus.push(ZuordnungNachgetragen { clip: e.clip, ergebnis });
        }
        Ok(aus)
    })
    .await
}

#[tauri::command]
async fn karten_nachtragen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    projekt: PlateProjekt,
    dateien: Vec<PathBuf>,
) -> Result<Vec<Nachgetragen>, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || Ok(karten_nachtragen_jetzt(&p, &zugang, &projekt, &dateien))).await
}

/// Daten für `ingest.karte` (Form abgestimmt mit der Stage, Systemkarte b71386f).
#[allow(clippy::too_many_arguments)]
fn stage_daten(
    version: &str,
    auftrag: &KartenAuftrag,
    kopie: &Kopie,
    urteile: &[Urteil],
    kennungen: &[Kennung],
    clips: &[ClipZeile],
    ale: &[Option<PathBuf>],
    berichte: &[Result<PathBuf, String>],
    freigabe: &Freigabe,
) -> serde_json::Value {
    use serde_json::json;
    let art = |k: &Kennung| match (k.art, k.sicher) {
        (geraet::Art::Netz, _) => "nas",
        (geraet::Art::Platte, true) => "platte",
        _ => "unbestimmt",
    };
    let gut: Vec<usize> = (0..urteile.len()).filter(|&i| urteile[i].gut()).collect();
    // Pfad der Clips: auf dem NAS, sonst auf der ersten guten Kopie (die Stage verlangt einen Pfad).
    let nas = gut.iter().find(|&&i| kennungen[i].art == geraet::Art::Netz).or(gut.first()).map(|&i| &urteile[i].ordner);
    let pruefsumme: std::collections::HashMap<&str, String> =
        kopie.dateien.iter().map(|d| (d.pfad.as_str(), d.pruefsumme.xxh128_hex())).collect();
    let karte = geraet::kartenname(&auftrag.quelle);
    let mut daten = json!({
        "karte": karte.chars().take(40).collect::<String>(),
        // Schema der Stage: Kurzname höchstens 32 Zeichen (Stage 804d098, 0034).
        "projekt": auftrag.dreh.as_ref().map(|d| {
            d.kurzname.clone().unwrap_or_else(|| struktur::kurzname(&d.projekt)).chars().take(32).collect::<String>()
        }),
        "freigegeben": freigabe.sicher,
        "version": version,
        "beginn": kopie.beginn.to_rfc3339(),
        "kopien": gut.iter().enumerate().map(|(n, &i)| json!({
            "art": art(&kennungen[i]),
            // Anzeigename für die Konsole, z. B. „NAS“, „Samsung PSSD T7“, „Ziel 2“.
            "ziel": match kennungen[i].art {
                geraet::Art::Netz => "NAS".to_string(),
                _ if !kennungen[i].beschreibung.is_empty() => kennungen[i].beschreibung.chars().take(40).collect(),
                _ => format!("Ziel {}", n + 1),
            },
            "geraet": kennungen[i].beschreibung,
            "seriennummer": kennungen[i].seriennummer,
            "pfad": urteile[i].ordner,
        })).collect::<Vec<_>>(),
        "clips": clips.iter().filter_map(|c| {
            let a = c.angaben.as_ref()?;
            let datei = c.pfad.rsplit('/').next().unwrap_or(&c.pfad);
            let name = soll::ohne_endung(datei);
            Some(json!({
                "name": name,
                "dateiname": datei,
                "reel": soll::arri_reel(name).map(|(r, k)| format!("{r}{k}")),
                "startTc": a.start_tc, "endTc": a.end_tc, "fps": a.fps, "bilder": a.bilder,
                "xxh128": pruefsumme.get(c.pfad.as_str()),
                "pfadAufNas": nas.map(|n| n.join(&c.pfad)),
                "tcQuelle": "datei",
            }))
        }).collect::<Vec<_>>(),
        "ale": ale.iter().flatten().next().and_then(|p| std::fs::read_to_string(p).ok()),
        "bericht": gut.iter().find_map(|&i| berichte[i].as_ref().ok()),
    });
    // Das Schema der Stage kennt optionale Felder (fehlen erlaubt), aber kein null: leere Felder weglassen.
    ohne_null(&mut daten);
    daten
}

fn ohne_null(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(m) => {
            m.retain(|k, x| !x.is_null() || k == "projekt"); // projekt ist ausdrücklich „Kurzname oder null“
            m.values_mut().for_each(ohne_null);
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(ohne_null),
        _ => {}
    }
}

/// Eine Zeile im Verlauf (`verlauf.jsonl` im App-Datenordner). Nur Zusammenfassung; die volle Wahrheit
/// liegt in MHL und Bericht auf den Zielen.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VerlaufEintrag {
    pub(crate) beginn: String,
    pub(crate) ende: String,
    pub(crate) karte: String,
    pub(crate) quelle: PathBuf,
    pub(crate) dateien: usize,
    pub(crate) bytes: u64,
    pub(crate) sicher: bool,
    pub(crate) grund: String,
    pub(crate) ziele: Vec<VerlaufZiel>,
    /// Kartengedächtnis (ab 0.1.18): Abdruck aller Dateien und die Clips, siehe `ingest_kern::gedaechtnis`.
    #[serde(default)]
    pub(crate) fingerabdruck: String,
    #[serde(default)]
    pub(crate) clips: Vec<String>,
    /// Probleme nach dem Bericht (siehe `KartenErgebnis::nachtraege`).
    #[serde(default)]
    pub(crate) nachtraege: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VerlaufZiel {
    pub(crate) ordner: PathBuf,
    pub(crate) gut: bool,
    pub(crate) bericht: Option<PathBuf>,
}

fn verlauf_pfad(app: &AppHandle) -> Result<PathBuf, String> {
    let ordner = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&ordner).map_err(|e| e.to_string())?;
    Ok(ordner.join("verlauf.jsonl"))
}

/// Führt beim Verlassen des Blocks aus (auch nach einem Fehler mit `?`).
struct Nachher<F: FnMut()>(F);

impl<F: FnMut()> Drop for Nachher<F> {
    fn drop(&mut self) {
        (self.0)()
    }
}

/// Ausgangskorb der Vorgänge im Datenordner der App (siehe `vorgang`).
fn ausgang(app: &AppHandle) -> Result<vorgang::Ausgang, String> {
    let ordner = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(vorgang::Ausgang::neu(ordner, &app.package_info().version.to_string()))
}

/// Vorgänge dieser Kopien und Zusammenfassungen in den Ausgangskorb, nach Einlesen, Kaskade, Nachprüfen, Löschen,
/// Bereinigen und Bestätigen. Geht hier etwas schief, holt der nächste volle Abgleich es nach; am Vorgang selbst
/// ändert es nichts.
fn vorgaenge_vormerken(app: &AppHandle, kartenordner: &[PathBuf], zusammenfassungen: &[PathBuf]) {
    let Ok(a) = ausgang(app) else { return };
    let mut v: Vec<vorgang::DbVorgang> = kartenordner.iter().flat_map(|o| protokoll::vorgaenge(o)).collect();
    for d in zusammenfassungen {
        if let Some(z) = ingest_kern::uebersicht::lesen_datei(d) {
            v.extend(vorgang::aus_zusammenfassung(&z, d));
        }
    }
    if let Err(e) = a.vormerken(&v, &std::collections::HashSet::new(), plate::ulid_aehnlich, chrono::Utc::now()) {
        eprintln!("Vorgänge nicht vorgemerkt: {e}");
    }
}

/// Abgleich mit der gemeinsamen Datenbank (Marlon, 17.10.2026: „alle Ingest-Apps synchron“): wartende Vorgänge
/// schicken. Mit `voll` vorher alle erreichbaren Kopien durchgehen und vormerken, was der Datenbank fehlt; so kommen
/// auch Karten hinein, die vor 0.1.60 oder auf einem anderen Rechner eingelesen wurden.
#[tauri::command]
async fn vorgaenge_abgleichen(
    app: AppHandle,
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    basis: Vec<PathBuf>,
    voll: bool,
) -> Result<vorgang::Stand, String> {
    let a = ausgang(&app)?;
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let mut neu = 0;
        if voll {
            let v: Vec<vorgang::DbVorgang> =
                protokoll::kartenordner(&basis).iter().flat_map(|o| protokoll::vorgaenge(o)).collect();
            // Was die Datenbank schon hat, nicht nochmals schicken (ohne Antwort: schicken, der Server sagt „schon da“).
            let schon = p.vorgang_ids(&zugang).unwrap_or_default();
            neu = a.vormerken(&v, &schon, plate::ulid_aehnlich, chrono::Utc::now()).map_err(|e| e.to_string())?;
        }
        let mut stand = a.senden(|liste| p.vorgaenge_senden(&zugang, liste));
        stand.neu = neu;
        Ok(stand)
    })
    .await
}

/// Wie viele Vorgänge warten oder abgelehnt wurden.
#[tauri::command]
fn ausgang_stand(app: AppHandle) -> Result<vorgang::Stand, String> {
    Ok(ausgang(&app)?.stand())
}

fn verlauf_anhaengen(app: &AppHandle, e: &KartenErgebnis) -> Result<(), String> {
    use std::io::Write;
    let karte = e.kopie.quelle.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dateien: std::collections::BTreeMap<String, u64> =
        e.kopie.dateien.iter().map(|d| (d.pfad.clone(), d.groesse)).collect();
    let abdruck = ingest_kern::gedaechtnis::abdruck(&karte, &dateien);
    let eintrag = VerlaufEintrag {
        fingerabdruck: abdruck.fingerabdruck,
        clips: abdruck.clips,
        nachtraege: e.nachtraege.clone(),
        beginn: e.kopie.beginn.to_rfc3339(),
        ende: e.kopie.ende.to_rfc3339(),
        karte: e.kopie.quelle.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        quelle: e.kopie.quelle.clone(),
        dateien: e.kopie.dateien.len(),
        bytes: e.kopie.dateien.iter().map(|d| d.groesse).sum(),
        sicher: e.freigabe.sicher,
        grund: e.freigabe.grund.clone(),
        ziele: e
            .urteile
            .iter()
            .zip(&e.berichte)
            .map(|(u, b)| VerlaufZiel { ordner: u.ordner.clone(), gut: u.gut(), bericht: b.as_ref().ok().cloned() })
            .collect(),
    };
    let zeile = serde_json::to_string(&eintrag).map_err(|e| e.to_string())?;
    let mut f =
        std::fs::OpenOptions::new().create(true).append(true).open(verlauf_pfad(app)?).map_err(|e| e.to_string())?;
    writeln!(f, "{zeile}").map_err(|e| e.to_string())
}

/// Kartengedächtnis: Wurde diese Karte schon eingelesen, oder wurde sie danach nicht formatiert (neue Clips zu den
/// schon gesicherten)? Nur ein Hinweis; liest nur das Verzeichnis der Karte. Zuerst der Verlauf dieses Rechners, dann
/// mit Netz die gemeinsame Datenbank (eingelesen auf einem anderen Rechner; Marlon, 17.10.2026: „alle Ingest-Apps
/// synchron“). Antwort wie `Wiedererkannt`, dazu `datenbank` und `ablage`.
#[tauri::command]
async fn karte_wiedererkennen(
    app: AppHandle,
    plate: State<'_, Arc<plate::Plate>>,
    quelle: PathBuf,
    zugang: Option<plate::Zugang>,
) -> Result<Option<serde_json::Value>, String> {
    let pfad = verlauf_pfad(&app)?;
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let jetzt = ingest_kern::gedaechtnis::erfassen(&quelle).map_err(|e| e.to_string())?;
        let text = std::fs::read_to_string(pfad).unwrap_or_default();
        let liste: Vec<VerlaufEintrag> = text.lines().filter_map(|z| serde_json::from_str(z).ok()).collect();
        let hier = ingest_kern::gedaechtnis::vergleichen(
            &jetzt,
            liste.iter().rev().map(|e| ingest_kern::gedaechtnis::Frueher {
                karte: &e.karte,
                fingerabdruck: &e.fingerabdruck,
                clips: &e.clips,
                beginn: &e.beginn,
                sicher: e.sicher,
            }),
        );
        let antwort = |w: &ingest_kern::gedaechtnis::Wiedererkannt, datenbank: bool, ablage: Option<String>| {
            let mut v = serde_json::to_value(w).unwrap_or_default();
            v["datenbank"] = serde_json::json!(datenbank);
            v["ablage"] = serde_json::json!(ablage);
            v
        };
        if let Some(w) = &hier {
            return Ok(Some(antwort(w, false, None)));
        }
        // In der Datenbank heisst die Karte nach ihrer Rolle (Reel); das Laufwerk kann anders heissen.
        let Some(z) = zugang else { return Ok(None) };
        let reel = jetzt.clips.iter().find_map(|c| soll::arri_reel(c).map(|(r, k)| format!("{r}{k}")));
        let namen: Vec<String> = [Some(jetzt.karte.clone()), reel].into_iter().flatten().collect();
        let Ok(v) = p.karten_namens(&z, &namen) else { return Ok(None) };
        let mut db = protokoll::db_karten(&v);
        db.sort_by(|a, b| b.eingelesen.cmp(&a.eingelesen));
        // Genau wie hier: Fingerabdruck und Clips der Vorgänge „eingelesen“ aller Rechner (ab 0.1.60).
        let oder: Vec<String> = namen.iter().map(|n| format!("karte.ilike.{}", plate::url_teil(n))).collect();
        let mut vorgaenge: Vec<vorgang::DbVorgang> = p
            .vorgaenge(&z, &format!("art=eq.eingelesen&or=({})", oder.join(",")), true)
            .unwrap_or_default()
            .into_iter()
            .filter(|v| namen.iter().any(|n| v.karte.eq_ignore_ascii_case(n)))
            .collect();
        vorgaenge.sort_by(|a, b| b.zeit.cmp(&a.zeit));
        let freigegeben = |k: &str| db.iter().find(|d| d.karte.eq_ignore_ascii_case(k)).is_some_and(|d| d.freigegeben);
        for v in &vorgaenge {
            let clips: Vec<String> =
                v.dateien.iter().map(|d| d.pfad.clone()).filter(|c| ingest_kern::ale::ist_clip(c)).collect();
            let frueher = ingest_kern::gedaechtnis::Frueher {
                karte: &jetzt.karte,
                fingerabdruck: v.fingerabdruck.as_deref().unwrap_or_default(),
                clips: &clips,
                beginn: &v.zeit,
                sicher: freigegeben(&v.karte),
            };
            if let Some(w) = ingest_kern::gedaechtnis::vergleichen(&jetzt, [frueher]) {
                return Ok(Some(antwort(&w, true, v.kopien.first().and_then(|k| k.ablage.clone()))));
            }
        }
        // Sonst nach den Clipnamen der Karte (`clip`), für Karten von vor 0.1.60.
        Ok(db.iter().find_map(|k| {
            ingest_kern::gedaechtnis::vergleichen_namen(&jetzt, &k.clips, &k.eingelesen, k.freigegeben)
                .map(|w| antwort(&w, true, k.ablage.clone()))
        }))
    })
    .await
}

/// Protokoll: alle eingelesenen Karten auf den eingetragenen Zielen, den Ablagen, im Verlauf dieses Rechners und mit
/// Netz in der gemeinsamen Datenbank (auch von anderen Rechnern), mit ihren Kopien (siehe `protokoll`).
#[tauri::command]
async fn protokoll_liste(
    app: AppHandle,
    plate: State<'_, Arc<plate::Plate>>,
    basis: Vec<PathBuf>,
    zugang: Option<plate::Zugang>,
) -> Result<Vec<protokoll::ProtokollKarte>, String> {
    let pfad = verlauf_pfad(&app)?;
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        // Die Datenbank nebenher fragen, während die Ziele durchsucht werden.
        let (tx, rx) = std::sync::mpsc::channel();
        match zugang {
            Some(z) => {
                std::thread::spawn(move || {
                    let karten = p.karten_alle(&z).map(|v| protokoll::db_karten(&v));
                    // Vorgänge aller Rechner ohne Dateilisten (die holt die Ansicht einer Karte).
                    let vorgaenge = p.vorgaenge(&z, "", false).unwrap_or_default();
                    let _ = tx.send(karten.map(|karten| protokoll::Datenbank { karten, vorgaenge }));
                });
            }
            // Ohne Zugang gleich schliessen, sonst wartete die Liste vergeblich.
            None => drop(tx),
        }
        let text = std::fs::read_to_string(pfad).unwrap_or_default();
        let verlauf: Vec<VerlaufEintrag> = text.lines().filter_map(|z| serde_json::from_str(z).ok()).collect();
        // Ohne Netz, ohne Rechte oder ohne Antwort nach 5 s: nur, was hier erreichbar ist.
        Ok(protokoll::liste(&basis, &verlauf, || {
            rx.recv_timeout(std::time::Duration::from_secs(5)).ok().and_then(Result::ok).unwrap_or_default()
        }))
    })
    .await
}

/// Protokoll einer Karte: je Datei und Kopie der Stand laut ASC-MHL-Historie und Ordner; mit Netz dazu die Vorgänge
/// aller Rechner aus der gemeinsamen Datenbank (`ablagen`: Merkdatei-ID je Kopie, wie in der Liste).
#[tauri::command]
async fn protokoll_karte(
    plate: State<'_, Arc<plate::Plate>>,
    ordner: Vec<PathBuf>,
    ablagen: Option<Vec<Option<String>>>,
    karte: Option<String>,
    zugang: Option<plate::Zugang>,
) -> Result<protokoll::ProtokollDetail, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let db = match (&zugang, &karte) {
            (Some(z), Some(k)) => {
                p.vorgaenge(z, &format!("karte=ilike.{}", plate::url_teil(k)), true).unwrap_or_default()
            }
            _ => vec![],
        };
        // `ilike` liest `_` als Platzhalter: nur diese Karte.
        let db: Vec<_> =
            db.into_iter().filter(|v| karte.as_ref().is_some_and(|k| v.karte.eq_ignore_ascii_case(k))).collect();
        Ok(protokoll::detail_mit(&ordner, &ablagen.unwrap_or_default(), &db))
    })
    .await
}

/// Protokoll: die ASC-MHL-Historie einer Kopie nach einem Löschen in Ordnung bringen (`ingest_kern::loeschen::
/// historie_bereinigen`). Nie während eines anderen Vorgangs.
#[tauri::command]
async fn historie_bereinigen(
    app: AppHandle,
    laufend: State<'_, Laufend>,
    ordner: PathBuf,
) -> Result<ingest_kern::loeschen::Bereinigt, String> {
    let belegt = belegen(&laufend, "die Historie bleibt, wie sie ist")?;
    let version = app.package_info().version.to_string();
    im_hintergrund(move || {
        let _belegt = belegt;
        // Derselbe Zeitpunkt für Generation und Protokoll: Daran erkennt das Protokoll, dass die Generation dazugehört.
        let jetzt = chrono::Utc::now();
        let angaben = mhl::Angaben { werkzeug: "Stage Ingest".into(), version, zeit: jetzt, nur_pruefen: false };
        let b = ingest_kern::loeschen::historie_bereinigen(&ordner, &angaben, jetzt.with_timezone(&chrono::Local))
            .map_err(|e| e.to_string())?;
        vorgaenge_vormerken(&app, &[ordner], &[]);
        Ok(b)
    })
    .await
}

/// Verlauf, neueste zuerst.
#[tauri::command]
fn verlauf(app: AppHandle) -> Result<Vec<VerlaufEintrag>, String> {
    let pfad = verlauf_pfad(&app)?;
    let text = std::fs::read_to_string(pfad).unwrap_or_default();
    let mut liste: Vec<VerlaufEintrag> = text.lines().filter_map(|z| serde_json::from_str(z).ok()).collect();
    liste.reverse();
    Ok(liste)
}

fn befunde(auftrag: &KartenAuftrag) -> Vec<Befund> {
    let (schreiben, vorhandene) = ziele_aufteilen(auftrag);
    let fortsetzen = auftrag
        .fortsetzen
        .iter()
        .filter(|z| schreiben.contains(z) && !auftrag.zur_seite.contains(z))
        .cloned()
        .collect();
    let k = Auftrag {
        quelle: auftrag.quelle.clone(),
        ziele: schreiben,
        mit_md5: auftrag.mit_md5,
        vorhandene,
        fortsetzen,
        teile_fortsetzen: false,
    };
    match kopie::groesse(&auftrag.quelle) {
        Ok(bytes) => vorpruefen::vorpruefen_mit(&k, bytes, &auftrag.zur_seite),
        Err(e) => vec![Befund { stufe: Stufe::Fehler, text: e.to_string() }],
    }
}

/// Vorab-Prüfung für die Oberfläche (läuft auf einem eigenen Faden, die Karte wird dabei durchgezählt).
#[tauri::command]
async fn vorab_pruefen(auftrag: KartenAuftrag) -> Result<Vec<Befund>, String> {
    tauri::async_runtime::spawn_blocking(move || befunde(&auftrag)).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn karte_einlesen(
    app: AppHandle,
    laufend: State<'_, Laufend>,
    auftrag: KartenAuftrag,
) -> Result<KartenErgebnis, String> {
    if laufend.aktiv.swap(true, Ordering::SeqCst) {
        return Err(
            "Es läuft schon ein anderer Vorgang (Kopieren, Prüfen oder Löschen). Danach nochmals versuchen.".into()
        );
    }
    laufend.abbruch.store(false, Ordering::SeqCst);
    let aktiv = Arc::clone(&laufend.aktiv);
    let abbruch = Arc::clone(&laufend.abbruch);
    let ergebnis = tauri::async_runtime::spawn_blocking(move || einlesen(&app, &auftrag, &abbruch))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
    aktiv.store(false, Ordering::SeqCst);
    ergebnis
}

fn einlesen(app: &AppHandle, auftrag: &KartenAuftrag, abbruch: &AtomicBool) -> Result<KartenErgebnis, String> {
    // Auch hier prüfen: die Oberfläche ist nicht die einzige Sperre.
    if let Some(f) = befunde(auftrag).into_iter().find(|b| b.stufe == Stufe::Fehler) {
        return Err(f.text);
    }
    // Ziele aufteilen: frühere, vollständige Kopien werden nur nachgeprüft, nie beschrieben und nie weggeräumt.
    let (schreiben, vorhandene) = ziele_aufteilen(auftrag);
    // Vom Benutzer bestätigt: abweichende oder unterbrochene Ordner zur Seite legen (umbenennen, nichts löschen),
    // dann neu kopieren.
    let mut zur_seite_gelegt = Vec::new();
    for z in schreiben.iter().filter(|z| auftrag.zur_seite.contains(z)) {
        if matches!(
            ingest_kern::zielstand::bestimmen(&auftrag.quelle, z),
            ingest_kern::zielstand::Stand::Abweichend { .. } | ingest_kern::zielstand::Stand::Unterbrochen { .. }
        ) {
            let neu = ingest_kern::zielstand::zur_seite_legen(z, chrono::Local::now())
                .map_err(|e| format!("{} nicht zur Seite gelegt: {e}", z.display()))?;
            zur_seite_gelegt.push(format!("{} → {}", z.display(), neu.display()));
        }
    }
    // Reihenfolge wie in der Kopie: erst die geschriebenen Ziele, dann die vorhandenen (Urteile und Kennungen
    // gehören Index für Index zusammen).
    let reihenfolge: Vec<PathBuf> = schreiben.iter().chain(&vorhandene).cloned().collect();
    // Kennungen vor dem Kopieren: die Platte muss eingehängt sein, sonst gar nicht erst anfangen.
    let kennungen = reihenfolge
        .iter()
        .map(|z| {
            let ort = struktur::vorhandener_vorfahr(z).unwrap_or(z);
            geraet::kennung(ort).map_err(|e| format!("{}: {e}", z.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if auftrag.dreh.is_some() {
        for z in &auftrag.ziele {
            // Kartenziel ist <Dreh>/01_KAMERA/<Karte>: den Drehordner mit allen Unterordnern anlegen.
            if let Some(drehordner) = z.parent().and_then(Path::parent) {
                struktur::anlegen(drehordner).map_err(|e| format!("{}: {e}", drehordner.display()))?;
            }
        }
    }
    // Fortsetzen nur, wenn das Ziel noch unterbrochen ist (nicht schon zur Seite gelegt).
    let fortsetzen: Vec<PathBuf> = schreiben
        .iter()
        .filter(|z| auftrag.fortsetzen.contains(z) && !auftrag.zur_seite.contains(z))
        .cloned()
        .collect();
    // Weitergedrehte Karte ergänzen (Marlon, 14.10.2026): Begleitdateien, die die Kamera neu geschrieben hat, samt
    // früherer ASC-MHL-Historie nach 05_METADATEN/frueher (nichts gelöscht); die alten Clips werden gegen diese Historie
    // geprüft, die Kopie bekommt eine neue.
    let mut fruehere_historie = Vec::new();
    let mut erneuert = Vec::new();
    for z in &fortsetzen {
        if let ingest_kern::zielstand::Stand::Ergaenzen { ersetzen, .. } =
            ingest_kern::zielstand::bestimmen(&auftrag.quelle, z)
        {
            if let Some(ablage) = ingest_kern::zielstand::begleitdateien_beiseite(z, &ersetzen, chrono::Local::now())
                .map_err(|e| format!("{}: alte Begleitdateien nicht beiseite gelegt: {e}", z.display()))?
            {
                erneuert.push(format!(
                    "Begleitdateien der Kamera erneuert ({}); alte Fassung und frühere ASC MHL aufbewahrt in {}",
                    ersetzen.iter().map(|p| p.rsplit('/').next().unwrap_or(p)).collect::<Vec<_>>().join(", "),
                    ablage.display()
                ));
                fruehere_historie.push((z.clone(), ablage));
            }
        }
    }
    // Kartennamen lesen, solange die Karte steckt: Nach der Freigabe darf sie raus, die Auswertung braucht ihn noch.
    let _ = geraet::kartenname(&auftrag.quelle);
    // Kern: kopieren, zurücklesen, zweites Lesen, frühere Kopien, ASC MHL, Freigabe (ingest_kern::ablauf, getestet).
    let ablauf = ingest_kern::ablauf::Ablauf {
        quelle: auftrag.quelle.clone(),
        schreiben: schreiben.clone(),
        vorhandene: vorhandene.clone(),
        fortsetzen,
        fruehere_historie,
        kennungen: &kennungen,
        mit_md5: auftrag.mit_md5,
        zweimal_lesen: auftrag.zweimal_lesen,
        mindest_kopien: auftrag.mindest_kopien,
        ganze_karte: geraet::ist_volume_wurzel(&auftrag.quelle).unwrap_or(false),
        werkzeug: "Stage Ingest".into(),
        version: app.package_info().version.to_string(),
    };
    let gesichert = ingest_kern::ablauf::sichern(&ablauf, abbruch, |m| {
        let f = match m {
            ingest_kern::ablauf::Meldung::Kopieren(meldung) => Fortschritt::Kopieren { meldung },
            ingest_kern::ablauf::Meldung::Pruefen { ziel, pfad } => {
                Fortschritt::Pruefen { ziel, pfad: pfad.to_string() }
            }
            ingest_kern::ablauf::Meldung::Nachlesen { pfad } => Fortschritt::Nachlesen { pfad: pfad.to_string() },
        };
        let _ = app.emit(FORTSCHRITT, f);
    })?;
    let ingest_kern::ablauf::Gesichert { kopie, urteile, mhl, mut freigabe } = gesichert;
    for z in &zur_seite_gelegt {
        freigabe.hinweise.push(format!("Unvollständiger Ordner zur Seite gelegt (nichts gelöscht): {z}"));
    }
    freigabe.hinweise.extend(erneuert);
    if auftrag.weniger_kopien_bestaetigt {
        freigabe.hinweise.push(format!(
            "Bewusst mit weniger Zielen als den verlangten {} Kopien gestartet (bestätigt am {}).",
            auftrag.mindest_kopien,
            chrono::Local::now().format("%d.%m.%Y %H:%M")
        ));
    }
    // Clip-Angaben aus der ersten guten Kopie (geprüft, nicht von der Karte): für ALE und Timecode-Zuordnung.
    let mut clips = urteile.iter().find(|u| u.gut()).map(|u| ale::clips_lesen(&kopie, &u.ordner)).unwrap_or_default();
    // Kameraeinstellungen des Projekts (Systemkarte): nur Warnung in Urteil, Bericht und Zusammenfassung.
    let abweichend: std::collections::HashMap<String, Vec<String>> = auftrag
        .kamera
        .as_ref()
        .map(|k| {
            clips
                .iter()
                .filter_map(|c| {
                    let a = ingest_kern::clip::abweichungen(c.angaben.as_ref()?, k);
                    (!a.is_empty()).then(|| (soll::ohne_endung(&c.pfad).to_owned(), a))
                })
                .collect()
        })
        .unwrap_or_default();
    if !abweichend.is_empty() {
        let mut namen = abweichend.iter().map(|(n, a)| format!("{n} ({})", a.join(", "))).collect::<Vec<_>>();
        namen.sort();
        freigabe.hinweise.push(format!(
            "Weicht von den Kameraeinstellungen des Projekts ab ({} von {} Clips): {}",
            abweichend.len(),
            clips.len(),
            namen.join("; ")
        ));
    }
    if auftrag.mindest_kopien < 2 {
        freigabe
            .hinweise
            .push(format!("Schwelle auf {} Kopie gesenkt (Studio-Standard 2): nur für Tests.", auftrag.mindest_kopien));
    }
    if !kopie.ausgelassen.is_empty() {
        freigabe
            .hinweise
            .push(format!("Nicht kopiert (Verknüpfung oder Sonderdatei): {}", kopie.ausgelassen.join(", ")));
    }
    let _ =
        app.emit(FORTSCHRITT, Fortschritt::Freigabe { sicher: freigabe.sicher, kopien: freigabe.unabhaengige_kopien });

    // ALE auf jedes gute Ziel (Clip-Angaben oben gelesen).
    let ale_text =
        clips.iter().any(|c| c.angaben.as_ref().is_some_and(|a| a.start_tc.is_some())).then(|| ale::ale(&clips));
    let karte = geraet::kartenname(&auftrag.quelle);
    let ale: Vec<Option<PathBuf>> = urteile
        .iter()
        .map(|u| {
            let text = ale_text.as_ref().filter(|_| u.gut())?;
            let ordner = struktur::metadatenordner(&u.ordner);
            std::fs::create_dir_all(&ordner).ok()?;
            let pfad = ordner.join(format!("{}.ale", struktur::ordnername(&karte)));
            ingest_kern::sicher_schreiben(&pfad, text.as_bytes()).ok().map(|_| pfad)
        })
        .collect();
    // ART CMD: pro Clip eine CSV nach 05_METADATEN (aus der ersten guten Kopie), auf alle guten Ziele verteilt.
    let mut bewegung = Vec::new();
    if let (Some(art), Some(erstes)) = (auftrag.art_cmd.as_ref(), urteile.iter().find(|u| u.gut())) {
        let gute: Vec<&PathBuf> = urteile.iter().filter(|u| u.gut()).map(|u| &u.ordner).collect();
        let mut fehler = Vec::new();
        for c in clips.iter().filter(|c| c.angaben.is_some()) {
            let _ = app.emit(FORTSCHRITT, Fortschritt::Nachlesen { pfad: format!("ART CMD: {}", c.pfad) });
            let stamm = soll::ohne_endung(&c.pfad).to_owned();
            let ziel_csv = struktur::metadatenordner(&erstes.ordner).join(format!("{stamm}.csv"));
            match artcmd::exportieren(art, &erstes.ordner.join(&c.pfad), &ziel_csv)
                .and_then(|_| std::fs::read_to_string(&ziel_csv).map_err(|e| e.to_string()))
                .and_then(|t| artcmd::auswerten(&t))
            {
                Ok(b) => {
                    for z in gute.iter().skip(1) {
                        let ordner = struktur::metadatenordner(z);
                        let _ = std::fs::create_dir_all(&ordner);
                        if let Ok(inhalt) = std::fs::read(&ziel_csv) {
                            let _ = ingest_kern::sicher_schreiben(&ordner.join(format!("{stamm}.csv")), &inhalt);
                        }
                    }
                    bewegung.push((c.pfad.clone(), b));
                }
                Err(e) => fehler.push(format!("{}: {e}", c.pfad)),
            }
        }
        if !fehler.is_empty() {
            freigabe.hinweise.push(format!("Bewegungsdaten (ART CMD) fehlen: {}", fehler.join("; ")));
        }
    }
    // Take-ID im Clip (Systemkarte „Clip ↔ Take“): Info 1 auch aus der CSV von ART CMD (falls die Metadaten des
    // Containers sie nicht tragen), dann der QR-Code der Klappe im Bild. Nur mit Soll-Liste und ART CMD.
    if let (Some(erstes), false) = (urteile.iter().find(|u| u.gut()), auftrag.soll.is_empty()) {
        for c in clips.iter_mut().filter(|c| c.kennung.is_none()) {
            let csv = struktur::metadatenordner(&erstes.ordner).join(format!("{}.csv", soll::ohne_endung(&c.pfad)));
            if let Ok(t) = std::fs::read_to_string(&csv) {
                c.kennung = ingest_kern::kennung::eindeutig(ingest_kern::kennung::in_text(&t)).map(|k| k.text());
            }
        }
        if let (Some(art), Ok(cache)) = (auftrag.art_cmd.as_ref(), app.path().app_cache_dir()) {
            for c in clips.iter_mut().filter(|c| c.angaben.is_some()) {
                let _ = app.emit(FORTSCHRITT, Fortschritt::Nachlesen { pfad: format!("QR-Klappe: {}", c.pfad) });
                c.qr = qr::suchen(&erstes.ordner.join(&c.pfad), art, &cache);
            }
        }
    }
    let abgleich = (!auftrag.soll.is_empty()).then(|| soll::abgleichen(&kopie, &auftrag.soll, &clips));
    if let Some(a) = abgleich.as_ref().filter(|a| !a.fehlt.is_empty()) {
        // Zusätzliche Warnung; die Freigabe hängt weiter an den geprüften Kopien (Konzept 6a).
        let liste = a.fehlt.iter().map(|s| format!("{} ({} Take {})", s.clip, s.szene, s.take)).collect::<Vec<_>>();
        freigabe.hinweise.push(format!("Gedreht, aber nicht auf der Karte: {}", liste.join(", ")));
    }
    // Kamerauhr: Clips mit unglaubwürdigem Datum (z. B. 2012-01-01 bei nicht gestellter Uhr) nur melden, nie einsortieren.
    if let Some(t) = kopie
        .dateien
        .iter()
        .filter(|d| clips.iter().any(|c| c.pfad == d.pfad))
        .map(|d| d.geaendert)
        .min()
        .filter(|t| !karte_db::aufnahme_plausibel(*t, kopie.beginn))
    {
        freigabe.hinweise.push(format!(
            "Kamerauhr prüfen: Die Clips tragen das Datum {}. Das passt nicht zum Einlesen; wahrscheinlich war die Uhr \
             der Kamera nicht gestellt. Die Karte ist trotzdem vollständig kopiert; das Ordnerdatum kommt vom Drehort.",
            t.format("%d.%m.%Y")
        ));
    }
    // Bericht auf jedes Ziel, auch auf fehlerhafte (dort belegt er den Fehler), soweit schreibbar.
    // Abschnitt „Clips“ im Bericht: Kamerawerte (EI · K · Tint · Look · Gamma, Systemkarte Farbe) und Vorschaubilder
    // (gleich gemerkt für die Spalte „Vorschau“), aus der ersten guten Kopie. Nach der Freigabe: die Entscheidung
    // wartet nie darauf. Ein Fehler kostet nur Werte oder Bilder.
    let mut clips_bericht = Vec::new();
    let mut farbe: Vec<String> = Vec::new();
    if let (Some(erstes), Ok(cache)) = (urteile.iter().find(|u| u.gut()), app.path().app_cache_dir()) {
        for c in clips.iter().filter(|c| c.angaben.is_some()) {
            let _ = app.emit(FORTSCHRITT, Fortschritt::Nachlesen { pfad: format!("Vorschaubilder: {}", c.pfad) });
            let datei = erstes.ordner.join(&c.pfad);
            let csv = struktur::metadatenordner(&erstes.ordner).join(format!("{}.csv", soll::ohne_endung(&c.pfad)));
            let w = technik::lesen(&technik::Anfrage { datei: datei.clone(), csv: csv.is_file().then_some(csv) });
            // Farbe gegen die Vorgabe des Projekts (0027): nur Warnung, gold im Bericht.
            if let Some(k) = auftrag.kamera.as_ref() {
                let f = ingest_kern::clip::farbe_abweichungen(
                    k,
                    w.get("gamma").map(String::as_str),
                    w.get("look").map(String::as_str),
                );
                if !f.is_empty() {
                    farbe.push(format!("{}: {}", c.pfad.rsplit('/').next().unwrap_or(&c.pfad), f.join(", ")));
                }
            }
            let werte = [
                w.get("ei").map(|v| format!("EI {v}")),
                w.get("weissK").map(|v| format!("{v} K")),
                w.get("tint").map(|v| format!("Tint {v}")),
                w.get("look").cloned(),
                w.get("gamma").cloned(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
            let bilder: Vec<Vec<u8>> = vorschaubilder::erzeugen(&datei, auftrag.art_cmd.as_deref(), &cache)
                .map(|d| d.iter().filter_map(|p| std::fs::read(p).ok()).collect())
                .unwrap_or_default();
            if !werte.is_empty() || !bilder.is_empty() {
                clips_bericht.push(ingest_bericht::ClipBericht {
                    name: soll::ohne_endung(c.pfad.rsplit('/').next().unwrap_or(&c.pfad)).to_owned(),
                    werte,
                    bilder,
                });
            }
        }
    }
    if !farbe.is_empty() {
        freigabe.hinweise.push(format!("Farbe weicht vom Projekt ab (Gamma/Look): {}", farbe.join("; ")));
    }
    let version = app.package_info().version.to_string();
    // Ort und Wetter des Drehorts (0035) für den Bericht; ohne Netz oder Drehort bleibt es weg.
    let umfeld = match (&auftrag.plate_zugang, &auftrag.plate_dreh) {
        (Some(z), Some(id)) => app.state::<Arc<plate::Plate>>().dreh_umfeld(z, id).ok(),
        _ => None,
    };
    let angaben = ingest_bericht::Angaben {
        version: &version,
        mit_md5: auftrag.mit_md5,
        projekt: projekt_zeilen(auftrag, umfeld.as_ref()),
        clips: clips_bericht,
        scan: None,
    };
    let berichte: Vec<Result<PathBuf, String>> = (0..urteile.len())
        .map(|i| {
            let pdf =
                ingest_bericht::pdf(&kopie, &urteile, &kennungen, &freigabe, i, &angaben).map_err(|e| e.to_string())?;
            ingest_bericht::schreiben(&urteile[i].ordner, &pdf, &kopie.beginn).map_err(|e| e.to_string())
        })
        .collect();
    // Take je Clip (ohne Endung) aus dem Abgleich, mit der Art der Zuordnung.
    let take_von = abgleich.as_ref().map(take_je_clip).unwrap_or_default();

    // Ab hier steht nichts mehr im PDF: Probleme gehen in die Nachträge.
    let mut nachtraege: Vec<String> = Vec::new();
    let mut datenbank_abgelehnt: Vec<String> = Vec::new();
    // Karte und Clips in die gemeinsame Datenbank (nur mit festem Projekt). Ein Fehler sperrt nichts.
    let datenbank = match (&auftrag.plate_zugang, &auftrag.plate_projekt) {
        (Some(z), Some(p)) => {
            let _ = app.emit(FORTSCHRITT, Fortschritt::Nachlesen { pfad: "Karte und Clips in die Datenbank".into() });
            let r = karte_in_datenbank(
                app, auftrag, z, p, &kopie, &urteile, &kennungen, &clips, &bewegung, &take_von, &berichte, &freigabe,
            );
            match &r {
                Ok((_, abgelehnt)) if !abgelehnt.is_empty() => {
                    nachtraege.push(format!("Datenbank: nicht übernommen: {}", abgelehnt.join("; ")));
                    datenbank_abgelehnt = abgelehnt.clone();
                }
                Err(e) => nachtraege.push(format!("Karte nicht in die Datenbank geschrieben: {e}")),
                _ => {}
            }
            Some(r.map(|(id, _)| id))
        }
        _ => None,
    };

    // Mittelbild je Take (ART CMD, im Hintergrund, das Ergebnis wartet nicht darauf): neben die Metadaten jeder guten
    // Kopie (`05_METADATEN/<Clip>.jpg`, Studio wie Plate; Marlon, 19.10.2026), für Takes des Plate Assistant zusätzlich
    // in die Datenbank (0029, foto.quelle = clip), wenn die Karte dort geschrieben ist.
    if let (Some(art), Some(erstes), Ok(cache)) =
        (&auftrag.art_cmd, urteile.iter().find(|u| u.gut()), app.path().app_cache_dir())
    {
        let gute: Vec<PathBuf> = urteile.iter().filter(|u| u.gut()).map(|u| u.ordner.clone()).collect();
        let mit_take: Vec<(String, String)> = clips
            .iter()
            .filter_map(|c| take_von.get(soll::ohne_endung(&c.pfad)).map(|(t, _)| (t.clone(), c.pfad.clone())))
            .collect();
        let dateien: Vec<mittelbild::DateiAuftrag> = mittelbild::je_take_ein_clip(mit_take)
            .into_iter()
            .map(|(_, pfad)| mittelbild::DateiAuftrag {
                datei: erstes.ordner.join(&pfad),
                kopien: gute.iter().map(|g| g.join(&pfad)).collect(),
            })
            .collect();
        let plate = Arc::clone(&app.state::<Arc<plate::Plate>>());
        let datenbank_zugang = match (&auftrag.plate_zugang, &auftrag.plate_projekt, datenbank.as_ref()) {
            (Some(z), Some(pp), Some(Ok(_))) => Some((z, pp)),
            _ => None,
        };
        let take_plate = datenbank_zugang
            .and_then(|(z, pp)| plate.drehs_mit_plan(z, &pp.id, None).ok())
            .map(|v| zuordnung::take_zu_plate(&v))
            .unwrap_or_default();
        // Studio-Takes (0032): Einstellung und Drehort je Take aus dem Spiegel der Stage.
        let studio_takes: std::collections::HashMap<String, (String, String)> = datenbank_zugang
            .and_then(|(z, pp)| plate.studio(z, &pp.id).ok())
            .map(|v| {
                v.as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|e| {
                        let t = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
                        let (eid, did) = (t(&e["id"]), t(&e["dreh_id"]));
                        e["studio_take"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(move |t| Some((t["id"].as_str()?.to_owned(), (eid.clone(), did.clone()))))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let paare: Vec<(String, String)> = clips
            .iter()
            .filter_map(|c| {
                let (t, _) = take_von.get(soll::ohne_endung(&c.pfad))?;
                let mit_foto =
                    auftrag.soll.iter().any(|s| (s.quelle == "plate" || s.quelle == "studio") && &s.take_id == t);
                mit_foto.then(|| (t.clone(), c.pfad.clone()))
            })
            .collect();
        let (rel_karte, _, _) = karte_db::ort(&erstes.ordner, None);
        let auftraege: Vec<mittelbild::Auftrag> = mittelbild::je_take_ein_clip(paare)
            .into_iter()
            .filter_map(|(take, pfad)| {
                let (studio, (plate_id, dreh_id)) = match take_plate.get(&take) {
                    Some(p) => (false, p.clone()),
                    None => (true, studio_takes.get(&take)?.clone()),
                };
                let original = if rel_karte.starts_with('/') || rel_karte.contains(':') {
                    pfad.clone()
                } else {
                    format!("{rel_karte}/{pfad}")
                };
                let klappe = auftrag
                    .soll
                    .iter()
                    .find(|s| s.take_id == take)
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s.start_zeit).ok())
                    .map(|t| t.to_utc());
                Some(mittelbild::Auftrag {
                    datei: erstes.ordner.join(&pfad),
                    take_id: take,
                    plate_id,
                    dreh_id,
                    studio,
                    original,
                    klappe,
                })
            })
            .collect();
        let datenbank = datenbank_zugang.map(|(z, _)| (plate, z.clone()));
        mittelbild::im_hintergrund(datenbank, art.clone(), cache, dateien, auftraege);
    }

    // Zusammenfassung der Karte neben den Bericht, auf jedes gute Ziel (für die Projektübersicht).
    {
        use ingest_kern::uebersicht::{self, KartenZusammenfassung};
        let mut z = KartenZusammenfassung {
            format: uebersicht::FORMAT,
            karte: geraet::kartenname(&auftrag.quelle),
            beginn: kopie.beginn.to_rfc3339(),
            version: app.package_info().version.to_string(),
            freigegeben: freigabe.sicher,
            unabhaengige_kopien: freigabe.unabhaengige_kopien,
            grund: freigabe.grund.clone(),
            projekt: projekt_zeilen(auftrag, None).into_iter().collect(),
            karte_id: datenbank.as_ref().and_then(|d| d.as_ref().ok()).cloned(),
            einsortiert: None,
            geloescht: vec![],
            ohne_aufnahme: vec![],
            stimmt_so: vec![],
            clips: clip_eintraege(&clips, &take_von, &auftrag.soll, &abweichend),
        };
        // Ergänzte Karte: Hand-Zuordnungen und Datenbank-ID der früheren Zusammenfassung bleiben.
        if let Some(alt) = urteile
            .iter()
            .filter(|u| u.gut())
            .find_map(|u| uebersicht::lesen(&struktur::berichtordner(&u.ordner), &z.karte))
        {
            uebersicht::frueheres_uebernehmen(&mut z, &alt);
        }
        for u in urteile.iter().filter(|u| u.gut()) {
            if let Err(e) = uebersicht::schreiben(&struktur::berichtordner(&u.ordner), &z) {
                nachtraege.push(format!("Zusammenfassung nicht geschrieben ({}): {e}", u.ordner.display()));
            }
        }
    }

    // 02_PLATES: Plates des gewählten Drehorts mit Fotos und Verweisen auf die Clips (nur in einer Drehstruktur).
    let plates_ablage = match (&auftrag.plate_zugang, &auftrag.plate_dreh, &auftrag.dreh) {
        (Some(z), Some(dreh_id), Some(_)) => {
            let drehordner: Vec<PathBuf> = urteile
                .iter()
                .filter(|u| u.gut())
                .filter_map(|u| u.ordner.parent().and_then(Path::parent).map(Path::to_path_buf))
                .collect();
            let _ = app
                .emit(FORTSCHRITT, Fortschritt::Nachlesen { pfad: "Plates und Fotos aus dem Plate Assistant".into() });
            let a = plates::ablegen(&app.state::<Arc<plate::Plate>>(), z, dreh_id, &drehordner);
            if !a.fehler.is_empty() {
                nachtraege.push(format!("02_PLATES unvollständig: {}", a.fehler.join("; ")));
            }
            Some(a)
        }
        _ => None,
    };

    // Karte an die Stage melden (nach Bericht, damit sein Pfad mitgeht). Ein Fehler sperrt nichts.
    let stage = auftrag.stage_adresse.as_deref().filter(|a| !a.trim().is_empty()).map(|adresse| {
        let version = app.package_info().version.to_string();
        let daten = stage_daten(&version, auftrag, &kopie, &urteile, &kennungen, &clips, &ale, &berichte, &freigabe);
        // Die Stage verlangt mindestens einen Clip (Karte ohne lesbare .mov/.mxf: nichts zu melden).
        if daten["clips"].as_array().is_none_or(|c| c.is_empty()) {
            return Err("keine Clips mit Timecode auf der Karte, nichts gemeldet".to_string());
        }
        stage::karte_melden(adresse, daten)
    });
    match &stage {
        Some(Err(e)) => nachtraege.push(format!("Nicht an die Stage gemeldet: {e}")),
        Some(Ok(d)) if d["ok"] != true => {
            nachtraege.push(format!("Stage hat die Karte abgelehnt: {}", d["meldung"].as_str().unwrap_or("ohne Grund")))
        }
        _ => {}
    }
    // Nachträge neben den Bericht auf jedes gute Ziel, damit sie mit der Karte bleiben.
    if !nachtraege.is_empty() {
        let text = format!(
            "Stage Ingest: Nachträge zum Bericht der Karte {} (Einlesen {})\nDie Kopie und ihre Freigabe sind davon nicht betroffen.\n\n- {}\n",
            geraet::kartenname(&auftrag.quelle),
            kopie.beginn.to_rfc3339(),
            nachtraege.join("\n- ")
        );
        let name = format!(
            "{}_Nachtrag_{}.txt",
            struktur::ordnername(&geraet::kartenname(&auftrag.quelle)),
            kopie.beginn.format("%Y-%m-%d_%H%M%SZ")
        );
        for u in urteile.iter().filter(|u| u.gut()) {
            let ordner = struktur::berichtordner(&u.ordner);
            let _ = std::fs::create_dir_all(&ordner);
            let _ = ingest_kern::sicher_schreiben(&ordner.join(&name), text.as_bytes());
        }
    }
    let kopie_dateien: std::collections::BTreeMap<String, u64> =
        kopie.dateien.iter().map(|d| (d.pfad.clone(), d.groesse)).collect();
    let ergebnis = KartenErgebnis {
        kopie,
        urteile,
        kennungen,
        mhl,
        clips,
        ale,
        bewegung,
        plates: plates_ablage,
        stage,
        datenbank,
        abgleich,
        berichte,
        freigabe,
        datenbank_abgelehnt,
        nachtraege,
        fingerabdruck: fingerabdruck_von(&kopie_dateien),
    };
    if let Err(e) = verlauf_anhaengen(app, &ergebnis) {
        eprintln!("Verlauf nicht geschrieben: {e}"); // die Karte ist trotzdem kopiert und belegt
    }
    vorgaenge_vormerken(app, &ergebnis.urteile.iter().map(|u| u.ordner.clone()).collect::<Vec<_>>(), &[]);
    Ok(ergebnis)
}

/// Ergebnis von „Kopie aus Kopie“ (Kaskade): die neue Kopie, Urteile (Quelle zuerst) und die neue Freigabe der Karte.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct KaskadenErgebnis {
    quelle: PathBuf,
    ziel: PathBuf,
    urteile: Vec<Urteil>,
    kennungen: Vec<Kennung>,
    freigabe: Freigabe,
    bericht: Option<PathBuf>,
}

#[cfg(test)]
mod kaskaden_ziel_test {
    #[test]
    fn struktur_bleibt() {
        let q = std::path::Path::new("/ssd/ingest/TEST/2026-10-08_STUDIO_2/01_KAMERA/A004R132");
        assert_eq!(
            super::kaskaden_ziel(q, std::path::Path::new("/nas/Footage")),
            std::path::PathBuf::from("/nas/Footage/TEST/2026-10-08_STUDIO_2/01_KAMERA/A004R132")
        );
        assert_eq!(
            super::kaskaden_ziel(std::path::Path::new("/ssd/A004R132"), std::path::Path::new("/nas")),
            std::path::PathBuf::from("/nas/A004R132")
        );
    }
}

/// Zielpfad einer Kopie aus Kopie: In einer Drehstruktur (`…/<PROJEKT>/<Dreh>/01_KAMERA/<Karte>`) dieselbe Struktur
/// unter `basis`, sonst nur der Kartenordner.
fn kaskaden_ziel(quelle: &Path, basis: &Path) -> PathBuf {
    let teile: Vec<_> = quelle.components().rev().take(4).collect();
    let in_struktur =
        quelle.parent().and_then(Path::file_name).is_some_and(|n| n == struktur::KAMERA) && teile.len() == 4;
    if in_struktur {
        teile.iter().rev().fold(basis.to_path_buf(), |p, k| p.join(k.as_os_str()))
    } else {
        basis.join(quelle.file_name().unwrap_or_default())
    }
}

/// Kopie aus Kopie: Ist die Karte nicht mehr da, die fehlende Kopie aus einer früheren, geprüften Kopie erstellen.
/// Geprüft gegen die ursprünglichen Prüfsummen der Karte (ASC MHL der Quelle); zählt die Quelle mit.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn kopie_aus_kopie(
    app: AppHandle,
    laufend: State<'_, Laufend>,
    plate: State<'_, Arc<plate::Plate>>,
    quelle: PathBuf,
    ziel_basis: PathBuf,
    mindest_kopien: usize,
    zugang: Option<plate::Zugang>,
    projekt: Option<PlateProjekt>,
) -> Result<KaskadenErgebnis, String> {
    if laufend.aktiv.swap(true, Ordering::SeqCst) {
        return Err(
            "Es läuft schon ein anderer Vorgang (Kopieren, Prüfen oder Löschen). Danach nochmals versuchen.".into()
        );
    }
    laufend.abbruch.store(false, Ordering::SeqCst);
    let aktiv = Arc::clone(&laufend.aktiv);
    let abbruch = Arc::clone(&laufend.abbruch);
    let p = Arc::clone(&plate);
    let app2 = app.clone();
    let ergebnis = tauri::async_runtime::spawn_blocking(move || {
        kaskade_ausfuehren(&app, &p, &quelle, &ziel_basis, mindest_kopien, zugang.as_ref(), projekt.as_ref(), &abbruch)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    aktiv.store(false, Ordering::SeqCst);
    if let Ok(e) = &ergebnis {
        vorgaenge_vormerken(&app2, &[e.ziel.clone(), e.quelle.clone()], &[]);
    }
    ergebnis
}

#[allow(clippy::too_many_arguments)]
fn kaskade_ausfuehren(
    app: &AppHandle,
    plate: &plate::Plate,
    quelle: &Path,
    ziel_basis: &Path,
    mindest_kopien: usize,
    zugang: Option<&plate::Zugang>,
    projekt: Option<&PlateProjekt>,
    abbruch: &AtomicBool,
) -> Result<KaskadenErgebnis, String> {
    let ziel = kaskaden_ziel(quelle, ziel_basis);
    // Kennungen vorher: beide Platten müssen erreichbar sein; dieselbe Platte zählt nur einmal.
    let k_quelle = geraet::kennung(quelle).map_err(|e| format!("{}: {e}", quelle.display()))?;
    let ort = struktur::vorhandener_vorfahr(&ziel).unwrap_or(ziel_basis);
    let k_ziel = geraet::kennung(ort).map_err(|e| format!("{}: {e}", ziel.display()))?;
    if k_quelle.sicher && k_ziel.sicher && k_quelle.wert == k_ziel.wert {
        return Err(
            "Das Ziel liegt auf derselben Platte wie die vorhandene Kopie; das wäre keine unabhängige Kopie.".into()
        );
    }
    // In einer Drehstruktur den Drehordner mit allen Unterordnern anlegen (wie beim Einlesen).
    if ziel.parent().and_then(Path::file_name).is_some_and(|n| n == struktur::KAMERA) {
        if let Some(drehordner) = ziel.parent().and_then(Path::parent) {
            struktur::anlegen(drehordner).map_err(|e| format!("{}: {e}", drehordner.display()))?;
        }
    }
    let k = ingest_kern::kaskade::aus_kopie(quelle, &ziel, abbruch, |meldung| {
        let _ = app.emit(FORTSCHRITT, Fortschritt::Kopieren { meldung });
    })?;
    let urteil_neu = pruefen::zurueckpruefen(&k.kopie, true, abbruch, |ziel, pfad| {
        let _ = app.emit(FORTSCHRITT, Fortschritt::Pruefen { ziel, pfad: pfad.to_string() });
    })
    .map_err(|e| {
        let _ = std::fs::remove_dir_all(&ziel); // nur die neue, ungeprüfte Kopie
        e.to_string()
    })?;
    let quelle_gut = k.quelle_abweichungen.is_empty();
    let mut urteile = vec![Urteil {
        ordner: quelle.to_path_buf(),
        geprueft: k.kopie.dateien.len(),
        abweichungen: k.quelle_abweichungen.clone(),
        kopierfehler: None,
    }];
    urteile.extend(urteil_neu.into_iter().map(|mut u| {
        if !quelle_gut {
            u.kopierfehler.get_or_insert_with(|| "Quelle passt nicht zu den Prüfsummen der Karte".into());
        }
        u
    }));
    // Neue MHL-Generation auf der neuen Kopie (transfer, verified gegen die mitkopierte Historie); die Quelle bekommt
    // eine Generation „in-place“, weil sie dabei vollständig gegen die Karte nachgeprüft wurde.
    let angaben = mhl::Angaben {
        werkzeug: "Stage Ingest".into(),
        version: app.package_info().version.to_string(),
        zeit: k.kopie.beginn,
        nur_pruefen: false,
    };
    for (i, u) in urteile.iter_mut().enumerate() {
        if u.gut() {
            let a = mhl::Angaben { nur_pruefen: i == 0, ..angaben.clone() };
            if let Err(e) = mhl::schreiben(&u.ordner, &k.kopie, &a) {
                u.kopierfehler = Some(format!("ASC MHL nicht geschrieben: {e}"));
            }
        }
    }
    let kennungen = vec![k_quelle, k_ziel];
    let umfang = freigabe::Umfang {
        dateien: k.kopie.dateien.len(),
        ganze_karte: true,
        historie_abweichungen: k.quelle_abweichungen.len(),
    };
    let mut freigabe = freigabe::beurteilen(&urteile, &kennungen, mindest_kopien, umfang);
    freigabe.hinweise.push(format!(
        "Kopie aus Kopie: aus {} erstellt, geprüft gegen die ursprünglichen Prüfsummen der Karte (ASC MHL).",
        quelle.display()
    ));
    // Zusammenfassung der Karte (für Projekt-Seite und Verlauf) auf beiden Kopien nachführen.
    let mut zusammenfassung = None;
    if let Ok(dateien) = std::fs::read_dir(struktur::berichtordner(quelle)) {
        let name = quelle.file_name().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_default();
        for d in dateien.flatten() {
            let n = d.file_name().to_string_lossy().into_owned();
            // Genau diese Karte, nicht jede mit demselben Namensanfang („Untitled“ träfe sonst „Untitled 1“).
            if n.eq_ignore_ascii_case(&format!("{name}{}", ingest_kern::uebersicht::ENDUNG)) {
                if let Ok(mut z) = serde_json::from_slice::<ingest_kern::uebersicht::KartenZusammenfassung>(
                    &std::fs::read(d.path()).unwrap_or_default(),
                ) {
                    z.freigegeben = freigabe.sicher;
                    z.unabhaengige_kopien = freigabe.unabhaengige_kopien;
                    z.grund = freigabe.grund.clone();
                    for u in urteile.iter().filter(|u| u.gut()) {
                        if let Err(e) = ingest_kern::uebersicht::schreiben(&struktur::berichtordner(&u.ordner), &z) {
                            freigabe
                                .hinweise
                                .push(format!("Zusammenfassung nicht geschrieben ({}): {e}", u.ordner.display()));
                        }
                    }
                    zusammenfassung = Some(z);
                }
            }
        }
    }
    // Datenbank: Kopienzahl und Freigabe der Karte nachführen (gleiche Karten-ID wie beim Einlesen).
    if let (Some(z), Some(zu), Some(zf)) = (zugang, projekt, zusammenfassung.as_ref()) {
        let reel = zf.clips.iter().find_map(|c| soll::arri_reel(&c.name).map(|(r, k)| format!("{r}{k}")));
        let ort = karte_db::ort(quelle, geraet::kennung_schnell(quelle).ok().as_ref());
        let karte = karte_db::Karte {
            projekt_id: &zu.id,
            projekt_kurzname: &zu.kurzname,
            name: &zf.karte,
            reel: reel.as_deref(),
            eingelesen_am: chrono::DateTime::parse_from_rfc3339(&zf.beginn)
                .map(|t| t.to_utc())
                .unwrap_or(k.kopie.beginn),
            erste_aufnahme: None,
            kopien: freigabe.unabhaengige_kopien,
            freigegeben: freigabe.sicher,
            speicherort: Some(ort.0.clone()),
            ordner_datum: ort.1.clone(),
            ablage: ort.2.clone(),
            bericht_ok: true,
        };
        if zf.karte_id.as_deref() == Some(karte_db::karte_id(&karte).as_str()) {
            let (_, aenderungen, _) = karte_db::aenderungen(&karte, &[], chrono::Utc::now(), plate::ulid_aehnlich);
            match plate.karte_schreiben(z, aenderungen) {
                Ok(a) if a.is_empty() => {}
                Ok(a) => freigabe.hinweise.push(format!("Datenbank: {}", a.join("; "))),
                Err(e) => freigabe.hinweise.push(format!("Datenbank nicht nachgeführt: {e}")),
            }
        }
    }
    // Bericht auf die neue Kopie (Dateiliste ohne die mitkopierte Historie).
    let mut fuer_bericht = k.kopie.clone();
    fuer_bericht.dateien.retain(|d| !d.pfad.starts_with("ascmhl/"));
    let version = app.package_info().version.to_string();
    let b_angaben = ingest_bericht::Angaben {
        version: &version,
        mit_md5: true,
        projekt: zusammenfassung.as_ref().map(|z| z.projekt.clone().into_iter().collect()).unwrap_or_default(),
        clips: Vec::new(),
        scan: None,
    };
    let bericht = ingest_bericht::pdf(&fuer_bericht, &urteile, &kennungen, &freigabe, 1, &b_angaben)
        .map_err(|e| e.to_string())
        .and_then(|pdf| ingest_bericht::schreiben(&ziel, &pdf, &k.kopie.beginn).map_err(|e| e.to_string()))
        .map_err(|e| freigabe.hinweise.push(format!("Bericht nicht geschrieben: {e}")))
        .ok();
    Ok(KaskadenErgebnis { quelle: quelle.to_path_buf(), ziel, urteile, kennungen, freigabe, bericht })
}

/// Ergebnis des Einsortierens pro Kopie (Platte).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct EinsortiertStand {
    zusammenfassung: PathBuf,
    ergebnis: Result<ingest_kern::einsortieren::Verschoben, String>,
}

/// Sortiert eine Karte aus `<Datum>_OHNE_DREHORT` in den Drehordner `ziel` ein, auf jeder gefundenen Kopie (nur
/// Umbenennen auf derselben Platte, danach volle Prüfung gegen ASC MHL). Nie während eines anderen Vorgangs.
#[tauri::command]
async fn karte_einsortieren(
    app: AppHandle,
    laufend: State<'_, Laufend>,
    plate: State<'_, Arc<plate::Plate>>,
    zugang: Option<plate::Zugang>,
    stage_adresse: Option<String>,
    kopien: Vec<PathBuf>,
    ziel: String,
) -> Result<Vec<EinsortiertStand>, String> {
    let p = Arc::clone(&plate);
    if laufend.aktiv.swap(true, Ordering::SeqCst) {
        return Err(
            "Es läuft schon ein anderer Vorgang (Kopieren, Prüfen oder Löschen). Danach nochmals versuchen.".into()
        );
    }
    laufend.abbruch.store(false, Ordering::SeqCst);
    let aktiv = Arc::clone(&laufend.aktiv);
    let abbruch = Arc::clone(&laufend.abbruch);
    let ergebnis = tauri::async_runtime::spawn_blocking(move || {
        let staende: Vec<EinsortiertStand> = kopien
            .into_iter()
            .map(|zusammenfassung| {
                let ergebnis = ingest_kern::einsortieren::verschieben(&zusammenfassung, &ziel, &abbruch, |pfad| {
                    let _ = app.emit(FORTSCHRITT, Fortschritt::Nachpruefen { pfad: pfad.to_string() });
                });
                EinsortiertStand { zusammenfassung, ergebnis }
            })
            .collect::<Vec<_>>();
        // Speicherort in der gemeinsamen Datenbank: wie beim Einlesen das NAS, sonst die erste Kopie.
        let gut: Vec<&ingest_kern::einsortieren::Verschoben> =
            staende.iter().filter_map(|s| s.ergebnis.as_ref().ok()).collect();
        let haupt = gut
            .iter()
            .find(|v| geraet::kennung_schnell(&v.karte).is_ok_and(|k| k.art == geraet::Art::Netz))
            .or(gut.first());
        if let (Some(v), Some(z)) = (haupt, zugang.as_ref()) {
            let karte_id = std::fs::read(&v.zusammenfassung)
                .ok()
                .and_then(|b| serde_json::from_slice::<ingest_kern::uebersicht::KartenZusammenfassung>(&b).ok())
                .and_then(|k| k.karte_id);
            if let Some(id) = karte_id {
                let a = karte_db::ort_aenderungen(
                    &id,
                    &v.karte,
                    geraet::kennung_schnell(&v.karte).ok().as_ref(),
                    chrono::Utc::now(),
                    plate::ulid_aehnlich,
                );
                let _ = p.karte_schreiben(z, a);
            }
        }
        // Stage: Pfad-Anfang jeder verschobenen Kopie ersetzen (ein Fehler sperrt nichts).
        if let Some(adresse) = stage_adresse.as_deref().filter(|a| !a.trim().is_empty()) {
            for s in &staende {
                let Ok(v) = &s.ergebnis else { continue };
                let von = s.zusammenfassung.parent().and_then(Path::parent);
                let nach = v.karte.parent().and_then(Path::parent);
                let inhalt = std::fs::read(&v.zusammenfassung)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<ingest_kern::uebersicht::KartenZusammenfassung>(&b).ok());
                if let (Some(von), Some(nach), Some(k)) = (von, nach, inhalt) {
                    let mit_strich = |p: &Path| format!("{}/", p.display().to_string().trim_end_matches('/'));
                    // Kurzname wie in ingest.karte (Ordner des Projekts, höchstens 32 Zeichen).
                    let projekt: Option<String> = k
                        .projekt
                        .get("Kurzname")
                        .cloned()
                        .or_else(|| von.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()))
                        .map(|p| p.chars().take(32).collect());
                    let _ = stage::karte_verschoben(
                        adresse,
                        &k.karte.chars().take(40).collect::<String>(),
                        projekt.as_deref(),
                        &mit_strich(von),
                        &mit_strich(nach),
                    );
                }
            }
        }
        staende
    })
    .await
    .map_err(|e| e.to_string());
    aktiv.store(false, Ordering::SeqCst);
    ergebnis
}

/// Studio-Take bewerten bzw. Notiz setzen (nur diese zwei Felder; die Stage holt sie zurück).
#[tauri::command]
async fn studio_take_bewerten(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    id: String,
    // JSON kennt kein „Some(None)“: ob die Bewertung geändert wird, steht getrennt (null = Bewertung entfernen).
    bewertung_aendern: bool,
    bewertung: Option<String>,
    notiz: Option<String>,
) -> Result<(), String> {
    let p = Arc::clone(&plate);
    let bewertung = bewertung_aendern.then_some(bewertung.filter(|b| !b.is_empty()));
    im_hintergrund(move || p.studio_take_bewerten(&zugang, &id, bewertung, notiz)).await
}

/// Zur Seite gelegte Kartenordner (`…_ALT_…`) des Projekts auf allen Basen.
#[tauri::command]
async fn zur_seite_liste(
    basis: Vec<PathBuf>,
    kurzname: String,
) -> Result<Vec<ingest_kern::zielstand::ZurSeite>, String> {
    im_hintergrund(move || {
        Ok(basis.iter().flat_map(|b| ingest_kern::zielstand::zur_seite_gelegte(b, &kurzname)).collect())
    })
    .await
}

/// Legt einen zur Seite gelegten Kartenordner in den Papierkorb des Systems (nicht endgültig löschen), nur wenn die
/// Karte freigegeben ist, und nie während eines Kopiervorgangs (Marlon: nie im Finder löschen müssen).
#[tauri::command]
async fn zur_seite_wegwerfen(laufend: State<'_, Laufend>, pfad: PathBuf) -> Result<(), String> {
    if laufend.aktiv.load(Ordering::SeqCst) {
        return Err("Während eines Vorgangs wird nichts weggeworfen.".into());
    }
    im_hintergrund(move || {
        ingest_kern::zielstand::wegwerfen_erlaubt(&pfad)?;
        trash::delete(&pfad).map_err(|e| format!("Nicht in den Papierkorb gelegt: {e}"))
    })
    .await
}

/// Prüft eine bestehende Kopie gegen ihr ASC MHL (vollständig, ohne Cache).
#[tauri::command]
async fn ziel_nachpruefen(
    app: AppHandle,
    laufend: State<'_, Laufend>,
    ordner: PathBuf,
) -> Result<mhl::Nachpruefung, String> {
    if laufend.aktiv.swap(true, Ordering::SeqCst) {
        return Err(
            "Es läuft schon ein anderer Vorgang (Kopieren, Prüfen oder Löschen). Danach nochmals versuchen.".into()
        );
    }
    laufend.abbruch.store(false, Ordering::SeqCst);
    let aktiv = Arc::clone(&laufend.aktiv);
    let abbruch = Arc::clone(&laufend.abbruch);
    let (app2, ordner2) = (app.clone(), ordner.clone());
    let ergebnis = tauri::async_runtime::spawn_blocking(move || {
        mhl::nachpruefen(&ordner, &abbruch, |pfad| {
            let _ = app.emit(FORTSCHRITT, Fortschritt::Nachpruefen { pfad: pfad.to_string() });
        })
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    aktiv.store(false, Ordering::SeqCst);
    if ergebnis.is_ok() {
        vorgaenge_vormerken(&app2, &[ordner2], &[]);
    }
    ergebnis
}

/// Soll-Liste vom Stage-Server laden (CSV-Export, nur lesen). `adresse` aus den lokalen Einstellungen,
/// z. B. `http://<stage-server>:4400`.
#[tauri::command]
async fn soll_von_stage(adresse: String) -> Result<Vec<SollClip>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let rechner = gethostname::gethostname().to_string_lossy().into_owned();
        let url = format!("{}/export/takes.csv", adresse.trim_end_matches('/'));
        let text = ureq::get(&url)
            .query("quelle", "stage-ingest")
            .query("geraet", &rechner)
            .timeout(std::time::Duration::from_secs(5))
            .call()
            .map_err(|e| format!("Stage nicht erreichbar: {e}"))?
            .into_string()
            .map_err(|e| e.to_string())?;
        soll::stage_csv(&text)
    })
    .await
    .map_err(|e| e.to_string())?
}

// --- Plate Assistant (gemeinsame Supabase) ---------------------------------------------------------

async fn im_hintergrund<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// Abmelden: Sitzung beenden und das Passwort aus dem Schlüsselbund löschen. Nicht während eines Kopiervorgangs.
#[tauri::command]
async fn plate_abmelden(
    plate: State<'_, Arc<plate::Plate>>,
    laufend: State<'_, Laufend>,
    zugang: plate::Zugang,
) -> Result<(), String> {
    if laufend.aktiv.load(Ordering::SeqCst) {
        return Err("Während des Kopierens nicht abmelden: die Plates werden noch geholt.".into());
    }
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.abmelden(&zugang)).await
}

/// Mit dem persönlichen Konto anmelden, Passwort im Schlüsselbund ablegen. Ohne Passwort: das gemerkte nehmen.
#[tauri::command]
async fn plate_anmelden(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    passwort: String,
) -> Result<plate::Anmeldung, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        if !passwort.is_empty() {
            plate::passwort_merken(&zugang.email, &passwort)?;
        }
        p.anmelden_pruefen(&zugang)
    })
    .await
}

#[tauri::command]
async fn plate_projekte(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
) -> Result<Vec<plate::Projekt>, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.projekte(&zugang)).await
}

#[tauri::command]
async fn plate_drehs(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
) -> Result<Vec<plate::DrehKurz>, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.drehs(&zugang, 60)).await
}

#[tauri::command]
async fn plate_soll(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    dreh_id: String,
) -> Result<Vec<SollClip>, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.soll(&zugang, &dreh_id)).await
}

/// Studio-Takes des Projekts als Soll-Liste (aus `studio_take`, ersetzt die CSV der Stage).
#[tauri::command]
async fn studio_soll(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    projekt_id: String,
) -> Result<Vec<SollClip>, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.studio(&zugang, &projekt_id).map(|v| plate::studio_soll_aus(&v))).await
}

#[tauri::command]
async fn plate_projekt_anlegen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    name: String,
    kurzname: String,
    kunde_id: Option<String>,
) -> Result<String, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.projekt_anlegen(&zugang, &name, &kurzname, kunde_id.as_deref())).await
}

#[tauri::command]
async fn hdri_job_anstossen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    hdri_id: String,
    projekt_id: Option<String>,
) -> Result<(), String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.hdri_job_anstossen(&zugang, &hdri_id, projekt_id.as_deref())).await
}

#[tauri::command]
async fn plate_kunden(plate: State<'_, Arc<plate::Plate>>, zugang: plate::Zugang) -> Result<Vec<plate::Kunde>, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.kunden(&zugang)).await
}

#[tauri::command]
async fn plate_kunde_anlegen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    name: String,
    kurzzeichen: String,
) -> Result<String, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.kunde_anlegen(&zugang, &name, &kurzzeichen)).await
}

/// Projekt-Einstellungen ändern (Zahnrad). Nur erlaubte Felder, Kurzname nie.
#[tauri::command]
async fn plate_projekt_aendern(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    id: String,
    felder: serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.projekt_aendern(&zugang, &id, &felder)).await
}

/// „Zu klären“: einen Clip im Nachhinein einem Take oder nur einem Drehort zuordnen. Geschrieben wird in die
/// Zusammenfassung der Karte auf jedem Ziel (`04_BERICHTE/*_ingest.json`), nie in den Kartenordner (ASC MHL bleibt).
#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri-Befehl: die Argumente kommen einzeln aus der Oberfläche
async fn clip_zuordnen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: Option<plate::Zugang>,
    dateien: Vec<PathBuf>,
    clip: String,
    take_id: Option<String>,
    dreh_id: Option<String>,
    clipdatei: Option<PathBuf>,
    take_hat_clip: Option<bool>,
    aufnehmen: Option<String>,
) -> Result<(), String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        if let Some(pfad) = &aufnehmen {
            aufnehmen_ueberall(&p, zugang.as_ref(), &dateien, &clip, pfad, clipdatei.as_deref())?;
        }
        zuordnen_ueberall(&p, zugang.as_ref(), &dateien, &clip, take_id.as_deref(), dreh_id.as_deref())?;
        // Den Clip auch am Take eintragen, wenn der Take noch keinen bestätigten Clip hat (Marlon, 16.10.2026).
        if let (Some(z), Some(t), Some(d), Some(false)) = (&zugang, &take_id, &clipdatei, take_hat_clip) {
            let angaben = ingest_kern::clip::lesen(d).ok();
            if let Some(a) =
                take_aus_clip::clip_am_take(t, &clip, angaben.as_ref(), chrono::Utc::now(), plate::ulid_aehnlich())
            {
                p.take_aendern(z, a).map_err(|e| format!("Zugeordnet, aber {e}"))?;
            }
        }
        Ok(())
    })
    .await
}

/// „Zu klären“: einen Take wiederherstellen, den der Plate Assistant automatisch entfernt hat, und ihm den Clip zuordnen
/// (Systemkarte 499a1fc; Marlon bestätigt von Hand). Nur wenn der Clip die ID dieses Takes trägt (QR, Info 1 oder seine
/// Zuordnung) und der Take wirklich automatisch entfernt ist (gelöscht, ohne Clipnamen); die Sperre in `plate.rs`
/// lässt `geloescht = false` nur zusammen mit dem Clipnamen zu.
#[tauri::command]
async fn take_wiederherstellen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    dateien: Vec<PathBuf>,
    clip: String,
    take_id: String,
    dreh_id: String,
    clipdatei: Option<PathBuf>,
) -> Result<(), String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let id = format!("PA:{take_id}");
        let traegt = dateien.iter().filter_map(|d| ingest_kern::uebersicht::lesen_datei(d)).any(|z| {
            z.clips.iter().any(|c| {
                c.name.eq_ignore_ascii_case(&clip)
                    && (c.info1.as_deref() == Some(id.as_str())
                        || c.qr.contains(&id)
                        || c.take_id.as_deref() == Some(take_id.as_str()))
            })
        });
        // Zusammenfassungen vor 0.1.50 haben kein `info1`: die Take-ID aus dem Kopf der Clipdatei, wie `belege_nachholen`.
        let im_kopf = || {
            clipdatei
                .as_deref()
                .filter(|d| d.is_file())
                .and_then(|d| ingest_kern::kennung::schnell(d, 64 * 1024))
                .is_some_and(|k| k.text() == id)
        };
        if !traegt && !im_kopf() {
            return Err(format!("{clip} trägt die ID dieses Takes nicht; nichts geändert."));
        }
        p.take_wiederherstellen(&zugang, &take_id, &take_aus_clip::clip_name(&clip))?;
        zuordnen_ueberall(&p, Some(&zugang), &dateien, &clip, Some(&take_id), Some(&dreh_id))?;
        // Den Clip auch als `take.clip` eintragen, wie CAP nach dem Stopp.
        if let Some(d) = &clipdatei {
            let angaben = ingest_kern::clip::lesen(d).ok();
            if let Some(a) = take_aus_clip::clip_am_take(
                &take_id,
                &clip,
                angaben.as_ref(),
                chrono::Utc::now(),
                plate::ulid_aehnlich(),
            ) {
                p.take_aendern(&zugang, a).map_err(|e| format!("Wiederhergestellt und zugeordnet, aber {e}"))?;
            }
        }
        Ok(())
    })
    .await
}

/// Ergebnis von „Art ändern“: was in `02_PLATES` auf den verbundenen Zielen geschah.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArtGeaendert {
    /// Drehordner dieses Drehorts auf den verbundenen Zielen.
    drehordner: usize,
    /// Beiseitegelegte Plate-Ordner (Plate → On Location).
    beiseite: Vec<PathBuf>,
    fehler: Vec<String>,
}

/// „Art ändern“ an einem Take (Marlon, 17.10.2026: „die Takes im Nachhinein noch ändern … in Take, Clean Plate.
/// Teilweise macht man das falsch“; mit dem Plate Assistant abgestimmt): `take.art` im Plate Assistant, dann
/// `02_PLATES` des Drehorts auf allen verbundenen Zielen neu (`plate.json` nennt die Art je Take).
#[tauri::command]
#[allow(clippy::too_many_arguments)] // die Angaben der Oberfläche, flach wie bei den anderen Befehlen
async fn take_art_aendern(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    basis: Vec<PathBuf>,
    dreh_id: String,
    dreh: Dreh,
    take_id: String,
    art: String,
    studio: Option<bool>,
) -> Result<ArtGeaendert, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        if !plate::TAKE_ARTEN.contains(&art.as_str()) {
            return Err(format!("Unbekannte Art „{art}“"));
        }
        // Studio-Take der Stage (0032): nur die Art im Spiegel, die Stage holt sie zurück; kein 02_PLATES.
        if studio == Some(true) {
            p.art_aendern(&zugang, "studio_take", &take_id, &art)?;
            return Ok(ArtGeaendert { drehordner: 0, beiseite: vec![], fehler: vec![] });
        }
        p.art_aendern(&zugang, "take", &take_id, &art)?;
        let drehordner = plates::drehordner_ueberall(&basis, &dreh);
        let a = if drehordner.is_empty() {
            plates::Ablage::default()
        } else {
            plates::ablegen(&p, &zugang, &dreh_id, &drehordner)
        };
        Ok(ArtGeaendert { drehordner: drehordner.len(), beiseite: vec![], fehler: a.fehler })
    })
    .await
}

/// „Art ändern“ an einer Einstellung draussen: Plate ↔ On Location (Marlon, 17.10.2026: „… und das dann auch umkopiert
/// wird und überall nachgetragen wird“). `plate.art` im Plate Assistant, dann `02_PLATES` auf allen verbundenen Zielen:
/// On Location → Plate legt den Plate-Ordner mit Referenzfotos an; Plate → On Location legt ihn nach
/// `05_METADATEN/frueher/02_PLATES` (er enthält nur `plate.json` und Fotos, keine Clips; gelöscht wird nichts).
#[tauri::command]
async fn einstellung_art_aendern(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    basis: Vec<PathBuf>,
    dreh_id: String,
    dreh: Dreh,
    plate_id: String,
    art: String,
) -> Result<ArtGeaendert, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        if !plate::PLATE_ARTEN.contains(&art.as_str()) {
            return Err(format!("Unbekannte Art „{art}“"));
        }
        // Der Ordnername vor der Änderung (Slate und Name der Einstellung).
        let v = p.dreh_mit_plates(&zugang, &dreh_id)?;
        let name = v
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|d| d["plate"].as_array().into_iter().flatten())
            .find(|x| x["id"] == plate_id.as_str())
            .map(plates::plate_ordner)
            .ok_or("Einstellung nicht gefunden")?;
        p.art_aendern(&zugang, "plate", &plate_id, &art)?;
        let drehordner = plates::drehordner_ueberall(&basis, &dreh);
        if art == "location" {
            let zeit = chrono::Local::now().format("%Y-%m-%d_%H%M%S").to_string();
            let (beiseite, fehler) = plates::beiseitelegen(&drehordner, &name, &zeit);
            return Ok(ArtGeaendert { drehordner: drehordner.len(), beiseite, fehler });
        }
        let a = if drehordner.is_empty() {
            plates::Ablage::default()
        } else {
            plates::ablegen(&p, &zugang, &dreh_id, &drehordner)
        };
        Ok(ArtGeaendert { drehordner: drehordner.len(), beiseite: vec![], fehler: a.fehler })
    })
    .await
}

/// „Zu klären“: einen Take ohne Aufnahme weich löschen (Marlon, 16.10.2026; im Plate Assistant wiederherstellbar).
#[tauri::command]
async fn take_loeschen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    take_id: String,
) -> Result<(), String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        p.take_aendern(&zugang, take_aus_clip::take_loeschen(&take_id, chrono::Utc::now(), plate::ulid_aehnlich()))
    })
    .await
}

/// „Zu klären“: Take ohne Aufnahme bestätigen (Marlon, 17.10.2026: „Ich möchte immer alles behalten, es werden mir nie
/// Takes gelöscht“). Der Take bleibt im Plate Assistant; die Bestätigung steht mit Zeit und Rechner in jeder
/// Zusammenfassung der Karte (alle Kopien), so gilt sie auf Mac und Windows.
#[tauri::command]
async fn ohne_aufnahme_bestaetigen(app: AppHandle, dateien: Vec<PathBuf>, take_id: String) -> Result<(), String> {
    im_hintergrund(move || {
        let _vormerken = Nachher(|| vorgaenge_vormerken(&app, &[], &dateien));
        let zeit = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        let rechner = gethostname::gethostname().to_string_lossy().into_owned();
        let fehler: Vec<String> = dateien
            .iter()
            .filter_map(|d| {
                ingest_kern::uebersicht::ohne_aufnahme_bestaetigen(d, &take_id, &zeit, &rechner)
                    .err()
                    .map(|e| format!("{}: {e}", d.display()))
            })
            .collect();
        match (fehler.len(), dateien.len()) {
            (0, _) => Ok(()),
            (f, n) if f == n => Err(format!("Nicht gespeichert: {}", fehler.join("; "))),
            _ => Err(format!("Nicht überall gespeichert: {}", fehler.join("; "))),
        }
    })
    .await
}

/// „Zu klären“: eine Unstimmigkeit als „stimmt so“ bestätigen. Steht mit Zeit und Rechner in jeder Zusammenfassung der
/// Karte; ändert sich die Lage, erscheint sie wieder (anderer Schlüssel).
#[tauri::command]
async fn stimmt_so(app: AppHandle, dateien: Vec<PathBuf>, schluessel: String) -> Result<(), String> {
    im_hintergrund(move || {
        let _vormerken = Nachher(|| vorgaenge_vormerken(&app, &[], &dateien));
        let zeit = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        let rechner = gethostname::gethostname().to_string_lossy().into_owned();
        let fehler: Vec<String> = dateien
            .iter()
            .filter_map(|d| {
                ingest_kern::uebersicht::stimmt_so(d, &schluessel, &zeit, &rechner)
                    .err()
                    .map(|e| format!("{}: {e}", d.display()))
            })
            .collect();
        match (fehler.len(), dateien.len()) {
            (0, _) => Ok(()),
            (f, n) if f == n => Err(format!("Nicht gespeichert: {}", fehler.join("; "))),
            _ => Err(format!("Nicht überall gespeichert: {}", fehler.join("; "))),
        }
    })
    .await
}

/// Ergebnis des endgültigen Löschens auf allen Kopien.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClipGeloescht {
    /// Kopien, aus denen der Clip gelöscht wurde.
    kopien: usize,
    dateien: usize,
    bytes: u64,
    protokolle: Vec<PathBuf>,
}

/// „Zu klären“: einen Clip endgültig löschen, auf jeder Kopie (Marlon, 15.10.2026: „endgültig und komplett, nicht
/// wiederherstellbar“). Je Kopie siehe `ingest_kern::loeschen`: Dateien weg, neue ASC-MHL-Historie, Löschprotokoll in
/// `04_BERICHTE/`; dann aus der Zusammenfassung. Nie auf der Karte, nie während eines Kopiervorgangs. In der Datenbank
/// nur weich: `clip.geloescht = true` (Plate Assistant, 15.10.2026).
#[tauri::command]
async fn clip_loeschen(
    app: tauri::AppHandle,
    laufend: State<'_, Laufend>,
    plate: State<'_, Arc<plate::Plate>>,
    zugang: Option<plate::Zugang>,
    dateien: Vec<PathBuf>,
    clip: String,
) -> Result<ClipGeloescht, String> {
    // Ein Löschen zur Zeit (16.10.2026: zwei gleichzeitig auf derselben Kopie, siehe `ingest_kern::loeschen`).
    let belegt = belegen(&laufend, "gelöscht wird nichts")?;
    let version = app.package_info().version.to_string();
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let _belegt = belegt;
        let mut karte_id = None;
        let stamm = soll::ohne_endung(&clip).to_owned();
        // Derselbe Zeitpunkt für Generation und Protokoll: Daran erkennt das Protokoll, dass die Generation dazugehört.
        let jetzt = chrono::Utc::now();
        let angaben = mhl::Angaben { werkzeug: "Stage Ingest".into(), version, zeit: jetzt, nur_pruefen: false };
        let lokal = jetzt.with_timezone(&chrono::Local);
        let mut aus = ClipGeloescht { kopien: 0, dateien: 0, bytes: 0, protokolle: vec![] };
        let mut fehler: Vec<String> = Vec::new();
        let mut kopien: Vec<PathBuf> = Vec::new();
        // Nur eine Karte in einem Drehordner (auf allen Zielen): Eine gleichnamige Karte an einem anderen Drehtag ist
        // eine andere Karte, ihr gleichnamiger Clip bleibt (Prüfung 19.10.2026).
        let drehordner: std::collections::BTreeSet<String> = dateien
            .iter()
            .filter_map(|d| d.parent().and_then(Path::parent).and_then(Path::file_name))
            .map(|n| n.to_string_lossy().to_uppercase())
            .collect();
        if drehordner.len() > 1 {
            return Err(format!(
                "Die Zusammenfassungen liegen in verschiedenen Drehordnern ({}); gelöscht wird nur je Drehordner",
                drehordner.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
        for d in &dateien {
            let Some(z) = ingest_kern::uebersicht::lesen_datei(d) else {
                fehler.push(format!("{}: Zusammenfassung nicht lesbar", d.display()));
                continue;
            };
            let Some(drehordner) = d.parent().and_then(Path::parent) else { continue };
            let kartenordner = drehordner.join(struktur::KAMERA).join(struktur::ordnername(&z.karte));
            kopien.push(kartenordner.clone());
            match ingest_kern::loeschen::clip_endgueltig(&kartenordner, &stamm, &angaben, lokal) {
                Ok(g) => {
                    if !g.dateien.is_empty() {
                        aus.kopien += 1;
                        aus.dateien += g.dateien.len();
                        aus.bytes += g.dateien.iter().map(|f| f.groesse).sum::<u64>();
                    }
                    aus.protokolle.extend(g.protokoll);
                    if let Some(f) = g.fehler {
                        fehler.push(format!("{}: {f}", kartenordner.display()));
                    }
                }
                Err(e) => {
                    fehler.push(format!("{}: {e}", kartenordner.display()));
                    continue;
                }
            }
            match ingest_kern::uebersicht::clip_entfernen(d, &clip) {
                Ok(id) => karte_id = karte_id.or(id),
                Err(e) => fehler.push(format!("{}: {e}", d.display())),
            }
        }
        vorgaenge_vormerken(&app, &kopien, &[]);
        // In der gemeinsamen Datenbank nur weich löschen (der Plate Assistant blendet ihn dann aus).
        if let (Some(z), Some(kid)) = (&zugang, &karte_id) {
            match karte_db::loeschen_aenderung(kid, &clip, chrono::Utc::now(), plate::ulid_aehnlich()) {
                Some(a) => match p.karte_schreiben(z, vec![a]) {
                    Ok(abgelehnt) if abgelehnt.is_empty() => {}
                    Ok(abgelehnt) => fehler.push(format!("Datenbank: {}", abgelehnt.join("; "))),
                    Err(e) => fehler.push(format!("Datenbank: {e}")),
                },
                None => fehler.push(format!("Datenbank: Clipname {clip} nicht verwendbar")),
            }
        }
        if fehler.is_empty() {
            Ok(aus)
        } else {
            Err(format!("Nicht überall gelöscht: {}", fehler.join("; ")))
        }
    })
    .await
}

/// Take je Clip (Name ohne Endung) aus dem Abgleich, mit der Art der Zuordnung (`clip.zuordnung`). Eigene Funktion,
/// damit die Simulation (`simulation.rs`) genau diesen Weg prüft.
pub(crate) fn take_je_clip(a: &Abgleich) -> std::collections::HashMap<String, (String, &'static str)> {
    let mut take_von = std::collections::HashMap::new();
    for (s, p) in &a.gefunden {
        take_von.insert(soll::ohne_endung(p).to_owned(), (s.take_id.clone(), "clipname"));
    }
    for (s, p) in &a.ueber_qr {
        // `qr` ist seit Migration 0029 erlaubt (live 14.10.2026, von aussen bestätigt).
        take_von.insert(soll::ohne_endung(p).to_owned(), (s.take_id.clone(), "qr"));
    }
    for (s, p) in &a.ueber_kennung {
        take_von.insert(soll::ohne_endung(p).to_owned(), (s.take_id.clone(), "info1"));
    }
    for (s, p) in &a.ueber_timecode {
        take_von.insert(soll::ohne_endung(p).to_owned(), (s.take_id.clone(), "timecode"));
    }
    for (s, p) in &a.ueber_zeitfenster {
        take_von.insert(soll::ohne_endung(p).to_owned(), (s.take_id.clone(), "zeitfenster"));
    }
    take_von
}

/// Einträge der Zusammenfassung (`*_ingest.json`) aus den Clips und ihrer Zuordnung.
pub(crate) fn clip_eintraege(
    clips: &[ClipZeile],
    take_von: &std::collections::HashMap<String, (String, &'static str)>,
    soll: &[SollClip],
    abweichend: &std::collections::HashMap<String, Vec<String>>,
) -> Vec<ingest_kern::uebersicht::ClipEintrag> {
    clips
        .iter()
        .map(|c| {
            let name = soll::ohne_endung(&c.pfad).to_owned();
            let (take, art) = take_von.get(&name).cloned().unwrap_or_default();
            let studio = soll.iter().any(|s| s.quelle == "studio" && !take.is_empty() && s.take_id == take);
            ingest_kern::uebersicht::ClipEintrag {
                start_tc: c.angaben.as_ref().and_then(|a| a.start_tc.clone()),
                end_tc: c.angaben.as_ref().and_then(|a| a.end_tc.clone()),
                take_id: Some(take).filter(|t| !t.is_empty()),
                zuordnung: art.to_string(),
                pfad: c.pfad.clone(),
                abweichungen: abweichend.get(&name).cloned().unwrap_or_default(),
                dreh_id: None, // nur von Hand gesetzt; sonst stünde der Clip nicht mehr unter „Zu klären“
                studio,
                ohne_pruefung: false,
                info1: c.kennung.clone(),
                qr: c.qr.clone(),
                fps: c.angaben.as_ref().and_then(|a| a.fps),
                name,
            }
        })
        .collect()
}

/// Clip aus einem abgebrochenen Einlesen aufnehmen (Marlon, 17.10.2026): in jede Zusammenfassung mit Vermerk
/// `ohne_pruefung` und, wenn die Karte in der Datenbank steht, als Zeile `clip`. Danach wird wie sonst zugeordnet.
fn aufnehmen_ueberall(
    p: &plate::Plate,
    zugang: Option<&plate::Zugang>,
    dateien: &[PathBuf],
    clip: &str,
    pfad: &str,
    clipdatei: Option<&Path>,
) -> Result<(), String> {
    let angaben = clipdatei.and_then(|d| ingest_kern::clip::lesen(d).ok());
    let eintrag = ingest_kern::uebersicht::ClipEintrag {
        name: soll::ohne_endung(clip).to_owned(),
        pfad: pfad.to_owned(),
        start_tc: angaben.as_ref().and_then(|a| a.start_tc.clone()),
        end_tc: angaben.as_ref().and_then(|a| a.end_tc.clone()),
        take_id: None,
        zuordnung: String::new(),
        dreh_id: None,
        abweichungen: vec![],
        studio: false,
        ohne_pruefung: true,
        info1: None,
        qr: vec![],
        fps: angaben.as_ref().and_then(|a| a.fps),
    };
    let mut karte = None;
    for d in dateien {
        let (kid, projekt) =
            ingest_kern::uebersicht::aufnehmen(d, eintrag.clone()).map_err(|e| format!("{}: {e}", d.display()))?;
        karte = karte.or(kid.map(|k| (k, projekt)));
    }
    if let (Some(z), Some((kid, projekt))) = (zugang, karte) {
        let projekt_id = projekt
            .get("Kurzname")
            .map(|k| format!("projekt-{}", k.to_lowercase()))
            .ok_or("Projekt der Karte unbekannt (Kurzname fehlt in der Zusammenfassung)")?;
        if let Some(a) = karte_db::clip_anlegen_aenderung(
            &projekt_id,
            &kid,
            clip,
            eintrag.start_tc.as_deref(),
            eintrag.end_tc.as_deref(),
            angaben.as_ref().and_then(|a| a.fps),
            chrono::Utc::now(),
            plate::ulid_aehnlich(),
        ) {
            let abgelehnt = p.karte_schreiben(z, vec![a])?;
            if !abgelehnt.is_empty() {
                return Err(format!("Datenbank: {}", abgelehnt.join("; ")));
            }
        }
    }
    Ok(())
}

/// Clip in allen Zusammenfassungen und (falls die Karte dort steht) in der Datenbank umhängen.
fn zuordnen_ueberall(
    p: &plate::Plate,
    zugang: Option<&plate::Zugang>,
    dateien: &[PathBuf],
    clip: &str,
    take_id: Option<&str>,
    dreh_id: Option<&str>,
) -> Result<(), String> {
    let mut karte_id = None;
    let mut fehler: Vec<String> = Vec::new();
    for d in dateien {
        match ingest_kern::uebersicht::zuordnen(d, clip, take_id, dreh_id) {
            Ok(id) => karte_id = karte_id.or(id),
            Err(e) => fehler.push(format!("{}: {e}", d.display())),
        }
    }
    // Steht die Karte in der gemeinsamen Datenbank, dort ebenfalls umhängen (Plate Assistant und Stage lesen das).
    if let (Some(z), Some(kid)) = (zugang, &karte_id) {
        match karte_db::zuordnung_aenderungen(kid, clip, take_id, dreh_id, chrono::Utc::now(), plate::ulid_aehnlich) {
            Some(a) => match p.karte_schreiben(z, a) {
                Ok(abgelehnt) if abgelehnt.is_empty() => {}
                Ok(abgelehnt) => fehler.push(format!("Datenbank: {}", abgelehnt.join("; "))),
                Err(e) => fehler.push(format!("Datenbank: {e}")),
            },
            None => fehler.push(format!("Datenbank: Clipname {clip} nicht verwendbar")),
        }
    }
    if fehler.is_empty() {
        Ok(())
    } else {
        Err(format!("Nicht überall gespeichert: {}", fehler.join("; ")))
    }
}

/// „Zu klären“: aus dem Clip einen neuen Take an der gewählten Plate anlegen und den Clip ihm zuordnen (siehe
/// `take_aus_clip`). Gibt die ID des neuen Takes zurück.
#[tauri::command]
async fn take_aus_clip(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    anfrage: take_aus_clip::Anfrage,
) -> Result<String, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let a = anfrage;
        // CSV von ART CMD: `<Dreh>/05_METADATEN/<Clip>.csv` (Kartenordner = Ordner unter 01_KAMERA).
        let kartenordner = a
            .clipdatei
            .ancestors()
            .find(|o| o.parent().and_then(|e| e.file_name()).is_some_and(|n| n == struktur::KAMERA))
            .map(Path::to_path_buf);
        let stamm = soll::ohne_endung(&a.clip).to_owned();
        let csv = kartenordner
            .as_ref()
            .map(|k| struktur::metadatenordner(k).join(format!("{stamm}.csv")))
            .filter(|c| c.is_file());
        let werte = technik::lesen(&technik::Anfrage { datei: a.clipdatei.clone(), csv: csv.clone() });
        // Am Take gerundet wie die Regel in `aus_clip` (sonst gleicht der nächste Abgleich es gleich wieder an).
        let aus_clip = csv
            .and_then(|c| std::fs::read_to_string(c).ok())
            .and_then(|t| artcmd::auswerten(&t).ok())
            .and_then(|b| b.aus_clip())
            .and_then(|x| serde_json::to_value(x).ok())
            .and_then(|x| aus_clip::gerundet(&x));
        let angaben = ingest_kern::clip::lesen(&a.clipdatei).ok();
        // Frisch direkt vor dem Schreiben (Plate Assistant: keine Eindeutigkeit der Nummer auf dem Server).
        if let Some(pfad) = &a.aufnehmen {
            aufnehmen_ueberall(&p, Some(&zugang), &a.dateien, &a.clip, pfad, Some(&a.clipdatei))?;
        }
        let nummer = p.naechste_take_nummer(&zugang, &a.plate_id)?;
        let take_id = plate::ulid_aehnlich();
        let aenderung = take_aus_clip::take_aenderung(
            &a,
            &take_id,
            nummer,
            angaben.as_ref(),
            &werte,
            aus_clip,
            chrono::Utc::now(),
            plate::ulid_aehnlich(),
        );
        p.take_anlegen(&zugang, aenderung)?;
        zuordnen_ueberall(&p, Some(&zugang), &a.dateien, &a.clip, Some(&take_id), Some(&a.dreh_id))?;
        Ok(take_id)
    })
    .await
}

/// „Zu klären“: aus dem Clip einen Studio-Take der Stage anlegen (0032/0033; ENTSCHEIDUNGEN 19.10.2026) und den Clip
/// ihm zuordnen (`clip.studio_take_id`). Nummer = höchste in der Einstellung + 1; die Stage übernimmt den Take und
/// nummeriert bei Kollision neu. Gibt die ID des neuen Takes zurück.
#[tauri::command]
async fn studio_take_aus_clip(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    anfrage: take_aus_clip::StudioAnfrage,
) -> Result<String, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let a = anfrage;
        let kartenordner = a
            .clipdatei
            .ancestors()
            .find(|o| o.parent().and_then(|e| e.file_name()).is_some_and(|n| n == struktur::KAMERA))
            .map(Path::to_path_buf);
        let stamm = soll::ohne_endung(&a.clip).to_owned();
        let csv = kartenordner
            .as_ref()
            .map(|k| struktur::metadatenordner(k).join(format!("{stamm}.csv")))
            .filter(|c| c.is_file());
        let werte = technik::lesen(&technik::Anfrage { datei: a.clipdatei.clone(), csv });
        let angaben = ingest_kern::clip::lesen(&a.clipdatei).ok();
        if let Some(pfad) = &a.aufnehmen {
            aufnehmen_ueberall(&p, Some(&zugang), &a.dateien, &a.clip, pfad, Some(&a.clipdatei))?;
        }
        let nummer = p.naechste_studio_nummer(&zugang, &a.einstellung_id)?;
        let take_id = plate::ulid_aehnlich();
        let aenderung = take_aus_clip::studio_take_aenderung(
            &a,
            &take_id,
            nummer,
            angaben.as_ref(),
            &werte,
            chrono::Utc::now(),
            plate::ulid_aehnlich(),
        );
        p.take_anlegen(&zugang, aenderung)?;
        // Zusammenfassungen wie bei einem Take des Plate Assistant (`takeId`), in der Datenbank `studio_take_id`.
        let mut karte_id = None;
        let mut fehler: Vec<String> = Vec::new();
        for d in &a.dateien {
            match ingest_kern::uebersicht::zuordnen(d, &a.clip, Some(&take_id), Some(&a.dreh_id)) {
                Ok(id) => karte_id = karte_id.or(id),
                Err(e) => fehler.push(format!("{}: {e}", d.display())),
            }
        }
        if let Some(kid) = &karte_id {
            match karte_db::zuordnung_aenderungen_studio(
                kid,
                &a.clip,
                &take_id,
                Some(&a.dreh_id),
                chrono::Utc::now(),
                plate::ulid_aehnlich,
            ) {
                Some(x) => match p.karte_schreiben(&zugang, x) {
                    Ok(abgelehnt) if abgelehnt.is_empty() => {}
                    Ok(abgelehnt) => fehler.push(format!("Datenbank: {}", abgelehnt.join("; "))),
                    Err(e) => fehler.push(format!("Datenbank: {e}")),
                },
                None => fehler.push(format!("Datenbank: Clipname {} nicht verwendbar", a.clip)),
            }
        }
        if fehler.is_empty() {
            Ok(take_id)
        } else {
            Err(format!("Take angelegt, Zuordnung nicht überall gespeichert: {}", fehler.join("; ")))
        }
    })
    .await
}

/// Einen vom Ingest angelegten Studio-Take wieder weich löschen (nur `herkunft` „ingest“, der Server prüft es); sein
/// Clip wird gelöst und steht wieder unter „Zu klären“.
#[tauri::command]
async fn studio_take_loeschen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    take_id: String,
    clip: Option<String>,
    dateien: Vec<PathBuf>,
) -> Result<(), String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let a = serde_json::json!({ "id": plate::ulid_aehnlich(), "tabelle": "studio_take", "datensatz": take_id,
                                    "feld": "geloescht", "wert": true, "zeit": chrono::Utc::now().timestamp_micros() });
        p.take_aendern(&zugang, a)?;
        let Some(clip) = clip.filter(|c| !c.is_empty()) else { return Ok(()) };
        let mut karte_id = None;
        let mut fehler: Vec<String> = Vec::new();
        for d in &dateien {
            match ingest_kern::uebersicht::zuordnen(d, &clip, None, None) {
                Ok(id) => karte_id = karte_id.or(id),
                Err(e) => fehler.push(format!("{}: {e}", d.display())),
            }
        }
        if let Some(kid) = &karte_id {
            if let Some(x) = karte_db::zuordnung_loesen(kid, &clip, chrono::Utc::now(), plate::ulid_aehnlich) {
                match p.karte_schreiben(&zugang, x) {
                    Ok(abgelehnt) if abgelehnt.is_empty() => {}
                    Ok(abgelehnt) => fehler.push(format!("Datenbank: {}", abgelehnt.join("; "))),
                    Err(e) => fehler.push(format!("Datenbank: {e}")),
                }
            }
        }
        if fehler.is_empty() {
            Ok(())
        } else {
            Err(format!("Take gelöscht, Zuordnung nicht überall gelöst: {}", fehler.join("; ")))
        }
    })
    .await
}

/// Vorschaubild eines Fotos oder HDRI aus dem Plate Assistant, verkleinert auf `breite` Pixel, als data-URL.
/// Zwischengespeichert im Cache der App (Bilder ändern sich unter demselben Pfad nicht).
#[tauri::command]
async fn bild_vorschau(
    app: AppHandle,
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    bucket: String,
    pfad: String,
    breite: u32,
) -> Result<String, String> {
    use base64::Engine;
    let p = Arc::clone(&plate);
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("vorschau");
    im_hintergrund(move || {
        let name: String = format!("{bucket}_{pfad}_{breite}")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let datei = cache.join(format!("{name}.jpg"));
        let jpg = match std::fs::read(&datei) {
            Ok(b) => b,
            Err(_) => {
                let roh = p.bild_laden(&zugang, &bucket, &pfad)?;
                let b = vorschau_jpg(&roh, breite)?;
                let _ = std::fs::create_dir_all(&cache).and_then(|_| std::fs::write(&datei, &b)); // nur Cache
                b
            }
        };
        Ok(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpg)))
    })
    .await
}

/// Verkleinert ein Bild (JPEG) auf höchstens `breite` Pixel Breite; kleinere bleiben, wie sie sind.
fn vorschau_jpg(roh: &[u8], breite: u32) -> Result<Vec<u8>, String> {
    let bild = image::load_from_memory(roh).map_err(|e| format!("Bild nicht lesbar: {e}"))?;
    let bild =
        if bild.width() > breite { bild.resize(breite, u32::MAX, image::imageops::FilterType::Triangle) } else { bild };
    let mut aus = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut aus, 82)
        .encode_image(&bild.to_rgb8())
        .map_err(|e| e.to_string())?;
    Ok(aus.into_inner())
}

/// Zustand jedes Zielordners für die Oberfläche: neu, frühere vollständige Kopie oder abweichend.
#[tauri::command]
async fn ziele_stand(quelle: PathBuf, ziele: Vec<PathBuf>) -> Result<Vec<ingest_kern::zielstand::Stand>, String> {
    im_hintergrund(move || Ok(ziele.iter().map(|z| ingest_kern::zielstand::bestimmen(&quelle, z)).collect())).await
}

/// Vor dem Kopieren: Clips der Karte den Drehorten des Projekts zuordnen (Ordner = Drehort mit den meisten Clips).
#[tauri::command]
async fn einlesen_vorschau(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    projekt: plate::Projekt,
    quelle: PathBuf,
) -> Result<zuordnung::Vorschau, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || {
        let karte = ingest_kern::laufwerke::clips_auf_karte(&quelle);
        let mut drehs = p.projekt_drehs(&zugang, &projekt)?;
        // Auch die Studio-Takes der Stage (`studio_take` mit Clipnamen von CAP), sonst passt im Studio kein Clip zu
        // einem Take und die Karte landet in OHNE_DREHORT (Marlon, 12.11.2026, Amira-Karte A006R56E).
        if let Ok(studio) = p.studio(&zugang, &projekt.id) {
            projekt::studio_einhaengen(&mut drehs, &studio);
        }
        Ok(zuordnung::vorschau(&drehs, &karte.namen, karte.erste, chrono::Utc::now()))
    })
    .await
}

/// Ein Take ohne Mittelbild, dessen Clip erreichbar ist.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OhneMittelbild {
    take_id: String,
    plate_id: String,
    dreh_id: String,
    /// Studio-Take der Stage (0032): Foto mit `studio_take_id`.
    #[serde(default)]
    studio: bool,
    datei: PathBuf,
    klappe: Option<String>,
}

/// Mittelbilder nachholen (Marlon, 17.10.2026): für sichere Takes ohne Mittelbild, z. B. in „Zu klären“ zugeordnet oder
/// vor 0.1.41 eingelesen. Im Hintergrund, eines nach dem anderen, je Take höchstens eines (Prüfung in der Datenbank).
#[tauri::command]
fn mittelbilder_nachholen(
    app: AppHandle,
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    art_cmd: PathBuf,
    takes: Vec<OhneMittelbild>,
) -> Result<(), String> {
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    let auftraege = takes
        .into_iter()
        .filter(|t| t.datei.is_file())
        .map(|t| {
            let klappe = t.klappe.and_then(|k| chrono::DateTime::parse_from_rfc3339(&k).ok()).map(|k| k.to_utc());
            mittelbild::auftrag(t.take_id, t.plate_id, t.dreh_id, t.studio, t.datei, klappe)
        })
        .collect();
    mittelbild::im_hintergrund(Some((Arc::clone(&plate), zugang)), art_cmd, cache, vec![], auftraege);
    Ok(())
}

/// Ein Take ohne Mittelbild neben den Metadaten: derselbe Clip auf allen erreichbaren Kopien.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OhneMittelbildDatei {
    kopien: Vec<PathBuf>,
}

/// Mittelbilder neben die Metadaten nachholen (`05_METADATEN/<Clip>.jpg`; Marlon, 19.10.2026: auch Studio-Takes), für
/// Takes mit erreichbarem Clip ohne Bild; gerendert wird aus der ersten erreichbaren Kopie. Gibt die Zahl der neuen
/// Bilder zurück, wenn alle fertig sind (die Projektseite lädt dann neu).
#[tauri::command]
async fn mittelbilder_ablegen(
    app: AppHandle,
    art_cmd: PathBuf,
    takes: Vec<OhneMittelbildDatei>,
) -> Result<usize, String> {
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    let auftraege: Vec<mittelbild::DateiAuftrag> = takes
        .into_iter()
        .filter_map(|t| {
            let datei = t.kopien.iter().find(|k| k.exists())?.clone();
            Some(mittelbild::DateiAuftrag { datei, kopien: t.kopien })
        })
        .collect();
    im_hintergrund(move || Ok(mittelbild::dateien_ablegen(&art_cmd, &cache, &auftraege))).await
}

/// Ein Bild von der Platte als JPEG-Daten-URL (Mittelbild neben den Metadaten), höchstens 8 MB.
#[tauri::command]
async fn bild_datei(pfad: PathBuf) -> Result<String, String> {
    use base64::Engine;
    im_hintergrund(move || {
        let m = std::fs::metadata(&pfad).map_err(|e| e.to_string())?;
        if m.len() > 8 * 1024 * 1024 {
            return Err("Bild zu gross".into());
        }
        let b = std::fs::read(&pfad).map_err(|e| e.to_string())?;
        Ok(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(b)))
    })
    .await
}

/// Projektübersicht: Plan aus dem Plate Assistant und eingelesene Karten auf den Zielordnern.
#[tauri::command]
async fn projekt_uebersicht(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: Option<plate::Zugang>,
    projekt: plate::Projekt,
    basis: Vec<PathBuf>,
) -> Result<projekt::Uebersicht, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || Ok(projekt::laden(&p, zugang.as_ref(), projekt, &basis))).await
}

/// ART CMD bei ARRI laden und in den Datenordner der App entpacken; gibt den Pfad zum Programm zurück.
#[tauri::command]
async fn artcmd_laden(app: AppHandle) -> Result<PathBuf, String> {
    let ordner = app.path().app_data_dir().map_err(|e| e.to_string())?;
    im_hintergrund(move || artcmd_laden::laden(&ordner)).await
}

/// Ist der ARRI Reference Tool Viewer installiert (für MXF/ARRIRAW)?
#[tauri::command]
fn art_viewer() -> Option<PathBuf> {
    artcmd_laden::viewer()
}

/// Öffnet einen Clip im ARRI Reference Tool Viewer.
#[tauri::command]
async fn im_art_viewer(datei: PathBuf) -> Result<(), String> {
    im_hintergrund(move || artcmd_laden::im_viewer(&datei)).await
}

/// Öffnet einen ARRIRAW-Clip zum Abspielen in der App (siehe `arri_abspielen`).
#[tauri::command]
async fn arriraw_oeffnen(app: AppHandle, datei: PathBuf) -> Result<arri_abspielen::Geoeffnet, String> {
    im_hintergrund(move || arri_abspielen::oeffnen(&app.state::<arri_abspielen::Offen>(), datei)).await
}

/// Lädt den ART Viewer bei ARRI und startet dessen Installer.
#[tauri::command]
async fn art_viewer_installieren(app: AppHandle) -> Result<(), String> {
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    im_hintergrund(move || artcmd_laden::viewer_installieren(&cache)).await
}

/// Vorschaubilder eines Clips (erstes, mittleres, letztes Bild) als JPEG-Daten-URLs, im Zwischenspeicher gemerkt.
#[tauri::command]
async fn clip_vorschaubilder(app: AppHandle, datei: PathBuf, art_cmd: Option<PathBuf>) -> Result<Vec<String>, String> {
    use base64::Engine;
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    let art = art_cmd.filter(|p| !p.as_os_str().is_empty());
    im_hintergrund(move || {
        vorschaubilder::erzeugen(&datei, art.as_deref(), &cache)?
            .iter()
            .map(|p| {
                let b = std::fs::read(p).map_err(|e| e.to_string())?;
                Ok(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(b)))
            })
            .collect()
    })
    .await
}

/// Mittleres Bild eines Clips als JPEG-Daten-URL (Symbolansicht im Protokoll), im Zwischenspeicher gemerkt.
#[tauri::command]
async fn clip_mittelbild(app: AppHandle, datei: PathBuf, art_cmd: Option<PathBuf>) -> Result<String, String> {
    use base64::Engine;
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    let art = art_cmd.filter(|p| !p.as_os_str().is_empty());
    im_hintergrund(move || {
        let p = vorschaubilder::mittelbild(&datei, art.as_deref(), &cache)?;
        let b = std::fs::read(p).map_err(|e| e.to_string())?;
        Ok(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(b)))
    })
    .await
}

/// Einen Clip exportieren (ProRes MOV, MP4, EXR; siehe `export`). Immer nur ein Export zugleich.
#[tauri::command]
async fn clip_exportieren(
    app: AppHandle,
    auftrag: export::Auftrag,
    art_cmd: Option<PathBuf>,
) -> Result<export::Ergebnis, String> {
    let art = art_cmd
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("Export braucht ARRI ART CMD (Einrichtung → ARRI-Werkzeuge, gratis bei ARRI).")?;
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    static EINER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    im_hintergrund(move || {
        let _sperre = EINER.lock().unwrap_or_else(|e| e.into_inner());
        export::ausfuehren(&auftrag, &art, &cache)
    })
    .await
}

/// Vorgeschlagener Zielordner eines Exports (für die Anzeige im Dialog).
#[tauri::command]
fn export_zielordner(auftrag: export::Auftrag) -> PathBuf {
    export::zielordner(&auftrag)
}

/// Gewählten Zielordner prüfen: Hauptordner einer Ablage, darin, darüber oder neu (siehe `ingest_kern::ablage`).
#[tauri::command]
async fn ablage_pruefen(pfad: PathBuf) -> ingest_kern::ablage::Pruefung {
    tauri::async_runtime::spawn_blocking(move || ingest_kern::ablage::pruefen(&pfad))
        .await
        .unwrap_or(ingest_kern::ablage::Pruefung::Neu)
}

/// Vor dem Einlesen: Merkdatei der Ablage anlegen, falls sie fehlt.
#[tauri::command]
async fn ablage_sicherstellen(pfad: PathBuf, quelle: Option<PathBuf>) -> Result<ingest_kern::ablage::Ablage, String> {
    im_hintergrund(move || {
        // Nie auf die Karte (Prüfung 19.10.2026): weder auf die Quelle noch auf ein als Karte erkanntes Laufwerk.
        ingest_kern::ablage::nie_auf_der_karte(&pfad, quelle.as_deref())?;
        ingest_kern::ablage::sicherstellen(&pfad, plate::ulid_aehnlich).map_err(|e| e.to_string())
    })
    .await
}

/// MOV/MP4 (iPhone, Fotoapparat) im Player der App abspielen: gibt genau diese Datei für das Fenster frei
/// (Asset-Protokoll, sonst ist nichts freigegeben). MXF/ARRIRAW öffnet der ART Viewer (Marlon, 14.10.2026: keine
/// Vorschau-Dateien, „lieber mit dem ARRI Reference Tool öffnen“).
#[tauri::command]
fn clip_freigeben(app: AppHandle, datei: PathBuf) -> Result<(), String> {
    if !datei.is_file() {
        return Err(format!("Clip nicht erreichbar: {}", datei.display()));
    }
    app.asset_protocol_scope().allow_file(&datei).map_err(|e| e.to_string())
}

/// Technische Werte der Clips für die Spalten der Take-Tabellen (aus der Kopie, nur der Kopf; siehe `technik`).
#[tauri::command]
async fn take_technik(
    app: AppHandle,
    anfragen: Vec<technik::Anfrage>,
    art_cmd: Option<PathBuf>,
) -> Result<Vec<std::collections::BTreeMap<String, String>>, String> {
    // Ohne CSV vom Einlesen ruft der Ingest ART CMD selbst auf; die CSV landet im Zwischenspeicher, nie auf der Kopie.
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("artcmd");
    let art = art_cmd.filter(|p| !p.as_os_str().is_empty());
    im_hintergrund(move || Ok(anfragen.iter().map(|a| technik::lesen_mit(a, art.as_deref(), &cache)).collect())).await
}

/// Aktives Filmprojekt der Stage (für den Vorschlag im Studio), `None` ohne.
#[tauri::command]
async fn stage_projekt(adresse: String) -> Result<Option<serde_json::Value>, String> {
    im_hintergrund(move || stage::aktives_projekt(&adresse)).await
}

/// Kurzname-Vorschlag nach der gemeinsamen Regel (für das Formular „Neues Projekt“).
#[tauri::command]
fn kurzname_vorschlag(name: String, laenge: Option<usize>) -> Option<String> {
    struktur::kurzname_vorschlag_bis(&name, laenge.unwrap_or(32))
}

/// Vergebene Drehort-Kurznamen eines Projekts, einschliesslich gelöschter Drehorte.
#[tauri::command]
async fn plate_drehort_kurznamen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    projekt_id: String,
) -> Result<Vec<String>, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.drehort_kurznamen(&zugang, &projekt_id)).await
}

/// Drehort anlegen (ab Migration 0017; Systemkarte 64185e7/4f197ed).
#[tauri::command]
async fn plate_drehort_anlegen(
    plate: State<'_, Arc<plate::Plate>>,
    zugang: plate::Zugang,
    projekt: plate::Projekt,
    name: String,
    kurzname: String,
    datum: String,
) -> Result<String, String> {
    let p = Arc::clone(&plate);
    im_hintergrund(move || p.drehort_anlegen(&zugang, &projekt, &name, &kurzname, &datum)).await
}

/// Kartenziele zu den gewählten Zielordnern: mit Drehstruktur `<Ziel>/<KURZNAME>/<Datum>_<Dreh>/01_KAMERA/<Karte>`,
/// sonst `<Ziel>/<Karte>`. Der Kartenname ist bei einer Windows-Laufwerkswurzel der Volume-Name.
#[tauri::command]
fn kartenziele(quelle: PathBuf, basis: Vec<PathBuf>, dreh: Option<Dreh>) -> Vec<PathBuf> {
    let karte = geraet::kartenname(&quelle);
    basis
        .iter()
        .map(|b| match &dreh {
            Some(d) => struktur::kartenziel(b, d, &karte),
            None => b.join(struktur::ordnername(&karte)),
        })
        .collect()
}

/// Bricht auf ausdrücklichen Wunsch ab. Nie automatisch, auch nicht für ein Update.
#[tauri::command]
fn abbrechen(laufend: State<'_, Laufend>) {
    laufend.abbruch.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn laeuft(laufend: State<'_, Laufend>) -> bool {
    laufend.aktiv.load(Ordering::SeqCst)
}

/// Was hinter einem Zielordner steckt: Gerät (für „unabhängige Kopie?“) und Platz. Für die Anzeige vor dem Start;
/// entschieden wird erst nach der Kopie, mit denselben Kennungen.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ZielGeraet {
    pfad: PathBuf,
    kennung: Option<Kennung>,
    gesamt: Option<u64>,
    frei: Option<u64>,
    fehler: Option<String>,
}

#[tauri::command]
async fn ziel_geraete(basis: Vec<PathBuf>) -> Vec<ZielGeraet> {
    tauri::async_runtime::spawn_blocking(move || {
        basis
            .into_iter()
            .map(|pfad| {
                if !pfad.exists() {
                    return ZielGeraet {
                        pfad,
                        kennung: None,
                        gesamt: None,
                        frei: None,
                        fehler: Some("nicht eingesteckt".into()),
                    };
                }
                let (gesamt, frei) =
                    ingest_kern::laufwerke::platz(&pfad).map_or((None, None), |(g, f)| (Some(g), Some(f)));
                match geraet::kennung_schnell(&pfad) {
                    Ok(k) => ZielGeraet { pfad, kennung: Some(k), gesamt, frei, fehler: None },
                    Err(e) => ZielGeraet { pfad, kennung: None, gesamt, frei, fehler: Some(e.to_string()) },
                }
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Eingesteckte Laufwerke mit erkannten Karten. Die Oberfläche fragt alle paar Sekunden; Erkennen heisst nur anbieten.
#[tauri::command]
async fn laufwerke() -> Vec<ingest_kern::laufwerke::Laufwerk> {
    tauri::async_runtime::spawn_blocking(ingest_kern::laufwerke::auflisten).await.unwrap_or_default()
}

/// Karte auswerfen. Nie während eines Kopiervorgangs: dann könnte es die Karte oder ein Ziel treffen. Mit
/// `fingerabdruck` (der eingelesenen Karte) nur, wenn unter dem Pfad noch dieselbe Karte steckt: Zwei Karten gleichen
/// Namens im selben Leser sähen sonst gleich aus, und die zweite würde ausgeworfen und formatiert (Prüfung 19.10.2026).
#[tauri::command]
async fn auswerfen(pfad: PathBuf, fingerabdruck: Option<String>, laufend: State<'_, Laufend>) -> Result<(), String> {
    if laufend.aktiv.load(Ordering::SeqCst) {
        return Err("Während des Kopierens wird nichts ausgeworfen.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(erwartet) = fingerabdruck {
            let jetzt = karte_fingerabdruck_lesen(&pfad)?;
            if jetzt != erwartet {
                return Err(
                    "Im Leser steckt eine andere Karte als die eingelesene (andere Dateien). Nicht ausgeworfen: \
                            Diese Karte ist nicht gesichert."
                        .into(),
                );
            }
        }
        ingest_kern::laufwerke::auswerfen(&pfad)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Fingerabdruck der Karte unter `pfad` (für die Anzeige: Steckt noch die eingelesene Karte?).
#[tauri::command]
async fn karte_fingerabdruck(pfad: PathBuf) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || karte_fingerabdruck_lesen(&pfad)).await.map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(Laufend::default())
        .manage(scan::Scans::default())
        .manage(arri_abspielen::Offen::default())
        .register_asynchronous_uri_scheme_protocol("arriraw", |ctx, anfrage, antwort| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                antwort.respond(arri_abspielen::bild(&app.state::<arri_abspielen::Offen>(), &anfrage));
            });
        })
        .manage(Arc::new(plate::Plate::default()))
        .setup(|app| {
            // Vorschau-Videos von 0.1.33 wegräumen (Marlon, 14.10.2026: „generiert zu viel Daten“).
            if let Ok(cache) = app.path().app_cache_dir() {
                std::thread::spawn(move || {
                    let _ = std::fs::remove_dir_all(cache.join("clip-video"));
                });
            }
            Ok(())
        })
        .on_window_event(|fenster, ereignis| {
            if let WindowEvent::CloseRequested { api, .. } = ereignis {
                // Auch ein Upload: Er liesse sich zwar fortsetzen, aber nie still abbrechen.
                if fenster.state::<Laufend>().aktiv.load(Ordering::SeqCst)
                    || fenster.state::<scan::Scans>().hochladen.load(Ordering::SeqCst)
                    || fenster.state::<scan::Scans>().pruefen.load(Ordering::SeqCst)
                {
                    api.prevent_close();
                    let _ = fenster.emit("ingest://schliessen-gesperrt", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            scan::scans_auf_kamera,
            scan::scanziele,
            scan::scan_einlesen,
            scan::scan_uebertragen,
            scan::scan_pruefen,
            scan::scan_hochladen_abbrechen,
            scan::scan_hochladen_laeuft,
            scan::scan_bestellen,
            scan::scans_liste,
            scan::nas_suchen,
            scan::nas_pruefen,
            scan::nas_verbinden,
            bild_vorschau,
            einlesen_vorschau,
            kopie_aus_kopie,
            ziele_stand,
            vorab_pruefen,
            karte_einlesen,
            ziel_nachpruefen,
            kartenziele,
            soll_von_stage,
            plate_anmelden,
            plate_projekte,
            plate_drehs,
            plate_soll,
            studio_soll,
            plate_projekt_anlegen,
            plate_kunden,
            hdri_job_anstossen,
            plate_kunde_anlegen,
            plate_projekt_aendern,
            kurzname_vorschlag,
            plate_drehort_anlegen,
            plate_drehort_kurznamen,
            plate_abmelden,
            clip_zuordnen,
            clip_loeschen,
            take_loeschen,
            ohne_aufnahme_bestaetigen,
            stimmt_so,
            protokoll_liste,
            protokoll_karte,
            historie_bereinigen,
            take_aus_clip,
            studio_take_aus_clip,
            studio_take_loeschen,
            stage_projekt,
            projekt_uebersicht,
            take_technik,
            clip_vorschaubilder,
            clip_mittelbild,
            clip_freigeben,
            ablage_pruefen,
            clip_exportieren,
            export_zielordner,
            ablage_sicherstellen,
            karte_wiedererkennen,
            karte_einsortieren,
            karten_nachtragen,
            zuordnungen_nachtragen,
            take_wiederherstellen,
            vorgaenge_abgleichen,
            ausgang_stand,
            take_art_aendern,
            einstellung_art_aendern,
            aus_clip_nachtragen,
            technik_nachtragen,
            kamera_nachfuehren,
            spalten_lesen,
            spalten_speichern,
            zur_seite_liste,
            studio_take_bewerten,
            zur_seite_wegwerfen,
            artcmd_laden,
            art_viewer,
            im_art_viewer,
            arriraw_oeffnen,
            mittelbilder_nachholen,
            mittelbilder_ablegen,
            bild_datei,
            art_viewer_installieren,
            abbrechen,
            laeuft,
            verlauf,
            laufwerke,
            auswerfen,
            karte_fingerabdruck,
            ziel_geraete
        ])
        .build(tauri::generate_context!())
        .expect("Stage Ingest konnte nicht starten")
        .run(|app, ereignis| {
            // Auch Cmd+Q bzw. Beenden aus dem Menü nicht während eines Kopiervorgangs.
            if let tauri::RunEvent::ExitRequested { api, .. } = ereignis {
                if app.state::<Laufend>().aktiv.load(Ordering::SeqCst) {
                    api.prevent_exit();
                    let _ = app.emit("ingest://schliessen-gesperrt", ());
                }
            }
        });
}

#[cfg(test)]
mod gemeinsamer_test {

    //! Gemeinsamer Test mit einem Test-Server der Stage (nie gegen den echten Stage-Server):
    //! `STAGE_TEST=ws-adresse STAGE_TEST_KARTE=<ordner> cargo test -p stage-ingest -- --ignored --nocapture`
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    #[ignore]
    fn karte_an_test_stage_melden() {
        let adresse = std::env::var("STAGE_TEST").expect("STAGE_TEST");
        let karte = PathBuf::from(std::env::var("STAGE_TEST_KARTE").expect("STAGE_TEST_KARTE"));
        let t = tempfile::tempdir().unwrap();
        let name = geraet::kartenname(&karte);
        let auftrag = KartenAuftrag {
            quelle: karte.clone(),
            ziele: vec![t.path().join("nas").join(&name), t.path().join("ssd").join(&name)],
            mit_md5: false,
            mindest_kopien: 2,
            zweimal_lesen: false,
            stage_adresse: None,
            soll: vec![],
            dreh: None,
            plate_zugang: None,
            plate_dreh: None,
            plate_projekt: None,
            art_cmd: None,
            kamera: None,
            projekt_angaben: None,
            zur_seite: vec![],
            fortsetzen: vec![],
            weniger_kopien_bestaetigt: false,
        };
        let k = Auftrag { quelle: karte, ziele: auftrag.ziele.clone(), mit_md5: false, ..Default::default() };
        let kopie = kopie::kopieren(&k, &AtomicBool::new(false), |_| {}).unwrap();
        let urteile = pruefen::zurueckpruefen(&kopie, false, &AtomicBool::new(false), |_, _| {}).unwrap();
        let kennungen: Vec<Kennung> = auftrag.ziele.iter().map(|z| geraet::kennung(z).unwrap()).collect();
        let umfang = freigabe::Umfang { dateien: kopie.dateien.len(), ganze_karte: true, historie_abweichungen: 0 };
        let freigabe = freigabe::beurteilen(&urteile, &kennungen, 2, umfang);
        let clips = ale::clips_lesen(&kopie, &urteile[0].ordner);
        let ale_pfad = vec![None, None];
        let berichte = vec![Err("kein Bericht im Test".to_string()), Err("kein Bericht im Test".to_string())];
        let daten =
            stage_daten("test", &auftrag, &kopie, &urteile, &kennungen, &clips, &ale_pfad, &berichte, &freigabe);
        println!("gesendet: {}", serde_json::to_string_pretty(&daten["clips"]).unwrap());
        let antwort = stage::karte_melden(&adresse, daten).unwrap();
        println!("Antwort der Stage: {antwort}");
        assert_eq!(antwort["ok"], true, "{antwort}");
    }
}

#[cfg(test)]
mod vorschau_test {
    #[test]
    fn vorschau_verkleinert() {
        let mut roh = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(1000, 500, image::Rgb([200, 100, 50]))
            .write_to(&mut roh, image::ImageFormat::Jpeg)
            .unwrap();
        let klein = image::load_from_memory(&super::vorschau_jpg(roh.get_ref(), 320).unwrap()).unwrap();
        assert_eq!((klein.width(), klein.height()), (320, 160));
    }
}
