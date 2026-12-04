//! Scans der PortalCam in der App (Marlon 04.12.2026; Kern `ingest_kern::scan`, Upload `ingest_kern::kaskade::hochladen`;
//! Systemkarte BESITZ `11_SCAN`, SCHNITTSTELLEN „Scans der PortalCam“).
//!
//! 1. **Einlesen** Kamera → lokale Platten (externe SSD), je Scan wie eine Karte: einmal lesen, ohne Cache
//!    zurücklesen, ASC MHL, Bericht, dann die Ampel. Danach ist die Kamera frei zum Weiterscannen.
//! 2. **Upload** SSD → NAS im Hintergrund, auf einem eigenen Platz neben Einlesen und Prüfen, fortsetzbar. Erst wenn
//!    die NAS-Kopie geprüft ist, kommt die Merkdatei für die Ada daneben (`<Scan>.scan-auftrag.json`).
//! 3. **Übersicht**: Kopien, Freigabe, Ampel, Upload und das Ergebnis der Ada (`<Scan>.scan-ergebnis.json`) je Scan.
//!
//! Freigabe („Sicher zum Löschen auf der Kamera“) nach der Kopienzahl des Projekts; die SSD zählt eine, das NAS eine.
//! Rot in der Ampel sperrt sie immer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ingest_kern::freigabe::Freigabe;
use ingest_kern::geraet::{self, Art, Kennung};
use ingest_kern::kaskade::{self, UploadStand};
use ingest_kern::pruefen::Urteil;
use ingest_kern::scan::{self, Ampel, Pruefung, Stufe};
use ingest_kern::struktur::{self, Dreh};
use ingest_kern::vorpruefen::Stufe as BefundStufe;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::{befunde, projekt_zeilen, ziele_aufteilen, Fortschritt, KartenAuftrag, Laufend, FORTSCHRITT};

/// Fortschritt des Uploads (eigenes Ereignis, damit er neben einem Einlesen laufen kann).
pub(crate) const HOCHLADEN: &str = "ingest://hochladen";

/// Hintergrund-Platz des Uploads und welche Scans gerade in Arbeit sind.
#[derive(Default)]
pub(crate) struct Scans {
    /// Platz „Übertragen“: ein Scan zur Zeit. Läuft neben dem Einlesen (Marlon 04.12.2026: sonst ist der Upload der
    /// Flaschenhals) und neben dem Prüfen eines anderen Scans.
    pub(crate) hochladen: Arc<AtomicBool>,
    /// Platz „Prüfen auf dem NAS“: ein Scan zur Zeit, während schon der nächste überträgt (Marlon 04.12.2026).
    pub(crate) pruefen: Arc<AtomicBool>,
    abbruch_hoch: Arc<AtomicBool>,
    abbruch_pruefen: Arc<AtomicBool>,
    /// Scanordner (Name), die gerade eingelesen, übertragen oder geprüft werden: derselbe Scan nie in zweien zugleich.
    in_arbeit: Arc<Mutex<Vec<String>>>,
    /// Übertragen, aber noch nicht geprüft (je Quelle): die Kaskade trägt die beim Übertragen gerechneten Prüfsummen
    /// der Quelle, gegen die das Prüfen das NAS zurückliest. Geht sie verloren (Neustart), überträgt der nächste Lauf
    /// nichts neu, liest nur die Quelle nochmals.
    uebertragen: Arc<Mutex<std::collections::HashMap<PathBuf, Uebertragung>>>,
}

struct Uebertragung {
    ziel: PathBuf,
    kaskade: kaskade::Kaskade,
}

/// Belegt einen Scan für einen Vorgang; gibt ihn am Ende frei, auch bei einem Fehler.
struct InArbeit(Arc<Mutex<Vec<String>>>, String);

impl Drop for InArbeit {
    fn drop(&mut self) {
        if let Ok(mut l) = self.0.lock() {
            l.retain(|n| n != &self.1);
        }
    }
}

fn belegen(scans: &Scans, name: &str) -> Result<InArbeit, String> {
    let mut l = scans.in_arbeit.lock().map_err(|e| e.to_string())?;
    if l.iter().any(|n| n == name) {
        return Err(format!("{name} wird gerade eingelesen oder hochgeladen. Danach nochmals versuchen."));
    }
    l.push(name.to_owned());
    Ok(InArbeit(Arc::clone(&scans.in_arbeit), name.to_owned()))
}

fn ordnername(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn rechner() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}

/// Name der Ablage (Merkdatei) für Anzeige und Zusammenfassung, sonst der Ordnername.
fn ablage_name(scanordner: &Path) -> String {
    scan::relativ_zur_ablage(scanordner)
        .map(|(basis, _)| ingest_kern::ablage::lesen(&basis).map(|a| a.name).unwrap_or_else(|| ordnername(&basis)))
        .unwrap_or_default()
}

fn kopie_eintrag(scanordner: &Path, k: &Kennung) -> scan::KopieEintrag {
    scan::KopieEintrag {
        ablage: ablage_name(scanordner),
        art: match k.art {
            Art::Netz => "nas",
            Art::Platte => "platte",
            Art::Volume => "unbestimmt",
        }
        .into(),
        geraet: k.wert.clone(),
        sicher: k.sicher,
        geprueft_am: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    }
}

/// Unabhängige Kopien laut Zusammenfassung: verschiedene, sicher bestimmte Geräte.
fn unabhaengig(kopien: &[scan::KopieEintrag]) -> usize {
    kopien.iter().filter(|k| k.sicher).map(|k| k.geraet.as_str()).collect::<std::collections::BTreeSet<_>>().len()
}

fn komma(x: f64, stellen: usize) -> String {
    format!("{x:.stellen$}").replace('.', ",")
}

/// Abschnitt „Scan-Prüfung“ des Berichts.
fn bericht_scan(p: &Pruefung) -> ingest_bericht::ScanBericht {
    let k = &p.kennzahlen;
    let stufe = |a: Ampel| match a {
        Ampel::Gruen => "gruen",
        Ampel::Gelb => "gelb",
        Ampel::Rot => "rot",
    };
    let mut werte: Vec<[String; 2]> = Vec::new();
    let mut dazu = |n: &str, w: Option<String>| {
        if let Some(w) = w {
            werte.push([n.into(), w]);
        }
    };
    dazu("Beginn (Ortszeit)", k.beginn.clone());
    dazu("Scan-Dauer", k.scan_dauer_s.map(|s| format!("{} s", komma(s, 0))));
    dazu(
        "Trajektorie",
        k.trajektorie_s.map(|t| {
            let luecke = k.groesste_luecke_s.map(|l| format!(" · grösste Lücke {} s", komma(l, 1))).unwrap_or_default();
            format!("{} s · {} Posen{luecke}", komma(t, 1), k.posen)
        }),
    );
    dazu("Strecke", k.strecke_m.map(|m| format!("{} m", komma(m, 1))));
    dazu("Vorschau der Kamera", k.punkte_vorschau.map(|n| format!("{n} Punkte")));
    dazu(
        "Gerät",
        k.modell.clone().map(|m| [Some(m), k.software.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · ")),
    );
    dazu("Rohdaten (.xbin)", k.xbin_bytes.map(|b| format!("{} GB", komma(b as f64 / 1e9, 2))));
    ingest_bericht::ScanBericht {
        ampel: stufe(p.ampel).into(),
        befunde: p.befunde.iter().map(|b| [stufe(b.stufe).into(), b.text.clone()]).collect(),
        werte,
    }
}

/// Ampel in die Freigabe: Rot sperrt sie, Gelb steht als Hinweis dabei.
fn ampel_in_freigabe(freigabe: &mut Freigabe, p: &Pruefung) {
    match p.ampel {
        Ampel::Rot => {
            freigabe.sicher = false;
            freigabe.grund = format!("Scan-Prüfung rot: {}", p.text(Ampel::Rot));
        }
        Ampel::Gelb => freigabe.hinweise.push(format!("Scan-Prüfung gelb: {}", p.text(Ampel::Gelb))),
        Ampel::Gruen => {}
    }
}

/// Feste, eindeutige Kennung eines Auftrags (`sa-` + 32 Hex).
fn auftrag_id(scan: &str) -> String {
    let jetzt = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let h = xxhash_rust::xxh3::xxh3_128(format!("{scan}|{}|{jetzt}|{}", rechner(), std::process::id()).as_bytes());
    format!("sa-{h:032x}")
}

/// Merkdatei für die Ada auf der geprüften NAS-Kopie `ziel`.
fn auftrag_bauen(
    ziel: &Path,
    z: &scan::Zusammenfassung,
    stufe: Stufe,
    version: &str,
    frueher: Vec<scan::FruehererAuftrag>,
) -> Result<scan::Auftrag, String> {
    let (_, rel) = scan::relativ_zur_ablage(ziel).ok_or("NAS-Kopie liegt nicht in einer Drehstruktur")?;
    let teile: Vec<&str> = rel.split('/').collect();
    let dateien = scan::kamera_pruefsummen(ziel).map_err(|e| format!("Prüfsummen der Kamera nicht lesbar: {e}"))?;
    let name = ordnername(ziel);
    Ok(scan::Auftrag {
        format: scan::FORMAT,
        auftrag_id: auftrag_id(&name),
        scan: name,
        stufe,
        erstellt: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        projekt: teile[0].into(),
        drehordner: teile[1].into(),
        pfad: rel.clone(),
        mhl: ingest_kern::mhl::ORDNER.into(),
        groesse: dateien.iter().map(|d| d.groesse).sum(),
        dateien,
        ampel: z.pruefung.ampel,
        befunde: z.pruefung.befunde.clone(),
        modell: z.pruefung.kennzahlen.modell.clone(),
        software: z.pruefung.kennzahlen.software.clone(),
        rechner: rechner(),
        version: version.into(),
        frueher,
    })
}

/// Merkdatei schreiben, falls sie fehlt; mit höherer Stufe als bestellt neu (nachbestellen). Nie eine niedrigere.
fn auftrag_sicherstellen(
    ziel: &Path,
    z: &scan::Zusammenfassung,
    stufe: Stufe,
    version: &str,
) -> Result<Option<scan::Auftrag>, String> {
    let alt = scan::auftrag_lesen(ziel);
    if alt.as_ref().is_some_and(|a| a.stufe >= stufe) {
        return Ok(None);
    }
    let frueher = alt
        .map(|a| {
            let mut f = a.frueher.clone();
            f.push(scan::FruehererAuftrag { auftrag_id: a.auftrag_id, stufe: a.stufe, erstellt: a.erstellt });
            f
        })
        .unwrap_or_default();
    let a = auftrag_bauen(ziel, z, stufe, version, frueher)?;
    scan::auftrag_schreiben(ziel, &a).map_err(|e| format!("Merkdatei für die Ada nicht geschrieben: {e}"))?;
    Ok(Some(a))
}

// ---------------------------------------------------------------------------------------------------------------
// Das NAS als Upload-Ziel (Marlon 04.12.2026: „ohne weitere Klicks automatisch im Hintergrund auf den NAS“)

/// Eine Ablage auf einem Netzlaufwerk: wo sie jetzt liegt und wie man sich später wieder verbindet.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NasAblage {
    pfad: PathBuf,
    /// `smb://server/Freigabe` (Mac) bzw. `\\server\Freigabe` (Windows), ohne Benutzer; zum erneuten Verbinden.
    adresse: Option<String>,
    /// Ordner der Ablage in der Freigabe (`ingest`), mit `/`.
    rest: String,
    /// ID aus der Merkdatei der Ablage: nach dem Verbinden muss dieselbe Ablage da sein.
    id: Option<String>,
    name: String,
}

fn nas_ablage(pfad: &Path) -> Option<NasAblage> {
    if geraet::kennung_schnell(pfad).ok()?.art != Art::Netz {
        return None;
    }
    let a = ingest_kern::ablage::lesen(pfad);
    let freigabe = geraet::netzfreigabe(pfad);
    let rest = freigabe
        .as_ref()
        .and_then(|(_, punkt)| pfad.strip_prefix(punkt).ok())
        .map(|r| r.components().map(|k| k.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
        .unwrap_or_default();
    Some(NasAblage {
        pfad: pfad.to_path_buf(),
        adresse: freigabe.map(|(a, _)| a),
        rest,
        id: a.as_ref().map(|a| a.id.clone()),
        name: a.map(|a| a.name).unwrap_or_else(|| ordnername(pfad)),
    })
}

/// Ablagen auf verbundenen Netzlaufwerken (unter den Zielen und überall eingehängt), z. B. `Footage/ingest` auf dem NAS.
#[tauri::command]
pub(crate) async fn nas_suchen(basen: Vec<PathBuf>) -> Vec<NasAblage> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut gesehen = std::collections::BTreeSet::new();
        basen
            .into_iter()
            .filter(|b| b.is_dir())
            .chain(ingest_kern::ablage::finden())
            .filter(|p| gesehen.insert(p.clone()))
            .filter_map(|p| nas_ablage(&p))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Ein von Hand gewählter Ordner als NAS-Ablage: muss auf einem Netzlaufwerk liegen.
#[tauri::command]
pub(crate) async fn nas_pruefen(pfad: PathBuf) -> Result<NasAblage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        nas_ablage(&pfad).ok_or_else(|| format!("{} liegt nicht auf einem Netzlaufwerk (NAS).", pfad.display()))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Verbindet das gemerkte NAS (wie im Finder, mit dem gespeicherten Passwort) und gibt den Pfad der Ablage zurück.
/// Prüft, dass dort dieselbe Ablage liegt (ID der Merkdatei).
#[tauri::command]
pub(crate) async fn nas_verbinden(adresse: String, rest: String, id: Option<String>) -> Result<PathBuf, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let punkt = geraet::netzfreigabe_verbinden(&adresse)?;
        let pfad = rest.split('/').filter(|t| !t.is_empty()).fold(punkt, |p, t| p.join(t));
        if !pfad.is_dir() {
            return Err(format!("{adresse} verbunden, aber {} fehlt", pfad.display()));
        }
        match (&id, ingest_kern::ablage::lesen(&pfad)) {
            (Some(soll), Some(ist)) if &ist.id != soll => {
                Err(format!("Unter {} liegt eine andere Ablage ({})", pfad.display(), ist.name))
            }
            _ => Ok(pfad),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------------------------------------------------------------------------------------------------------------
// Auf der Kamera

/// Eine Kopie eines Scans auf einer Ablage.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScanKopie {
    pfad: PathBuf,
    basis: PathBuf,
    netz: bool,
    zusammenfassung: Option<scan::Zusammenfassung>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScanAufKamera {
    #[serde(flatten)]
    quelle: scan::ScanQuelle,
    kopien: Vec<ScanKopie>,
}

/// Kopien aller Scans auf den Ablagen `basen`, nach Scanordner.
fn kopien_auf(basen: &[PathBuf]) -> BTreeMap<String, Vec<ScanKopie>> {
    let mut nach_name: BTreeMap<String, Vec<ScanKopie>> = BTreeMap::new();
    for basis in basen.iter().filter(|b| b.is_dir()) {
        let netz = geraet::kennung_schnell(basis).is_ok_and(|k| k.art == Art::Netz);
        for pfad in scan::auf_ablage(basis) {
            nach_name.entry(ordnername(&pfad)).or_default().push(ScanKopie {
                zusammenfassung: scan::zusammenfassung_lesen(&pfad),
                pfad,
                basis: basis.clone(),
                netz,
            });
        }
    }
    nach_name
}

/// Scans auf einer eingesteckten PortalCam, mit ihren Kopien auf den Ablagen (schon eingelesen? freigegeben?).
#[tauri::command]
pub(crate) async fn scans_auf_kamera(wurzel: PathBuf, basen: Vec<PathBuf>) -> Vec<ScanAufKamera> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut kopien = kopien_auf(&basen);
        scan::auflisten(&wurzel)
            .into_iter()
            .map(|quelle| ScanAufKamera { kopien: kopien.remove(&quelle.ordner).unwrap_or_default(), quelle })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Zielordner eines Scans auf jeder Ablage: `<Ablage>/<KURZNAME>/<Datum>_<DREHORT>/11_SCAN/<Scanordner>`.
#[tauri::command]
pub(crate) fn scanziele(scan: String, basis: Vec<PathBuf>, dreh: Dreh) -> Vec<PathBuf> {
    basis.iter().map(|b| struktur::scanziel(b, &dreh, &scan)).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Einlesen

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScanErgebnis {
    scan: String,
    urteile: Vec<Urteil>,
    kennungen: Vec<Kennung>,
    freigabe: Freigabe,
    pruefung: Pruefung,
    berichte: Vec<Result<PathBuf, String>>,
    /// Merkdateien für die Ada (nur auf geprüften NAS-Kopien).
    auftraege: Vec<PathBuf>,
    nachtraege: Vec<String>,
}

#[tauri::command]
pub(crate) async fn scan_einlesen(
    app: AppHandle,
    laufend: State<'_, Laufend>,
    scans: State<'_, Scans>,
    auftrag: KartenAuftrag,
    stufe: Option<Stufe>,
) -> Result<ScanErgebnis, String> {
    let name = ordnername(&auftrag.quelle);
    let in_arbeit = belegen(&scans, &name)?;
    if laufend.aktiv.swap(true, Ordering::SeqCst) {
        return Err(
            "Es läuft schon ein anderer Vorgang (Kopieren, Prüfen oder Löschen). Danach nochmals versuchen.".into()
        );
    }
    laufend.abbruch.store(false, Ordering::SeqCst);
    let aktiv = Arc::clone(&laufend.aktiv);
    let abbruch = Arc::clone(&laufend.abbruch);
    let ergebnis = tauri::async_runtime::spawn_blocking(move || {
        let r = einlesen(&app, &auftrag, stufe.unwrap_or(Stufe::Import), &abbruch);
        drop(in_arbeit);
        r
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    aktiv.store(false, Ordering::SeqCst);
    ergebnis
}

fn einlesen(
    app: &AppHandle,
    auftrag: &KartenAuftrag,
    stufe: Stufe,
    abbruch: &AtomicBool,
) -> Result<ScanErgebnis, String> {
    let name = ordnername(&auftrag.quelle);
    if !scan::ist_scanordner(&auftrag.quelle) {
        return Err(format!("{} ist kein Scan der PortalCam (model/<Name>_JJJJ-MM-TT-HHMMSS mit .xbin).", name));
    }
    if auftrag.dreh.is_none() {
        return Err("Einen Scan nur mit Projekt und Drehort einlesen (Ziel <Drehordner>/11_SCAN).".into());
    }
    for z in &auftrag.ziele {
        let im_scan = z.parent().and_then(Path::file_name).is_some_and(|n| n == struktur::SCAN);
        if !im_scan || ordnername(z) != struktur::ordnername(&name) {
            return Err(format!("{} ist kein Ziel für diesen Scan (…/11_SCAN/{name}).", z.display()));
        }
    }
    if let Some(f) = befunde(auftrag).into_iter().find(|b| b.stufe == BefundStufe::Fehler) {
        return Err(f.text);
    }
    let (schreiben, vorhandene) = ziele_aufteilen(auftrag);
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
    let reihenfolge: Vec<PathBuf> = schreiben.iter().chain(&vorhandene).cloned().collect();
    let kennungen = reihenfolge
        .iter()
        .map(|z| {
            let ort = struktur::vorhandener_vorfahr(z).unwrap_or(z);
            geraet::kennung(ort).map_err(|e| format!("{}: {e}", z.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for z in &auftrag.ziele {
        // Ziel ist <Dreh>/11_SCAN/<Scan>: den Drehordner mit seinen Unterordnern anlegen, dazu 11_SCAN.
        if let Some(scan_ordner) = z.parent() {
            if let Some(drehordner) = scan_ordner.parent() {
                struktur::anlegen(drehordner).map_err(|e| format!("{}: {e}", drehordner.display()))?;
            }
            std::fs::create_dir_all(scan_ordner).map_err(|e| format!("{}: {e}", scan_ordner.display()))?;
        }
    }
    let fortsetzen: Vec<PathBuf> = schreiben
        .iter()
        .filter(|z| auftrag.fortsetzen.contains(z) && !auftrag.zur_seite.contains(z))
        .cloned()
        .collect();
    let version = app.package_info().version.to_string();
    let ablauf = ingest_kern::ablauf::Ablauf {
        quelle: auftrag.quelle.clone(),
        schreiben: schreiben.clone(),
        vorhandene: vorhandene.clone(),
        fortsetzen,
        fruehere_historie: vec![],
        kennungen: &kennungen,
        mit_md5: auftrag.mit_md5,
        zweimal_lesen: auftrag.zweimal_lesen,
        mindest_kopien: auftrag.mindest_kopien,
        // Ein Scan ist die Einheit: gelöscht wird auf der Kamera Scan für Scan, nie formatiert.
        ganze_karte: true,
        werkzeug: "Stage Ingest".into(),
        version: version.clone(),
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
    let ingest_kern::ablauf::Gesichert { kopie, urteile, mut freigabe, .. } = gesichert;
    for z in &zur_seite_gelegt {
        freigabe.hinweise.push(format!("Unvollständiger Ordner zur Seite gelegt (nichts gelöscht): {z}"));
    }
    if auftrag.weniger_kopien_bestaetigt {
        freigabe.hinweise.push(format!(
            "Bewusst mit weniger Zielen als den verlangten {} Kopien gestartet (bestätigt am {}).",
            auftrag.mindest_kopien,
            chrono::Local::now().format("%d.%m.%Y %H:%M")
        ));
    }
    if !kopie.ausgelassen.is_empty() {
        freigabe
            .hinweise
            .push(format!("Nicht kopiert (Verknüpfung oder Sonderdatei): {}", kopie.ausgelassen.join(", ")));
    }
    // Ampel auf der ersten guten Kopie (geprüft, nicht von der Kamera). Ohne gute Kopie: rot.
    let pruefung = urteile.iter().find(|u| u.gut()).map(|u| scan::pruefen(&u.ordner)).unwrap_or_else(|| {
        Pruefung::rot(
            "Keine geprüfte Kopie: Prüfsumme der Kopie stimmt nicht mit der Kamera überein oder Ziel ausgefallen",
        )
    });
    ampel_in_freigabe(&mut freigabe, &pruefung);
    let _ =
        app.emit(FORTSCHRITT, Fortschritt::Freigabe { sicher: freigabe.sicher, kopien: freigabe.unabhaengige_kopien });

    let angaben = ingest_bericht::Angaben {
        version: &version,
        mit_md5: auftrag.mit_md5,
        projekt: projekt_zeilen(auftrag, None),
        clips: vec![],
        scan: Some(bericht_scan(&pruefung)),
    };
    let berichte: Vec<Result<PathBuf, String>> = (0..urteile.len())
        .map(|i| {
            let pdf =
                ingest_bericht::pdf(&kopie, &urteile, &kennungen, &freigabe, i, &angaben).map_err(|e| e.to_string())?;
            ingest_bericht::schreiben(&urteile[i].ordner, &pdf, &kopie.beginn).map_err(|e| e.to_string())
        })
        .collect();

    // Zusammenfassung auf jede gute Kopie, Merkdatei auf jede gute NAS-Kopie.
    let mut nachtraege = Vec::new();
    let gute: Vec<(&Urteil, &Kennung)> = urteile.iter().zip(&kennungen).filter(|(u, _)| u.gut()).collect();
    let z = scan::Zusammenfassung {
        format: scan::FORMAT,
        scan: name.clone(),
        beginn: kopie.beginn.to_rfc3339(),
        version: version.clone(),
        freigegeben: freigabe.sicher,
        unabhaengige_kopien: freigabe.unabhaengige_kopien,
        mindest_kopien: auftrag.mindest_kopien,
        grund: freigabe.grund.clone(),
        pruefung: pruefung.clone(),
        kopien: gute.iter().map(|(u, k)| kopie_eintrag(&u.ordner, k)).collect(),
        projekt: projekt_zeilen(auftrag, None).into_iter().collect(),
    };
    let mut auftraege = Vec::new();
    for (u, k) in &gute {
        if let Err(e) = scan::zusammenfassung_schreiben(&u.ordner, &z) {
            nachtraege.push(format!("Zusammenfassung nicht geschrieben ({}): {e}", u.ordner.display()));
        }
        if k.art == Art::Netz {
            match auftrag_sicherstellen(&u.ordner, &z, stufe, &version) {
                Ok(_) => auftraege.push(scan::auftrag_pfad(&u.ordner)),
                Err(e) => nachtraege.push(e),
            }
        }
    }
    Ok(ScanErgebnis { scan: name, urteile, kennungen, freigabe, pruefung, berichte, auftraege, nachtraege })
}

// ---------------------------------------------------------------------------------------------------------------
// Upload SSD → NAS

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UploadFortschritt {
    scan: String,
    /// `kopieren`, `pruefen`
    phase: &'static str,
    bytes: u64,
    gesamt: u64,
    datei: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UploadErgebnis {
    scan: String,
    ziel: PathBuf,
    /// Stand des NAS-Ziels vor diesem Lauf.
    vorher: UploadStand,
    /// NAS-Kopie geprüft (in diesem Lauf oder schon früher).
    fertig: bool,
    freigabe: Option<Freigabe>,
    urteile: Vec<Urteil>,
    /// Dateien, die falsch ankamen und beim nächsten Fortsetzen neu übertragen werden.
    entfernt: Vec<String>,
    auftrag: Option<scan::Auftrag>,
    bericht: Option<PathBuf>,
    hinweise: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UebertragenErgebnis {
    scan: String,
    ziel: PathBuf,
    vorher: UploadStand,
    /// Schon früher vollständig hochgeladen und geprüft: nichts übertragen, das Prüfen schliesst nur noch ab.
    schon_fertig: bool,
}

/// Belegt einen Platz (Übertragen oder Prüfen) und den Scan, führt `f` im Hintergrund aus und gibt beides frei.
async fn im_platz<T: Send + 'static>(
    platz: &Arc<AtomicBool>,
    besetzt: &str,
    scans: &Scans,
    name: &str,
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    if platz.swap(true, Ordering::SeqCst) {
        return Err(besetzt.into());
    }
    let aktiv = Arc::clone(platz);
    let in_arbeit = match belegen(scans, name) {
        Ok(b) => b,
        Err(e) => {
            aktiv.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    let ergebnis = tauri::async_runtime::spawn_blocking(move || {
        let r = f();
        drop(in_arbeit);
        r
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    aktiv.store(false, Ordering::SeqCst);
    ergebnis
}

/// Schritt 1 des Uploads: überträgt die geprüfte Kopie `quelle` (`…/11_SCAN/<Scan>` auf der SSD) in dieselbe Struktur
/// unter `nas_basis`, fortsetzbar. Danach wartet der Scan auf [`scan_pruefen`]; derweil kann der nächste übertragen.
#[tauri::command]
pub(crate) async fn scan_uebertragen(
    app: AppHandle,
    scans: State<'_, Scans>,
    quelle: PathBuf,
    nas_basis: PathBuf,
) -> Result<UebertragenErgebnis, String> {
    let name = ordnername(&quelle);
    scans.abbruch_hoch.store(false, Ordering::SeqCst);
    let abbruch = Arc::clone(&scans.abbruch_hoch);
    let ablage = Arc::clone(&scans.uebertragen);
    let besetzt = "Es überträgt schon ein Scan. Danach geht es mit dem nächsten weiter.";
    im_platz(&scans.hochladen, besetzt, &scans, &name, move || {
        uebertragen(&app, &quelle, &nas_basis, &abbruch, &ablage)
    })
    .await
}

/// Schritt 2: liest das NAS-Ziel ganz zurück und prüft es gegen die beim Übertragen gerechneten Prüfsummen; danach
/// Bericht, Zusammenfassung und Merkdatei für die Ada mit `stufe`. Bei einem Fehler (Netz) bleibt die Übertragung
/// gemerkt, und nur das Prüfen wird wiederholt.
#[tauri::command]
pub(crate) async fn scan_pruefen(
    app: AppHandle,
    scans: State<'_, Scans>,
    quelle: PathBuf,
    nas_basis: PathBuf,
    stufe: Stufe,
    mindest_kopien: usize,
) -> Result<UploadErgebnis, String> {
    let name = ordnername(&quelle);
    scans.abbruch_pruefen.store(false, Ordering::SeqCst);
    let abbruch = Arc::clone(&scans.abbruch_pruefen);
    let ablage = Arc::clone(&scans.uebertragen);
    let besetzt = "Es wird schon ein Scan auf dem NAS geprüft. Danach geht es mit dem nächsten weiter.";
    im_platz(&scans.pruefen, besetzt, &scans, &name, move || {
        pruefen(&app, &quelle, &nas_basis, stufe, mindest_kopien, &abbruch, &ablage)
    })
    .await
}

/// Hält Übertragen und Prüfen an; alles Übertragene bleibt für das Fortsetzen stehen.
#[tauri::command]
pub(crate) fn scan_hochladen_abbrechen(scans: State<'_, Scans>) {
    scans.abbruch_hoch.store(true, Ordering::SeqCst);
    scans.abbruch_pruefen.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub(crate) fn scan_hochladen_laeuft(scans: State<'_, Scans>) -> bool {
    scans.hochladen.load(Ordering::SeqCst) || scans.pruefen.load(Ordering::SeqCst)
}

/// Was Übertragen und Prüfen gemeinsam brauchen: Ziel auf dem NAS, Kennungen beider Kopien, Zusammenfassung.
struct UploadZiel {
    name: String,
    ziel: PathBuf,
    kennungen: [Kennung; 2],
    zusammenfassung: scan::Zusammenfassung,
}

fn upload_ziel(quelle: &Path, nas_basis: &Path) -> Result<UploadZiel, String> {
    let name = ordnername(quelle);
    let (_, rel) = scan::relativ_zur_ablage(quelle)
        .ok_or_else(|| format!("{} liegt nicht in einer Drehstruktur (…/11_SCAN/<Scan>).", quelle.display()))?;
    if !quelle.join(ingest_kern::mhl::ORDNER).is_dir() {
        return Err(format!("{} ist keine geprüfte Kopie (ohne ASC MHL).", quelle.display()));
    }
    if !nas_basis.is_dir() {
        return Err(format!("NAS nicht erreichbar: {}", nas_basis.display()));
    }
    let zusammenfassung = scan::zusammenfassung_lesen(quelle).ok_or_else(|| {
        format!("{} hat keine Zusammenfassung des Einlesens (04_BERICHTE/{name}{}).", quelle.display(), scan::ENDUNG)
    })?;
    let ziel = nas_basis.join(&rel);
    let k_quelle = geraet::kennung(quelle).map_err(|e| format!("{}: {e}", quelle.display()))?;
    let ort = struktur::vorhandener_vorfahr(&ziel).unwrap_or(nas_basis);
    let k_ziel = geraet::kennung(ort).map_err(|e| format!("{}: {e}", ziel.display()))?;
    Ok(UploadZiel { name, ziel, kennungen: [k_quelle, k_ziel], zusammenfassung })
}

type Uebertragungen = Arc<Mutex<std::collections::HashMap<PathBuf, Uebertragung>>>;

fn uebertragen(
    app: &AppHandle,
    quelle: &Path,
    nas_basis: &Path,
    abbruch: &AtomicBool,
    ablage: &Uebertragungen,
) -> Result<UebertragenErgebnis, String> {
    let u = upload_ziel(quelle, nas_basis)?;
    // Wie beim Einlesen: Die Ablage bekommt ihre Merkdatei (feste ID), falls sie fehlt.
    ingest_kern::ablage::sicherstellen(nas_basis, crate::plate::ulid_aehnlich)
        .map_err(|e| format!("{}: Merkdatei der Ablage nicht angelegt: {e}", nas_basis.display()))?;
    let vorher = kaskade::upload_stand(quelle, &u.ziel);
    let mut e =
        UebertragenErgebnis { scan: u.name.clone(), ziel: u.ziel.clone(), vorher: vorher.clone(), schon_fertig: false };
    match vorher {
        UploadStand::Abweichend { grund } => {
            Err(format!("{} existiert schon auf dem NAS und passt nicht zu dieser Kopie ({grund}).", u.ziel.display()))
        }
        UploadStand::Fertig => {
            e.schon_fertig = true;
            Ok(e)
        }
        UploadStand::Neu | UploadStand::Unterbrochen { .. } => {
            if let Some(drehordner) = u.ziel.parent().and_then(Path::parent) {
                struktur::anlegen(drehordner).map_err(|x| format!("{}: {x}", drehordner.display()))?;
            }
            let (mut gesamt, mut gelesen) = (0u64, 0u64);
            let melde = |bytes: u64, gesamt: u64, datei: Option<String>| {
                let f = UploadFortschritt { scan: u.name.clone(), phase: "kopieren", bytes, gesamt, datei };
                let _ = app.emit(HOCHLADEN, f);
            };
            let k = kaskade::uebertragen(quelle, &u.ziel, &u.kennungen, abbruch, |m| {
                if let ingest_kern::ablauf::Meldung::Kopieren(m) = m {
                    match m {
                        ingest_kern::kopie::Meldung::Begonnen { bytes, .. } => {
                            gesamt = bytes;
                            melde(0, gesamt, None);
                        }
                        ingest_kern::kopie::Meldung::Bytes { gelesen: g } => {
                            gelesen = g;
                            melde(gelesen, gesamt, None);
                        }
                        ingest_kern::kopie::Meldung::Datei { pfad, .. } => melde(gelesen, gesamt, Some(pfad)),
                        _ => {}
                    }
                }
            })?;
            ablage
                .lock()
                .map_err(|x| x.to_string())?
                .insert(quelle.to_path_buf(), Uebertragung { ziel: u.ziel.clone(), kaskade: k });
            Ok(e)
        }
    }
}

fn pruefen(
    app: &AppHandle,
    quelle: &Path,
    nas_basis: &Path,
    stufe: Stufe,
    mindest_kopien: usize,
    abbruch: &AtomicBool,
    ablage: &Uebertragungen,
) -> Result<UploadErgebnis, String> {
    let UploadZiel { name, ziel, kennungen, zusammenfassung: mut z } = upload_ziel(quelle, nas_basis)?;
    let version = app.package_info().version.to_string();
    let vorher = kaskade::upload_stand(quelle, &ziel);
    let mut e = UploadErgebnis {
        scan: name.clone(),
        ziel: ziel.clone(),
        vorher: vorher.clone(),
        fertig: false,
        freigabe: None,
        urteile: vec![],
        entfernt: vec![],
        auftrag: None,
        bericht: None,
        hinweise: vec![],
    };
    let gemerkt = ablage.lock().map_err(|x| x.to_string())?.remove(quelle);
    if vorher == UploadStand::Fertig {
        e.fertig = true;
    } else {
        let Some(u) = gemerkt.filter(|u| u.ziel == ziel) else {
            return Err(format!("{NOCH_NICHT}: {name}"));
        };
        // Fortschritt beim Zurücklesen (eine 7-GB-Datei dauert übers Netz Minuten): zweimal je Sekunde melden.
        let gesamt: u64 = u.kaskade.kopie.dateien.iter().map(|d| d.groesse).sum();
        let gelesen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let fertig = Arc::new(AtomicBool::new(false));
        let ticker = {
            let (app, gelesen, fertig, name) = (app.clone(), Arc::clone(&gelesen), Arc::clone(&fertig), name.clone());
            std::thread::spawn(move || {
                while !fertig.load(Ordering::SeqCst) {
                    let bytes = gelesen.load(Ordering::Relaxed);
                    let f = UploadFortschritt { scan: name.clone(), phase: "pruefen", bytes, gesamt, datei: None };
                    let _ = app.emit(HOCHLADEN, f);
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            })
        };
        let r = kaskade::abschliessen(
            quelle,
            &ziel,
            &u.kaskade,
            &kennungen,
            mindest_kopien,
            "Stage Ingest",
            &version,
            abbruch,
            Some(&gelesen),
            |_| {},
        );
        fertig.store(true, Ordering::SeqCst);
        let _ = ticker.join();
        let h = match r {
            Ok(h) => h,
            Err(x) => {
                // Netz weg oder angehalten: Übertragung bleibt gemerkt, nur das Prüfen wird wiederholt.
                if let Ok(mut a) = ablage.lock() {
                    a.insert(quelle.to_path_buf(), u);
                }
                return Err(x);
            }
        };
        e.fertig = h.urteile.get(1).is_some_and(Urteil::gut);
        e.entfernt = h.entfernt.clone();
        if e.fertig {
            let mut fuer_bericht = h.kopie.clone();
            fuer_bericht.dateien.retain(|d| !d.pfad.starts_with("ascmhl/"));
            let mut freigabe = h.freigabe.clone();
            ampel_in_freigabe(&mut freigabe, &z.pruefung);
            freigabe.hinweise.push(format!(
                "Upload aus {}: übertragen und gegen die Prüfsummen der Kamera (ASC MHL) geprüft.",
                quelle.display()
            ));
            let angaben = ingest_bericht::Angaben {
                version: &version,
                mit_md5: true,
                projekt: z.projekt.clone().into_iter().collect(),
                clips: vec![],
                scan: Some(bericht_scan(&z.pruefung)),
            };
            e.bericht = ingest_bericht::pdf(&fuer_bericht, &h.urteile, &kennungen, &freigabe, 1, &angaben)
                .map_err(|x| x.to_string())
                .and_then(|pdf| ingest_bericht::schreiben(&ziel, &pdf, &h.kopie.beginn).map_err(|x| x.to_string()))
                .map_err(|x| e.hinweise.push(format!("Bericht nicht geschrieben: {x}")))
                .ok();
            e.freigabe = Some(freigabe);
        } else {
            e.freigabe = Some(h.freigabe.clone());
        }
        e.urteile = h.urteile;
    }
    if e.fertig {
        let [k_quelle, k_ziel] = &kennungen;
        // Zusammenfassung auf beiden Kopien: NAS als Kopie dazu, Freigabe neu.
        if !z.kopien.iter().any(|k| k.art == "nas" && k.geraet == k_ziel.wert) {
            z.kopien.push(kopie_eintrag(&ziel, k_ziel));
        }
        if !z.kopien.iter().any(|k| k.geraet == k_quelle.wert) {
            z.kopien.push(kopie_eintrag(quelle, k_quelle));
        }
        z.mindest_kopien = mindest_kopien;
        z.unabhaengige_kopien = unabhaengig(&z.kopien).max(e.freigabe.as_ref().map_or(0, |f| f.unabhaengige_kopien));
        z.freigegeben = z.unabhaengige_kopien >= mindest_kopien.max(1) && z.pruefung.ampel != Ampel::Rot;
        z.grund = if z.pruefung.ampel == Ampel::Rot {
            format!("Scan-Prüfung rot: {}", z.pruefung.text(Ampel::Rot))
        } else if z.freigegeben {
            format!("{} unabhängige Kopien geprüft", z.unabhaengige_kopien)
        } else {
            format!("nur {} von {} Kopien", z.unabhaengige_kopien, mindest_kopien)
        };
        for o in [quelle, ziel.as_path()] {
            if let Err(x) = scan::zusammenfassung_schreiben(o, &z) {
                e.hinweise.push(format!("Zusammenfassung nicht geschrieben ({}): {x}", o.display()));
            }
        }
        // Erst jetzt, die NAS-Kopie ist geprüft: Merkdatei für die Ada.
        match auftrag_sicherstellen(&ziel, &z, stufe, &version) {
            Ok(a) => e.auftrag = a.or_else(|| scan::auftrag_lesen(&ziel)),
            Err(x) => e.hinweise.push(x),
        }
    }
    Ok(e)
}

/// Anfang der Meldung, wenn zum Prüfen keine Übertragung gemerkt ist: Die Oberfläche überträgt dann nochmals.
const NOCH_NICHT: &str = "Noch nicht übertragen";

/// SLAM oder volle Berechnung nachbestellen (oder eine niedrigere Stufe nie): schreibt die Merkdatei neu.
#[tauri::command]
pub(crate) async fn scan_bestellen(app: AppHandle, nas_scan: PathBuf, stufe: Stufe) -> Result<scan::Auftrag, String> {
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let alt = scan::auftrag_lesen(&nas_scan)
            .ok_or("Erst hochladen: Bestellen geht nur für einen geprüft auf dem NAS liegenden Scan.")?;
        if alt.stufe >= stufe {
            return Ok(alt);
        }
        let z = scan::zusammenfassung_lesen(&nas_scan).ok_or("Zusammenfassung des Scans auf dem NAS fehlt.")?;
        auftrag_sicherstellen(&nas_scan, &z, stufe, &version)?.ok_or_else(|| "Nichts bestellt.".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------------------------------------------------------------------------------------------------------------
// Übersicht

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScanEintrag {
    scan: String,
    titel: String,
    datum: String,
    zeit: String,
    /// `<KURZNAME>/<Datum>_<DREHORT>/11_SCAN/<Scanordner>`
    pfad: String,
    projekt: String,
    drehordner: String,
    kopien: Vec<ScanKopie>,
    /// Neueste Zusammenfassung (Freigabe, Ampel, Kopien).
    zusammenfassung: Option<scan::Zusammenfassung>,
    /// Stand des Uploads, wenn es eine lokale Kopie und ein erreichbares NAS gibt.
    upload: Option<UploadStand>,
    auftrag: Option<scan::Auftrag>,
    ergebnis: Option<Result<scan::Ergebnis, String>>,
    /// Das Ergebnis gehört zum aktuellen Auftrag (sonst wartet die Ada noch auf die neue Bestellung).
    ergebnis_aktuell: bool,
}

/// Alle Scans auf den Ablagen `basen` (lokal und NAS), neueste zuerst. `nas`: Ablage des NAS (Upload-Ziel).
#[tauri::command]
pub(crate) async fn scans_liste(basen: Vec<PathBuf>, nas: Option<PathBuf>) -> Vec<ScanEintrag> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut alle = basen.clone();
        if let Some(n) = nas.as_ref().filter(|n| !alle.contains(n)) {
            alle.push(n.clone());
        }
        let mut nach_pfad: BTreeMap<String, Vec<ScanKopie>> = BTreeMap::new();
        for k in kopien_auf(&alle).into_values().flatten() {
            if let Some((_, rel)) = scan::relativ_zur_ablage(&k.pfad) {
                nach_pfad.entry(rel).or_default().push(k);
            }
        }
        let mut liste: Vec<ScanEintrag> = nach_pfad
            .into_iter()
            .map(|(rel, kopien)| {
                let teile: Vec<&str> = rel.split('/').collect();
                let name = teile.last().copied().unwrap_or_default().to_owned();
                let n = scan::name_lesen(&name);
                let auf_nas = kopien.iter().find(|k| k.netz);
                let lokal = kopien.iter().find(|k| !k.netz);
                let auftrag = auf_nas.and_then(|k| scan::auftrag_lesen(&k.pfad));
                let ergebnis = auf_nas.and_then(|k| scan::ergebnis_lesen(&k.pfad));
                let ergebnis_aktuell = match (&auftrag, &ergebnis) {
                    (Some(a), Some(Ok(e))) => scan::ergebnis_passt(a, e),
                    _ => false,
                };
                // Upload-Stand nur, wenn er nicht schon feststeht (Merkdatei = fertig) und beide Seiten da sind.
                let upload = match (lokal, &nas, &auftrag) {
                    (Some(l), Some(n), None) if n.is_dir() => Some(kaskade::upload_stand(&l.pfad, &n.join(&rel))),
                    (_, _, Some(_)) => Some(UploadStand::Fertig),
                    _ => None,
                };
                let zusammenfassung = kopien
                    .iter()
                    .filter_map(|k| k.zusammenfassung.clone())
                    .max_by_key(|z| (z.kopien.len(), z.unabhaengige_kopien));
                ScanEintrag {
                    titel: n.as_ref().map(|n| n.titel.clone()).unwrap_or_else(|| name.clone()),
                    datum: n.as_ref().map(|n| n.beginn.format("%Y-%m-%d").to_string()).unwrap_or_default(),
                    zeit: n.as_ref().map(|n| n.beginn.format("%H:%M:%S").to_string()).unwrap_or_default(),
                    projekt: teile.first().copied().unwrap_or_default().into(),
                    drehordner: teile.get(1).copied().unwrap_or_default().into(),
                    scan: name,
                    pfad: rel,
                    kopien,
                    zusammenfassung,
                    upload,
                    auftrag,
                    ergebnis,
                    ergebnis_aktuell,
                }
            })
            .collect();
        liste.sort_by(|a, b| (&b.datum, &b.zeit, &b.scan).cmp(&(&a.datum, &a.zeit, &a.scan)));
        liste
    })
    .await
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unabhaengige_kopien_nur_sichere_verschiedene_geraete() {
        let e = |g: &str, s: bool| scan::KopieEintrag {
            ablage: "a".into(),
            art: "platte".into(),
            geraet: g.into(),
            sicher: s,
            geprueft_am: String::new(),
        };
        assert_eq!(unabhaengig(&[e("ssd", true), e("nas", true), e("ssd", true), e("x", false)]), 2);
    }

    /// Kamera → SSD → NAS wie in der App, dann die Merkdatei: Prüfsummen der Kamera, Pfade, Nachbestellen.
    #[test]
    fn merkdatei_nach_dem_upload_und_nachbestellen() {
        use std::sync::atomic::AtomicBool;
        let t = tempfile::tempdir().unwrap();
        let name = "Restaurant_2026-10-16-134020";
        let kamera = t.path().join("PortalCam/model").join(name);
        std::fs::create_dir_all(kamera.join("project_data/log")).unwrap();
        std::fs::write(kamera.join("2026-10-16-134020.xbin"), vec![7u8; 9000]).unwrap();
        std::fs::write(kamera.join("project_data/poses.csv"), b"1,0,0,0,0,0,0,1\n").unwrap();
        let rel = format!("HAPPY_END/2026-10-16_PREDIGERHOF/11_SCAN/{name}");
        let ssd = t.path().join("ssd").join(&rel);
        let k = ingest_kern::kopie::kopieren(
            &ingest_kern::kopie::Auftrag { quelle: kamera.clone(), ziele: vec![ssd.clone()], ..Default::default() },
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        let angaben = ingest_kern::mhl::Angaben { werkzeug: "t".into(), version: "0".into(), ..Default::default() };
        ingest_kern::mhl::schreiben(&ssd, &k, &angaben).unwrap();
        let nas = t.path().join("nas").join(&rel);
        let kennung = |w: &str| Kennung {
            wert: w.into(),
            sicher: true,
            art: Art::Platte,
            seriennummer: None,
            beschreibung: String::new(),
        };
        let h = kaskade::hochladen(
            &ssd,
            &nas,
            &[kennung("ssd"), kennung("nas")],
            2,
            "t",
            "0",
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert!(h.urteile[1].gut());
        let z = scan::Zusammenfassung {
            format: scan::FORMAT,
            scan: name.into(),
            beginn: String::new(),
            version: "0".into(),
            freigegeben: true,
            unabhaengige_kopien: 2,
            mindest_kopien: 2,
            grund: String::new(),
            pruefung: Pruefung::rot("nur für den Test"),
            kopien: vec![],
            projekt: Default::default(),
        };
        let a = auftrag_sicherstellen(&nas, &z, Stufe::Import, "0").unwrap().unwrap();
        assert_eq!(
            (a.projekt.as_str(), a.drehordner.as_str(), a.pfad.as_str()),
            ("HAPPY_END", "2026-10-16_PREDIGERHOF", rel.as_str())
        );
        let kamera_hash: BTreeMap<String, String> =
            k.dateien.iter().map(|d| (d.pfad.clone(), d.pruefsumme.xxh128_hex())).collect();
        let im_auftrag: BTreeMap<String, String> =
            a.dateien.iter().map(|d| (d.pfad.clone(), d.xxh128.clone())).collect();
        assert_eq!(im_auftrag, kamera_hash, "Prüfsummen der Kamera, ohne ascmhl/");
        assert_eq!(scan::auftrag_lesen(&nas), Some(a.clone()));
        // Gleiche Stufe nochmals: nichts Neues. Höher: neu mit neuer ID, der alte in `frueher`. Tiefer: nie.
        assert!(auftrag_sicherstellen(&nas, &z, Stufe::Import, "0").unwrap().is_none());
        let b = auftrag_sicherstellen(&nas, &z, Stufe::Slam, "0").unwrap().unwrap();
        assert!(b.auftrag_id != a.auftrag_id && b.frueher.len() == 1 && b.frueher[0].auftrag_id == a.auftrag_id);
        assert!(auftrag_sicherstellen(&nas, &z, Stufe::Import, "0").unwrap().is_none());
        assert_eq!(scan::auftrag_lesen(&nas).unwrap().stufe, Stufe::Slam);
        // Der Scanordner selbst bleibt 1:1: Merkdatei liegt daneben.
        assert!(nas.with_file_name(format!("{name}.scan-auftrag.json")).is_file());
        assert!(!nas.join(format!("{name}.scan-auftrag.json")).exists());
    }

    #[test]
    fn auftrags_ids_sind_verschieden() {
        let a = auftrag_id("Restaurant_2026-10-16-134020");
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = auftrag_id("Restaurant_2026-10-16-134020");
        assert!(a.starts_with("sa-") && a.len() == 35 && a != b);
    }
}
